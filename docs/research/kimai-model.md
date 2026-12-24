# What can Kimai's model accept?

Research for [#26](https://github.com/bradenhc/kimai-timer/issues/26), part of
map [#22](https://github.com/bradenhc/kimai-timer/issues/22). This answers which
facts about Kimai 2's data model limit the local rules of `kt`.

Sources: `kimai/kimai` `main` at commit
[`404369f`](https://github.com/kimai/kimai/tree/404369fcb5d32d06639fa7e3b90aff6017b510db)
(2026-12-23), plus kimai.org docs. Links below are permalinks to that commit;
`K/` stands for `https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/`.

## 1. Names: length and characters

Customer, Project and Activity names use the same rules:

```php
#[ORM\Column(name: 'name', type: Types::STRING, length: 150, nullable: false)]
#[Constraints\NoSpecialCharacters]
#[Assert\NotBlank]            // Project uses Assert\NotNull instead
#[Assert\Length(min: 2, max: 150)]
private ?string $name = null;
```

Sources: [Customer.php L48-55](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Customer.php#L48-L55),
[Project.php L65-72](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Project.php#L65-L72),
[Activity.php L62-69](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Activity.php#L62-L69).

- **Length: 2 to 150.** Symfony `Length` counts Unicode code points, not
  bytes. The edit forms turn off the HTML `maxlength` because "browser use utf16
  to calculate maxlength, which can interfere with backend validation"
  ([ProjectEditForm.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Form/ProjectEditForm.php#L66-L70)).
- **Blank:** Customer and Activity use `NotBlank`. Project uses only `NotNull`,
  but `min: 2` still rejects an empty name. A name of two spaces passes for a
  Project. Nothing trims names.
- **Rejected characters: exactly four,** `<` `>` `"` `=`
  ([NoSpecialCharacters.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Validator/Constraints/NoSpecialCharacters.php)):

  ```php
  public array $characters = [
      '<', // XSS
      '>', // XSS
      '"', // XSS
      '=', // DDE
  ];
  ```

  The validator
  ([NoSpecialCharactersValidator.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Validator/Constraints/NoSpecialCharactersValidator.php))
  skips non-strings and `''`. For each character it runs a plain
  `str_contains($value, $character)`, so a character anywhere in the name fails.
  There is no regex, no position rule and no Unicode normalisation. The error
  message lists all four characters, not just the ones found. Single quote `'`,
  `&`, `/`, newlines, tabs, control characters and emoji are all accepted.
- `number`: Customer max 50; Project and Activity max 10. All three also use
  `NoSpecialCharacters`. A number must be unique per entity type unless
  `*.allow_duplicate_number` is set; the default is `false`
  ([ProjectValidator.php L56](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Validator/Constraints/ProjectValidator.php#L56),
  [Configuration.php L128,155,604](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/DependencyInjection/Configuration.php#L128)).
- **No uniqueness on names.** None of the three entities has a
  `UniqueEntity` or unique index on `name`. Two Projects with the same name can
  exist, even under one Customer.

## 2. ID types

The database generates every ID as an integer:

```php
#[ORM\Column(name: 'id', type: Types::INTEGER)]
#[ORM\Id]
#[ORM\GeneratedValue(strategy: 'IDENTITY')]
private ?int $id = null;
```

([Project.php L45-51](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Project.php#L45-L51);
Customer, Activity and Timesheet are the same.) API routes require `\d+`. A
client cannot choose an ID, and IDs only exist after the server creates the
record.

## 3. Can items move after creation?

**A Project can move to another Customer.** `ProjectEditForm` always adds the
`customer` field, for both new and existing projects
([ProjectEditForm.php L113-116](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Form/ProjectEditForm.php#L113-L116)).
The API's `PATCH /api/projects/{id}` uses `ProjectApiEditForm`, whose parent is
`ProjectEditForm`
([ProjectApiEditForm.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Form/API/ProjectApiEditForm.php)).
The new Customer can be any *visible* Customer the user is allowed to see
([CustomerRepository::getQueryBuilderForFormType](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Repository/CustomerRepository.php#L137-L176)).
Timesheets store only the Project, so existing time moves with the Project.

**An Activity can move only within its Customer, or become global.**

```php
if ($isNew || !$isGlobal) {
    $builder->add('project', ProjectType::class, [
        'required' => false,
        'query_builder' => function (ProjectRepository $repo) use ($builder, $project, $customer) {
            $query = new ProjectFormTypeQuery($project, $customer);
```

([ActivityEditForm.php L74-86](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Form/ActivityEditForm.php#L74-L86);
the API form `ActivityApiEditForm` extends it.)

- A **project-bound** Activity can be set to its current Project, or to any
  visible Project of the **same Customer**. `ProjectFormTypeQuery` adds
  `p.customer IN (:customer)`; see
  [ProjectRepository L179-182](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Repository/ProjectRepository.php#L179-L182).
  The field is `required => false`, so it can also be set to null, which makes
  the Activity global.
- A **global** Activity, one with `project = null`, gets no `project` field once
  it exists. It can never become project-bound.
- Moving an Activity does **not** update existing Timesheets.
  `Timesheet.project` is a separate column. After a move, old Timesheets point
  at the old Project and the new Project's Activity. `TimesheetBasic` would
  report that mismatch only when such a Timesheet is saved again.

Kimai's own model therefore expects hierarchy changes after creation.

## 4. `visible`: what it covers and how it cascades

All three entities have `bool $visible = true`. The Project's docblock says:
"If the project is not visible, times cannot be recorded"
([Project.php L134-142](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Project.php#L134-L142)).

- **Nothing changes child flags.** No code outside fixtures calls
  `setVisible` on a child. The cascade happens **at query time**:
  - Project pickers require `p.visible AND c.visible`
    ([ProjectRepository L168-172](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Repository/ProjectRepository.php#L168-L172)).
  - Activity lists require `a.visible AND (a.project IS NULL OR (p.visible AND c.visible))`
    ([ActivityRepository L284-297](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Repository/ActivityRepository.php#L284-L297)).
    Global Activities depend only on their own flag.
  - The docs say the same. Hiding a customer will "hide all projects for this
    customer from all drop-downs, regardless of their visibility state" and
    "hide the activities for all customer projects ... regardless of their
    visibility state". Also, "you cannot create new projects for this customer"
    and "you cannot create new timesheet records for this customer"
    ([kimai.org/documentation/customer.html](https://www.kimai.org/documentation/customer.html)).
- **Recording time against hidden items** is blocked by `TimesheetDeactivated`.
  The rule applies only when the timesheet is new or running:

  ```php
  $newOrStarted = $timesheet->isRunning() || $timesheet->getId() === null;
  if (!$newOrStarted) { return; }
  // then: activity !visible -> "Cannot start a disabled activity."
  //       project  !visible -> "Cannot start a disabled project."
  //       customer !visible -> "Cannot start a disabled customer."
  ```

  ([TimesheetDeactivatedValidator.php L36-78](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Validator/Constraints/TimesheetDeactivatedValidator.php#L36-L78)).
  So a **stopped Timesheet that already exists** can still be edited while its
  items are hidden. **Any new Timesheet is rejected**, even a back-dated, already
  finished one like a sync upload, if its Activity, Project or Customer is
  hidden.
- The API defaults to listing visible items only: `visible` is 1=visible
  (default), 2=hidden, 3=both
  ([API/ProjectController.php L103](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/API/ProjectController.php#L103)).
  `GET /api/projects` also filters by project start/end date "now" unless
  `ignoreDates=1` is passed.
- The API's DELETE docs suggest hiding instead: "This will also delete ALL linked
  activities and timesheets. Do you want to use `PATCH` instead and mark it as
  inactive with `{visible: false}`?"

## 5. What a User holds that matters locally

- **Time zone:** a user preference, defaulting to the server's time zone
  ([User.php L502-505](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/User.php#L502-L505)).
  On each request it becomes PHP's default time zone
  ([UserEnvironmentSubscriber.php L75](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/EventSubscriber/UserEnvironmentSubscriber.php#L75)).
  It is exposed as `timezone` on `GET /api/users/me`.
- **First day of week:** a preference, `monday` (default) or `sunday`
  ([User.php L529-537](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/User.php#L529-L537)).
- **Rounding is system-wide, not per user.** `RoundingService` builds its rules
  from `SystemConfiguration` and the `kimai.timesheet.rounding` config. Each
  rule is `{days, begin, end, duration, mode}`, with `mode` one of
  `default|closest|floor|ceil`
  ([RoundingService.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Timesheet/RoundingService.php),
  [Configuration.php L207-251](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/DependencyInjection/Configuration.php#L207-L251)).
  The **default is `begin: 1, end: 1, duration: 0, mode: default`**. On every
  save, `DurationCalculator` calls `applyRoundings`. That **floors begin to the
  whole minute and ceils end to the whole minute**, then recomputes `duration`
  ([DefaultRounding.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Timesheet/Rounding/DefaultRounding.php),
  [RoundingService::applyRoundings](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Timesheet/RoundingService.php#L118-L138)).
  `duration` is an integer number of seconds. A client cannot read the rounding
  rules over the API. `GET /api/config/timesheet` returns only
  `trackingMode, defaultBeginTime, activeEntriesHardLimit, isAllowFutureTimes,
  isAllowOverlapping`
  ([API/Model/TimesheetConfig.php](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/API/Model/TimesheetConfig.php)).
- **Tracking mode (system-wide)** decides whether the API accepts times:
  `allow_begin_datetime => $mode->canUpdateTimesWithAPI()`
  ([API/TimesheetController.php L321-322](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/API/TimesheetController.php#L321-L322)).
  `DefaultMode` returns `true`. `PunchInOutMode` and `DurationFixedBeginMode`
  return `isGranted('edit_other_timesheet')`, so an ordinary user **cannot push
  explicit begin/end times** on servers that use those modes.
- **Team permissions:** a Customer, Project or Activity with no teams is open to
  everyone. With teams, the user must be in one of them, and access is checked
  down the chain: Customer, then Project, then Activity
  ([RolePermissionManager.php L162-183](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Security/RolePermissionManager.php#L162-L183)).
  `TimesheetTeamAccess` enforces this on timesheets, and users with
  `canSeeAllData()` skip it. Roles: `ROLE_USER`, `ROLE_TEAMLEAD`, `ROLE_ADMIN`,
  `ROLE_SUPER_ADMIN`. Creating your own timesheet needs `create_own_timesheet`.
- Also on the user: `hourly_rate` and `internal_rate`, daily work hours,
  holidays, and language/locale. None of these affect tracking.

## 6. Minimum timesheet, and whether it stores a customer

[`Timesheet.php`](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Entity/Timesheet.php):
`user`, `project` and `activity` are `ManyToOne ... nullable: false` with
`Assert\NotNull`. `begin` (`start_time`) is not nullable. `end` and `duration`
are nullable, and a null `end` means **running**. `timezone`
(`VARCHAR(64)`) is set from begin's time zone, and `date_tz` is derived from
begin's local date (`setBegin`, L301-306). There is **no customer column**. The
edit form's `customer` field is `'mapped' => false` and only filters the
project picker
([TimesheetEditForm.php L121-128](https://github.com/kimai/kimai/blob/404369fcb5d32d06639fa7e3b90aff6017b510db/src/Form/TimesheetEditForm.php#L121-L128)).

`POST /api/timesheets` (`TimesheetApiEditForm`):

- **project**: required ("A project needs to be selected.").
- **activity**: required by default; `timesheet.rules.require_activity` defaults
  to `true`. The DB column is `NOT NULL` anyway.
- **begin**: optional. "If no begin date-time is set, the users current
  timestamp will be used".
- **end**: optional. "If no end date-time is set, the timesheet will be
  running".
- **user**: optional; defaults to the caller.
- Date format: `BaseApiController::DATE_FORMAT = DateTimeType::HTML5_FORMAT`,
  which is a local date-time **without an offset** (`2022-01-27T20:13:57`). It
  is read in the **user's time zone**.
- Other checks (`TimesheetBasic`):
  - `end >= begin`.
  - An Activity bound to a Project must belong to the timesheet's Project
    ("Project mismatch").
  - A global Activity is refused when the Project has
    `globalActivities = false`.
  - begin and end must fall within the Project's `start`/`end` dates.
  - The Project's `lockedUntil` and lockdown periods apply.
  - Overlaps are allowed by default: `allow_overlapping_records` defaults to
    `true`.
  - Future times are allowed by default: `allow_future_times` defaults to
    `true`.
  - At most one running entry is allowed by default: `active_entries.hard_limit`
    defaults to 1.

## Implications for `kt` (surprises flagged)

1. **Name rule to mirror locally:** 2 to 150 code points, none of
   `< > " =`. Kimai has no uniqueness rule, so `kt`'s "name unique among
   Projects" is stricter than the server. A sync can pull in duplicate server
   names.
2. **Hierarchy is mutable on the server.** A Project can change Customer. An
   Activity can change Project within its Customer, or become global, but never
   the other way. Local links must be refreshed rather than assumed fixed.
3. **Hiding blocks new uploads (surprise).** A locally recorded Interval cannot
   be created on the server once its Activity, Project or Customer has been
   hidden, even when it is back-dated. Sync needs a path for that error.
4. **Server rounding rewrites pushed times (surprise).** With the default
   config, begin and end snap to whole minutes on save. Other rounding configs
   can change them more, and the client cannot see the rules. After a push the
   server's begin, end and duration can differ from the local ones. This matches
   ADR 0002's "round only when reporting", but sync must not treat that
   difference as a conflict.
5. **Tracking mode can forbid explicit times (surprise).** In punch-in/out or
   duration-fixed-begin mode, a non-admin user cannot upload Intervals with
   their own times. Check `GET /api/config/timesheet` → `trackingMode` first.
6. **The server allows overlaps by default.** `kt` refusing Overlaps is stricter
   than Kimai, which is fine for upload but not guaranteed on download.
7. **Times travel as local wall-clock time in the user's time zone,** with no
   offset. Read the time zone from `/api/users/me` and convert before sending.
8. **Every Kimai Timesheet needs an Activity.** A local Project alone cannot be
   uploaded until it maps to a server Project and Activity.

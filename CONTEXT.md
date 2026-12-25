# Kimai Timer

A local, terminal-first record of the time one person spends on their work,
which can be reported on and, eventually, synchronized with a Kimai server.

## Language

### Work

**Local Customer**:\
Someone the user does work for, as `kt` records it. It holds only a name, unique
among Local Customers. Its identity is stable and independent of its name, so it
can be renamed without rewriting history. It exists locally, independent of any
Kimai server.\
_Avoid_: Customer, Client, Account

**Local Project**:\
A body of work done for exactly one Local Customer. It holds only a name, unique
within that Local Customer, and the Local Customer itself. Its identity is
stable and independent of its name.\
_Avoid_: Project, Contract

**Local Activity**:\
A kind of work within exactly one Local Project, and the only thing time is
tracked against: its Local Project and Local Customer follow from it. Its name
is unique within its Local Project. Its identity is stable and independent of
its name.\
_Avoid_: Activity, Task, Project

**Activity Path**:\
How the user names a Local Activity: the names of its Local Customer, Local
Project and Local Activity joined by `/`, as in `acme/website/dev`. Names are
compared ignoring case. `kt` always shows a Local Activity by its Activity
Path.\
_Avoid_: Slug, qualified name, selector

**Partial Path**:\
The trailing segments of an Activity Path, such as `website/dev` or `dev`,
accepted wherever a Local Activity is expected as long as exactly one Local
Activity matches. Its last segment is always a Local Activity's name. A Partial
Path that matches today can become ambiguous when another Local Activity is
created.\
_Avoid_: Short name, alias, abbreviation

**Server Customer**, **Server Project**, **Server Activity**:\
Their counterparts on a Kimai server. A Server Project belongs to exactly one
Server Customer; a Server Activity belongs to one Server Project or to none
(global). `kt` has no local equivalent of a global Server Activity.

**Local Session**:\
The single, currently running period of work on one Local Activity. It has a
start but no end, and at most one exists at a time.\
_Avoid_: Session, current interval, open interval, active task

**Local Interval**:\
A period of work on one Local Activity, with both a start and an end, and
nothing more. It may lie in the future, such as planned leave recorded on a
Local Activity made for it. One made by Punching Out keeps the identity of the
Local Session it came from. Local Intervals should not Overlap one another or
the Local Session, whatever their Local Activities: `kt` refuses to create an
Overlap where it can, and warns where it cannot rather than lose time.\
_Avoid_: Interval, Local Activity Interval, time entry, timesheet, record

**Server Timesheet**:\
The counterpart on a Kimai server of a Local Session or Local Interval: a period
of work recording both a Server Project and a Server Activity. One with no end
is running.\
_Avoid_: Timesheet, time entry

**Server User**:\
The Kimai account that owns Server Timesheets, with its own time zone, first
weekday and access to Server Customers, Server Projects and Server Activities.
Nothing local depends on it: the Event Log names no user, and a Day never takes
the Server User's time zone.\
_Avoid_: User, account

**Overlap**:\
Two periods of work that share some length of time. One ending exactly when the
next starts is not an Overlap. The open Local Session counts as running until
now.\
_Avoid_: Conflict, collision

**Last Local Activity**:\
The Local Activity of the most recently closed Local Session that still exists,
as Amended. Adding a Local Interval directly never changes it.\
_Avoid_: Last Project

### Actions

**Punch In**:\
Opening a Local Session on a Local Activity.\
_Avoid_: Start, clock in

**Punch Out**:\
Closing the open Local Session, which turns it into a Local Interval.\
_Avoid_: Stop, clock out

**Switch**:\
Punching In while a Local Session is already open. The old Local Session is
closed and the new one opened together, never one without the other. `kt switch`
is one specific Switch: back to the Last Local Activity.

**Archive**:\
Hiding a Local Customer, Local Project or Local Activity going forward, while
all time already recorded against it stays and is still reported. Anything
beneath an archived element counts as archived too. An archived element keeps
its name among its siblings, can still be renamed, and takes no new time.
Unarchiving reverses it.\
_Avoid_: Hide, delete, close

**Amend**:\
Correcting a Local Interval's start, end or Local Activity, or the open Local
Session's start or Local Activity. The Event Log keeps the original.\
_Avoid_: Edit, update

**Delete**:\
Removing a Local Interval, or discarding the open Local Session without making a
Local Interval. The Event Log keeps the original. Local Customers, Local
Projects and Local Activities are never Deleted, only Archived.\
_Avoid_: Remove, discard

### Record

**Event**:\
A single immutable fact about something that happened, such as a Local Activity
being created or a Local Session being opened. Every Event has a recorded time
(when it was written) that is distinct from the times it describes.\
_Avoid_: Time event, timer event, punch event

**Event Log**:\
The ordered, append-only collection of every Event. It is the only authoritative
record; everything else is derived from it.\
_Avoid_: Time log, timelog, store file

### Reporting

**Report**:\
A view of Local Intervals (and any open Local Session) over a window of Days, in
any format, as shown by `kt log`. It shows the time on each Day for each Local
Activity, or for each Local Project or Local Customer when asked, along with
each Day's total and the total for the whole window. Every grouping shows the
same totals.\
_Avoid_: Log

**Day**:\
A calendar day in the user's local time zone: the system's, at the time the
Report is made. Work that crosses midnight counts toward each Day only for the
part that falls within it.

**Rounding Mode**:\
The rule for rounding a Local Activity's total time on a Day up to a fixed step
when it is reported: either hundredths of an hour (Decimal) or a whole number of
minutes (Classic). Every larger total, such as a Local Project's or a Day's, is
the sum of those rounded amounts. Recorded times are never rounded.

**Pay Period**:\
A recurring, fixed-length span of Days, starting from a set date, after which
the time in it is settled so that payment can be made. Fourteen Days by
default.\
_Avoid_: Pay cycle, billing period

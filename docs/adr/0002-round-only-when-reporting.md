# Round only when reporting

Recorded times are stored exactly (to the second) and never rounded. Rounding is
applied only in a Report, to each Local Activity's total time on a Day, and
always rounds up to the next step of the Rounding Mode. Every larger total (a
Local Project's or Local Customer's time on a Day, a Day's total, the window's
total) is the sum of those rounded amounts, so a Report grouped by Local Project
or Local Customer shows the same totals as one grouped by Local Activity.
Rounding individual Local Intervals would compound the error across a day and
lose information that can never be recovered; rounding the daily total keeps the
error to at most one step per Local Activity per Day. The default mode is
Decimal (steps of 0.01 hours, or 36 seconds), so that reported hours times an
hourly rate never produces a repeating decimal on an invoice. Classic mode
(steps of n minutes, typically 3) exists to match Kimai's own rounding
conventions.

## Considered Options

- **Round each grouping's own total**: a Local Project's or Local Customer's
  total on a Day rounded once. Less error per row, but the same time would
  report differently depending on how it was grouped.
- **Round each Local Interval, as Kimai does**: Kimai rounds every Server
  Timesheet when it is saved (by default flooring the start and ceiling the end
  to the minute) and has no per-Day rounding. This is the compounding error the
  decision avoids.

## Consequences

- **`kt`'s totals can differ from Kimai's** for the same work, because Kimai
  rounds each Server Timesheet and `kt` rounds each Local Activity's Day.
  Reconciling the two belongs to sync, not to the Report.

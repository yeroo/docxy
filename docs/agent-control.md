# Driving the editors from an agent (the control surface)

All three TUIs — **docxy** (Word), **xlsxy** (Excel), and **yppxy** (Project) —
expose a **control surface** so an external agent — e.g. Claude Code running in
a sibling [agwinterm](https://github.com/yeroo/agwinterm) pane — can read and
edit the *live* open document. Edits go through each editor's own edit path, so
they land on the **undo stack** (and, for xlsxy/yppxy, recalculate/reschedule)
and repaint the view instantly; reads reflect **unsaved** changes, because they
serialize the in-memory state, never the file on disk.

The transport is loopback TCP speaking **newline-delimited JSON**, implemented
by the dependency-free [`ctlcore`](../ctlcore) crate, which the three editors
share (server, discovery, MCP scaffolding, skill installer, status signal).
This page documents docxy's verbs in full; xlsxy and yppxy follow the same
pattern with their own verbs (see "The other editors" below and each editor's
`SKILL.md` via `<app> install skill`).

## Desktop suite (Project tabs here; everything else in suite-control.md)

The desktop `suite` serves control automatically on normal startup, while
File › Options' "Allow control by agents (MCP)" is on (#2327), using the same
`ctlcore` protocol. Startup continues if the listener cannot be created. The
one server answers every tab: Word and Sheet tabs (terminal docxy's and
xlsxy's verbs), the suite's own tabs, files and window, the namespaces an
extension mounts, and Project tabs (the shared `projctl` editor verbs, as
`yppxy`). `suite --mcp` exposes all of them as MCP tools. See
[suite-control.md](suite-control.md) for the tools, the Word, Sheet and suite
verbs, the setting and the mount API; this section documents the Project
verbs.

Discovery is `<config root>/suite/ctl/suite-<id>.json`, with `<id>` taken from
`AGWINTERM_SESSION_ID` or the process ID. The config root is `DOCXY_CONFIG_DIR`
when set and non-empty, otherwise the OS config directory (normally
`%APPDATA%` on Windows). The override moves both control discovery and session
state. In `--harness` mode only the isolated harness server runs; it also
accepts the Project verbs. A harness instance ignores `AGWINTERM_SESSION_ID`
and is always `suite-<pid>` (#697). Normal control does not expose harness operations
such as `key`, `type`, or `quit`; its `open` and `save-as` are the suite verbs
([suite-control.md](suite-control.md)), not the harness's. The harness menu verbs are documented
in [ui-test-harness.md](ui-test-harness.md); `menu-open {"target":"ribbon-bar"}`
opens the ribbon's right-click menu (Collapse the Ribbon, #590).

Every verb except `proj.open`, `proj.new` and `app-info` (the build of the whole
suite process, which ignores `tab`) accepts optional `tab`: an absolute zero-based
index among **all** tabs, or a case-insensitive substring of a Project tab's
title/path. Omit it to use the active tab. Ambiguous strings, empty strings,
invalid indices, non-Project targets, and failed-load placeholders are errors.
Explicit targets do not activate that tab. Task/link arguments use stable
**UIDs**, as reported by `task.list`, not the table's displayed IDs.

Supported verbs are `proj.path`, `proj.get`, `proj.set`, `proj.highlight` (#1667: the
highlight, view state that repaints and is no edit; see `projctl`), `task.list`, `task.get`, `task.fields`, `task.set`,
`task.add`, `task.del`, `link.add`, `link.del`, `find`, `assign.list`,
`assign.get`, `assign.fields`, `assign.add`, `assign.set`, `assign.del`,
`resource.list`, `resource.get`, `resource.add`, `resource.set`, `resource.del`,
`level.all`, `level.clear`, `level.overallocations`, `cal.list`, `cal.get`,
`cal.day`, `cal.add`, `cal.set`, `cal.exception.set`, `cal.exception.del`,
`cal.workweek.set`, `cal.workweek.del`, `cal.del`,
`proj.save`, `proj.reload`, `proj.open` and `proj.new`, with the yppxy
argument/result shapes, plus `app-info` (the build: version, commit, last merged PR, kind, `manual`; #1023). `proj.path` additionally
reports `tab`, `imported`, `default_save_ext` (the type Save As proposes, see
[Format plugins](#format-plugins-yppxy-and-the-desktop-suite)), `cell` (active column name), `cell_row` (zero-based row),
`cell_edit` (pending cell buffer, or `null` when closed), `selection` (the
entry-table range's cell count, or `null`; #560) and `cell_drag` (whether a
cell drag gesture is armed, #560 r4). Reads and rejected
edits leave selection, prompts, pending cell edits, history and scroll unchanged.
Successful edits use the live editor's undo stack, reschedule, cancel the target's
prompt, discard its uncommitted cell edit, and repaint. Successful `proj.reload`
also discards that tab's pending cell edit. `task.del` on a summary deletes its
whole subtree as one undo step, without the confirmation the Project tab shows,
and lists every removed UID in `removed`. `task.set` takes `manual: true|false`
to switch a task between Manually and Auto Scheduled: a task that becomes manual
is pinned at its shown start and finish, one that becomes auto is placed by its
links and constraints again. It may be combined with `name`, `duration` and
`level` in one undo step; every task in `task.list`/`task.get` reports `manual`.
`task.set` takes `start` and `finish` (#1570) as typed in the Start and Finish
cells: `YYYY-MM-DD` (the task calendar's first working time for a start, its
last for a finish) or `YYYY-MM-DDTHH:MM`. An auto task gains a Start or Finish
No Earlier Than constraint, a manual one is pinned; both on an auto task, or
either on an auto summary, are refused. They apply after `manual` and before a
given `constraint`.
`task.set` also takes the Task Information dialog's fields (#1550):
`percent_complete` (0 to 100), `priority` (0 to 1000), `deadline` (a date or
`null`), `constraint` (`{"type": "FNLT", "date": "2026-03-04"}`, the type by its
abbreviation, the date `null` for ASAP and ALAP), `task_type`
(`fixed-units|fixed-duration|fixed-work`), `effort_driven`, `notes` (`
` is a
new line), `milestone`, `calendar` (a base calendar's name or UID, `null` or
`"none"` to clear), `ignore_resource_calendar`, `wbs` and `earned_value_method`
(`percent-complete|physical-percent-complete`). A date is `YYYY-MM-DD` (a
deadline, FNLT or MFO date ends the working day, the other types start it) or
`YYYY-MM-DDTHH:MM`. The Update Tasks fields (#1568) are `actual_start` and
`actual_finish` (a date as above, an actual start taking the day's first
working time and a finish its last; `null` clears) and `actual_duration` and
`remaining_duration` (Project's duration spellings). They keep `percent_complete`
and the task's other actuals consistent: an actual duration sets % Complete and
the remaining duration, a remaining duration also sets the duration, an actual
finish completes the task (100 %), and clearing the actual start clears every
actual. A `percent_complete` given with an actual finish date, `actual_duration`
or `remaining_duration` must equal the result, or the call is refused; with only
`actual_start` or a cleared `actual_finish` it applies after them, and a started
task takes that share of its duration as its actual duration. A `duration` given
with `remaining_duration` must equal the actual plus the remaining. They are refused on summaries and milestones, and not
measured against Project beyond its progress fixture. Every field given applies
with the patch as one undo step, and a refused field applies nothing. `proj.get` reads the plan's settings as
Project's Project Information dialog shows them (#1587): `title`, `start`,
`finish` (the schedule's), `status_date` and `current_date` (`null` when
unset), `calendar` and the base `calendars`; `proj.set` writes `title`,
`start`, `status_date`, `current_date` (a date `YYYY-MM-DD`, the project
calendar's day start, the day's end for a status date as Project sets one,
or `YYYY-MM-DDTHH:MM`; `null` clears a status or current date) and `calendar` (a base calendar's name or uid) as one undo
step, and replies like `proj.get`. Both carry `new_tasks` (#1585), how tasks
added to the plan are scheduled, as Task > Tasks > Mode and the status bar's
New Tasks chip set it: `proj.set {"new_tasks": "auto"|"manual"}` is one undo
step (the mode the plan has records none), existing tasks keep their own mode,
and `proj.path` reports `new_tasks` too. Project's manual variants (On Project
Start Date, On Project Finish Date, Without Dates) are not in the model, which
places a new manual task at the project start. `custom` (#1554) writes custom fields by
Project's names, each value as typed in the field's cell: `{"custom":
{"Text1": "Civil", "Flag3": true, "Date1": "2026-03-09", "Duration1": "3d",
"Cost1": "$1,400", "Number1": null}}` (`null` or `""` clears). The field needs
a definition in the plan (Project's Custom Fields dialog makes one), a formula
field is refused, and a lookup-table field takes one of its table's values.

Every task in `task.list`, `task.get` and `find` also reports its row `id` and
its `outline_number` (`1.2`; `0` for the project summary row, `null` for a
blank row). To read any other field, pass `fields`, a list of Project's own
field names; `task.fields` returns `{count, fields}`, every name this build can
read, so a test can tell "not supported" from "empty":

```json
{"uid": 2, "fields": ["% Complete", "Actual Start", "Baseline1 Finish", "Total Slack"]}
```

Each task then carries `fields: {"<name as asked>": {"text": …, "value": …}}`.
Names match ignoring ASCII case and surrounding space. An unknown name, or a
`fields` that is not a list of strings, fails the whole call
(`unknown task field 'Bogus'`). The verbs that reply with a task (`task.set`,
`task.add`, `link.add`, `link.del`) take `fields` too and check it before they
edit anything, so a bad list leaves the plan and its undo history unchanged. The fields are the Entry columns (ID, Task
Mode, Name, Duration, Start, Finish, Predecessors, Resource Names), % Complete,
% Work Complete, Physical % Complete, Actual Start/Finish/Duration/Work/Cost,
Remaining Duration/Work/Cost, Work, Cost, Fixed Cost, Fixed Cost Accrual,
Baseline and Baseline1–Baseline10 Start/Finish/Duration/Work/Cost, Start,
Finish, Duration, Work and Cost Variance, Total, Free, Start and Finish Slack,
Early and Late Start/Finish, Critical, Constraint Type and Date, Deadline,
Active, Outline Number, Outline Level, WBS, Leveling Delay, Type, Effort Driven,
Priority, Notes, Hyperlink, Hyperlink Address, Hyperlink SubAddress, Milestone,
Summary, Estimated, Status and Unique ID. Status is
measured at the plan's StatusDate, else its CurrentDate, and is empty when the
plan has neither. Earned-value fields are not readable yet. Custom task
fields read too — Text1–Text30, Number1–Number20, Cost1–Cost10, Flag1–Flag20
and Date, Start, Finish and Duration1–10 — each resolved by the plan's own
`<ExtendedAttribute>` definition whose `FieldName` matches; a custom field
with no definition in the plan reads as unset; a stored value that does not
parse reads as its raw text and `null`.

- `text` is what the sheet shows, in Project's spellings, which the harness
  `cell` verb also returns: `0 days`, `1 day`, `-1 day`, `1.25 days`,
  `2 wks`, `2 edays`, `4 hrs` (work is always hours), `$1,400.00`,
  `($40,000.00)` (in the plan's currency), `50%`, `Yes`/`No`. Dates show `Mon 3/2/26`, or `NA` when
  unset. A date cell's edit and copy text stays strict ISO `YYYY-MM-DD`
  (`2026-03-02`), so a typed or pasted value parses.
- `value` is what lies underneath: dates `YYYY-MM-DD HH:MM`; durations, work
  and slack signed minutes; money a number of currency units; percents
  integers; flags booleans; enums (Task Mode, Constraint Type, Type, Fixed
  Cost Accrual, Status) their display names; text strings. It is `null` only
  for a date that shows `NA`, for a custom value that does not parse (which
  then reads its raw text and `null`), for a stored value the plan does not have
  (unset % Complete reads `"0%"` and `null`; a stored 0 reads `"0%"` and `0`;
  unset hyperlink parts read `""` and `null`),
  and for Status when the plan has no StatusDate or CurrentDate (or the task
  no start), which then reads `""` and `null`. Fields
  with a Project default read the default: Active Yes, Priority 500, Type and
  Effort Driven the plan's new-task defaults, Fixed Cost Accrual the plan's
  DefaultFixedCostAccrual, else Prorated (an explicit Invalid reads Prorated).
- Variances follow the live schedule, not the values a file stores. They
  measure the scheduled (unleveled) dates, which a save writes and Set
  Baseline records; while leveling is on, the grid's Start and Finish can
  differ from them. Start and Finish Variance are working minutes from the
  Baseline date to the scheduled one (0 without a baseline), and Duration, Work and Cost Variance are the
  current value less the Baseline one (an absent Baseline value counts as 0).
  Slack comes from the schedule, and total slack can be negative.

Assignments are addressed by their own UID. `assign.list {uid?, resource?}`
lists every assignment, or those of task `uid` and/or of `resource` (a uid, or
a name matched ignoring ASCII case; an unknown one is an error, `no resource
named 'Nobody'`). `assign.get {uid}` reads one. Each reports `uid, task,
resource, resource_name, units, work_hours, regular_work_hours,
overtime_work_hours, cost, rate_table, baseline_work_hours, baseline_cost,
actual_work_hours, remaining_work_hours, actual_cost, remaining_cost,
percent_work_complete, start, finish, delay_hours, contour`: units a fraction
(1.0 = 100%; a material's quantity), work in hours, money in currency units,
`null` for a value the plan does not store, `rate_table` a letter (`A` when
unset), `start`/`finish` the assignment's own dates.

```json
{"verb": "assign.add", "args": {"task": 3, "resource": "Ann", "units": "50%"}}
{"verb": "assign.set", "args": {"uid": 7, "units": 1, "rate_table": "B"}}
{"verb": "assign.set", "args": {"uid": 7, "overtime_work": 8, "contour": "Back Loaded"}}
{"verb": "assign.set", "args": {"uid": 7, "actual_work": "2d"}}
{"verb": "assign.del", "args": {"uid": 7}}
```

`assign.add {task, resource, units?, work?}` takes a resource uid or name (a new
name is staged as a work resource; a new name that is a number or contains a
comma is refused, so pass a uid as a number) and refuses a resource already on
the task. `assign.set {uid, units?, work?, overtime_work?,
contour?, rate_table?, delay?, actual_work? | percent_work_complete?}` needs at
least one of them; units are a number or `"50%"`, work, overtime work, actual
work and delay a number of hours or a duration (`"40h"`, `"5d"`), the contour
Project's name (`"Back Loaded"`, ASCII case ignored) or its code 0 (Flat) to 7
(Turtle), the rate table `"A"` to `"E"`, and `percent_work_complete` a whole
number 0 to 100 or `"50%"`, given instead of `actual_work`. The task is
rescheduled by its type, as in Project: on a Fixed Units task a units edit
keeps the work and moves the duration, on Fixed Duration the work follows the
units (and units given together with work are recomputed from the work); a
work edit clears the assignment's overtime. A bare number of work or delay,
even as a string (`"8"`), is hours.

The edit applies the delay, units and work first, then the overtime, the
contour, the rate table and last the actuals, so overtime given with work is
kept and checked against the new work, and a percent is a share of the final
work.

- Overtime work is a work resource's, at most its work. Regular work is the
  rest; the cost prices it at the overtime rate, and the task's and
  resource's overtime totals follow. Overtime is not scheduled: where Project
  shortens a Fixed Units or Fixed Work task, here the duration stays.
- A contour (Contoured is refused: Project sets it from timephased edits)
  keeps the work, units and duration, and the assignment spans its task;
  Project would keep the peak and stretch the task instead. A cost resource
  takes none.
- Actual work (at most the work; raise the work first) sets the actual start
  to the assignment's start, at the whole work its actual finish too, and 0
  clears both. The actual cost follows the resource's accrual (Start: the
  whole cost once work has begun; End: none until it is done; Prorated: the
  share worked; a plan whose actual costs are entered by hand,
  `EditableActualCosts`, keeps the stored one), and remaining work, remaining
  cost and % work complete are derived, as are the task's and resource's
  actual work, actual cost and % work complete where the plan stores them. The task's own progress (its
  actual start and finish, % complete) is not derived from it, and an actual
  finish stays when a later work edit raises the work past the actual.
- A delayed assignment whose work runs past its task's duration extends the
  task; an actual start or finish, or a contour, ends that extension, so the
  task returns to its duration.

`assign.del {uid}` replies `{deleted, task}`; an effort-driven task keeps its
work across the assignments left. Each edit is one undo step, a value the assignment
already has records none, and every argument is checked first, so a rejected
call leaves the plan untouched. The assign verbs take `fields` with Project's
assignment field names (`assign.fields` lists them: Unique ID, Task ID, Task
Name, Resource Name, Units, Work, Regular, Overtime, Actual, Remaining and
Baseline Work, Cost, Actual, Remaining and Baseline Cost, % Work Complete,
Start, Finish, Delay, Cost Rate Table, Work Contour, Peak, Budget Work and
Budget Cost, then the custom fields as for tasks: Text1–Text30,
Number1–Number20, Cost1–Cost10, Flag1–Flag20 and Date, Start, Finish and
Duration1–10); `{"Work": {"text": "40 hrs", "value": 2400}, "Units": {"text":
"100%", "value": 1}}`. Peak reads like Units (a quantity for a material,
blank for a cost resource): the peak a file stores until an edit changes the
units, else the units. Budget Work and Budget Cost read what the plan stores,
else 0, as Project writes for every assignment but a budget resource's. An
assignment custom field resolves through a matching definition whose `FieldID`
names one of the assignment's values, else through one whose `SecondaryPID`
does: Project defines no assignment fields of its own, and we read a task or
resource definition's `SecondaryPID` as its paired assignment field's id. That
reading is not verified against Project. Among the definitions paired by
`SecondaryPID`, a Text value stored by `ValueGUID` takes the one whose lookup
table holds it. Otherwise the task rules
apply: no resolvable definition reads unset, and an unparseable value reads as
its raw text and `null`. An assignment never shows its task's value.

Resources are addressed by their own UID (#1588). `resource.list {}` reports
every resource and `resource.get {uid}` one: `uid, id, name, type` (`work`,
`material` or `cost`), `initials, group, code, email, material_label`,
`max_units` (a fraction; `null` for a material or cost resource, which has
none), `standard_rate` and `overtime_rate` (currency per hour, per unit for a
material), `cost_per_use` (currency units), `accrue_at` (`Start`, `End` or
`Prorated`), `base_calendar` (`{uid, name}`: the base calendar the resource's
own calendar derives from, or is; the plan's default when it has none),
`notes`, and `assignments` (how many it has).

```json
{"verb": "resource.add", "args": {"name": "Bob", "max_units": "50%", "standard_rate": 30, "group": "Crew"}}
{"verb": "resource.add", "args": {"name": "Steel", "type": "material", "material_label": "t", "standard_rate": 120}}
{"verb": "resource.set", "args": {"uid": 2, "overtime_rate": 45, "cost_per_use": 100, "accrue_at": "End"}}
{"verb": "resource.set", "args": {"uid": 2, "base_calendar": "Night Shift", "notes": null}}
{"verb": "resource.del", "args": {"uid": 2}}
```

`resource.add {name, type?, ...}` makes a work resource at 100%, costs prorated,
unless the fields say otherwise, and replies with the resource. `resource.set
{uid, ...}` changes any of `name, type, initials, group, code, email,
material_label, max_units, standard_rate, overtime_rate, cost_per_use,
accrue_at, base_calendar, notes` (at least one): `null` or `""` clears a text
or a rate, `max_units` is a number or `"50%"` (a work resource's only), a rate
a number or numeric string of currency units, `base_calendar` a base calendar's
name or uid. The name is what the Resource Names cell and `assign.add` go by,
so it is unique ignoring ASCII case, not a number and holds no comma. The type
prices and schedules the resource's assignments, so it changes only while it
has none. A rate edit keeps cost rate table A's row in effect in step (the
assignments cost from the table when it has rows), and a `max_units` edit the
availability period in effect (the leveler takes capacity from the periods when
there are any); "in effect" is at the plan's current date, else its status
date, else its start. The assignments' costs and the task and resource totals
refresh as after any edit. `resource.del {uid}` removes the resource with its
assignments, each as the Resource Names cell removes a name (so an
effort-driven task keeps its work across the assignments left), and its own
derived calendar when nothing else uses it; the resources after it move up one
ID. The reply is `{deleted, assignments: [uid…]}`. Each verb is one undo step,
a value the resource already has records none, and every argument is checked
first, so a rejected call leaves the plan untouched.

Leveling has two modes. The display overlay (#1589): `level.all {}` shows the
plan leveled, as Resource > Level > Level All does (tasks delayed so no work
resource is booked past its capacity; see the leveler's rules in PROJECT.md),
and `level.clear {}` shows it as scheduled again. Neither is an undo step,
neither dirties the plan, and both reply `{leveled, overallocated}`, the count
of work resources still booked past their capacity as shown; `proj.path`
reports `leveled`. `level.overallocations {}` lists those resources, earliest
first, each with `uid, name, max_units, peak_units` (1.0 = 100%) and `first`,
the first overallocated instant, where Project's Next Overallocation goes.

Leveling as a plan edit (#1594): `level.selection {uids: [uid…], options?}`
(Level Selection; a summary stands for its subtasks) and `level.resource
{resource, options?}` (Level Resource, a uid or a name) run the leveler with
only those tasks free to move, every other task taking no delay of its own
and booked at its current dates (an automatic one still follows its links
once the delays are written, so the pass repeats while a round still
changes the overallocation (a smaller overbooked extent, or conflicts not
seen before) and drops a round that leaves the same conflicts; a conflict
that remains is reported as
overallocated, and a later pass resolves it only with the follower in its
scope or with `clear_first` off),
and write each moved task's own `LevelingDelay`
(elapsed minutes from the start its leveled predecessors drive it to, so a
task that only follows a delayed predecessor records none, as Project does;
stored in tenths of a minute as Project does) and pre-leveled dates (its
unleveled start and finish) as one undo step. `options` is a `level.options`
object applied to that pass only; the plan's options stay as they are. The scheduler honours a stored delay, so the leveled
dates are the plan's dates and a save writes them; a task carrying one reports
`leveling_delay_min` in `task.get`/`task.list`. The reply is `{changed,
delayed, overallocated, tasks: [{uid, leveling_delay_min, start}]}`: `changed`
counts the tasks whose stored values changed (0 records no step), `delayed`
those left with a delay. `level.clear {uids: [uid…]}` or `{all: true}` is Clear
Leveling as an edit, removing the delays and replying `{cleared,
overallocated}`. `level.options {}` reads Project's Leveling Options as plan
options and `level.options {order?, within_slack?, adjust_assignments?,
split?, clear_first?}` sets them, one undo step: `order` is `ID`, `Standard`
(the default: dependencies, then the plan's row order) or `Priority` (the
highest priority first; priority 1000 is never leveled); `within_slack` never
delays a task past its total slack nor moves the project finish or turns a
task's total slack negative (a task whose delay would do either, through a
summary's percentage lag, stays put, overallocated);
`clear_first` (default true) drops the
targeted tasks' stored delays before a pass, else the pass builds on them;
`adjust_assignments` and `split` are kept with the plan, the leveler delaying
whole tasks.

Calendars are addressed by `calendar`, a uid or a name (ASCII case ignored; a
name wins when a calendar is named like a number, a JSON number is always a
uid) (#1605). `cal.list {}` lists them, base calendars first: `uid, name, base`
(`{uid, name}` of the calendar a derived one inherits from, `null` for a base
calendar), `default` (the project calendar), `resources` and `tasks` (the uids
of what uses it). `cal.get {calendar}` reads one: its resolved `week` (seven
days from `Sun`, each `day, working, times` as `[["08:00","12:00"], …]` and
`stated`, whether the calendar states that day itself), its `exceptions`
(`index, name, from, to` as `YYYY-MM-DD`, `working, times`, and `recurring`
for a repeating pattern the model keeps but does not schedule) and its
`work_weeks` (`index, name, from, to, week`: the days the work week states,
`stated: true`, the rest shown from the calendar's default week chain; what a
date in the week works, a base's covering work week included, is `cal.day`'s
answer). `cal.day {calendar, date}` says what the calendar works on a date
and where that comes from, as Change Working Time's "Working times for" and
"Based on" do: `{date, working, times, based_on: {kind, calendar, name}}` with
`kind` `exception`, `work_week` or `default`.

```json
{"verb": "cal.add", "args": {"name": "Night Shift", "base": "Standard"}}
{"verb": "cal.set", "args": {"calendar": "Night Shift", "week": {"Fri": {"working": false}, "Sat": {"times": [["09:00","13:00"]]}}}}
{"verb": "cal.exception.set", "args": {"calendar": "Standard", "name": "Founders' Day", "from": "2026-03-03", "to": "2026-03-03"}}
{"verb": "cal.workweek.set", "args": {"calendar": "Standard", "name": "Crunch", "from": "2026-03-09", "to": "2026-03-13", "week": {"Sat": {"times": [["08:00","12:00"]]}}}}
{"verb": "cal.del", "args": {"calendar": "Night Shift"}}
```

`cal.add {name, base?, copy?}` adds a calendar: derived from `base` (it states
no day of its own until `cal.set` does), else a base calendar with Project's
standard week, or a copy of the base calendar `copy` (its week, exceptions
and work weeks; a derived calendar is refused, as Project's Create New Base
Calendar offers base calendars only); names are
unique ignoring ASCII case. `cal.set {calendar, name?, base?, week?}` renames,
rebases a derived calendar (never a base one, never onto itself) and sets days
of the default week: `week` is an object of weekdays (`Mon`, `monday`, …) to
`{working?, times?}` (`times` the day's working times, in order and not
overlapping; `working: false` a non-working day; `working: true` without times
Project's standard day; `null` on a derived calendar's day inherits the base
again). `cal.exception.set {calendar, index?, name?, from, to, working?,
times?}` adds (no `index`) or replaces (by `index`) a date-range exception as
Project writes one (non-working unless given times); a replace sets the dates
and the day and keeps the name unless `name` is given (`""` clears it); a repeating exception
(`recurring: true`) is read only: neither replaced nor removed. `cal.exception.del
{calendar, index}` removes a date-range exception; `cal.workweek.set {calendar,
index?, name?, from, to, week}` (`week` required: the days the work week
states, `{}` for none, since a replace drops the days not given) and
`cal.workweek.del {calendar, index}` do the same for work
weeks. `cal.del {calendar}` removes a calendar nothing uses: not the project
calendar, no task's or resource's, no other calendar's base. Each edit is one
undo step, a value the calendar already has records none, every argument is
checked first (a day that is not `{working?, times?}` or `null` is refused,
never read as a non-working day), and an edit that would leave a calendar a
task schedules on without working time is refused, as is `task.set` or
`proj.set` adopting a calendar that has none.

File handling differs from the TUI:

- `proj.save {"path"?: "..."}` never opens a dialog. Without a path it saves
  `.yppx`/`.xml` in place; imported `.mpp` and untitled projects require a path.
  Explicit paths accept `.yppx`/`.xml`, add `.yppx` when extensionless, and
  reject `.mpp`. Saving commits a valid pending cell edit first; invalid cell
  input blocks the write. A subsequent I/O failure preserves the file binding
  and retains the committed edit in memory, including its dirty flag and history.
  A successful save clears undo and redo, as in Project (#863). A save to a
  type that drops Display on Timeline or Marked (any but the built-in `.yppx`)
  adds `note`, the sentence the status gives ("Display on Timeline is not
  saved in .xml files; save as .yppx to keep it"), to the reply (#1618); the
  save still succeeds.
  Saves and exports normally write and sync a temporary sibling before replacing
  the destination. A failed temporary write leaves the previous file intact. On
  Unix, if the original owner/group cannot be restored on the temp, the synced
  bytes are written back into the original file to preserve ownership; an I/O
  failure during that fallback can leave partial output. Exports refuse
  destinations that identify the source file, including symlinks and hard links.
- `proj.reload` discards dirty content only after a successful load from its
  current path. Failure preserves the entire tab. Untitled tabs cannot reload.
- `proj.open {"path":"..."}` does not accept `tab`. It validates a Project
  file before changing anything, focuses a loaded same-path tab without
  replacing unsaved content, recovers a same-path placeholder when loading now
  succeeds, or appends a new tab. Activation uses the normal tab lifecycle.
- `proj.new {}` appends a blank Project tab and activates it through the same
  handler as the Backstage › New › Project card, so the plan is the app's
  blank one: titled and named `Project<N>` from the run-wide counter
  (`Project1`, `Project2`, …, never reused), no extension, no tasks, no path.
  It replies with `proj.path` for the new tab. It takes neither `tab` nor
  `name`; save the plan with `proj.save {"path":"..."}` to give it a file. It
  is refused while a dialog is open on the active tab.
- While the desktop suite's close prompt (`Save your changes to this file?`,
  or a window close's per-document question) is open on any tab, `proj.open`,
  `proj.save`, `proj.reload` and every editing verb are refused with
  `a dialog is open: <title>`; reads still answer. Otherwise an edit, save or
  reload dismisses the Project tab's dialogs unapplied.

For example, the repository's CLI sends raw control requests (PowerShell;
use your explicit config root in place of `$env:APPDATA` when overridden):

```powershell
target/debug/uiharness.exe --ctl "$env:APPDATA/suite/ctl" call proj.path '{}'
target/debug/uiharness.exe --ctl "$env:APPDATA/suite/ctl" call task.list '{"tab":"schedule.xml"}'
target/debug/uiharness.exe --ctl "$env:APPDATA/suite/ctl" call task.set '{"tab":"schedule.xml","uid":2,"duration":"3d"}'
```

Add `--instance suite-<id>` when several suite processes are running. The
equivalent Rust client resolves with
`ctlcore::client::resolve_target(&ctl_dir, "suite", Some("<id>"))`, then calls
`client.call("task.list", Json::obj(vec![]))`.

MCP clients can reach these Project tabs through `yppxy --mcp` using the existing
`yppxy_*` tools. `yppxy_list` combines live `yppxy-*` instances from yppxy's
control directory and live `suite-*` instances from the suite's control directory;
rows include `app` (`yppxy` or `suite`). With one live instance it is selected
automatically. With several, pass `target`, an instance/pane-id substring; ambiguity
is checked across both applications. An absent discovery directory is ignored.
Set `DOCXY_CONFIG_DIR` in the MCP process too if the suite uses that override.
The suite directory uses the OS config directory (or `.` if unavailable) otherwise.

Every instance-addressed `yppxy_*` tool accepts optional `tab` with the suite
selector rules above. For example, `yppxy_tasks` with
`{"target":"suite-","tab":"schedule.xml"}` reads that live Project tab, and
`yppxy_set` with `{"target":"suite-","tab":2,"uid":7,"duration":"3d"}` edits
UID 7 in tab 2. Passing `tab` to a standalone yppxy instance is an error.
The bridge does not add Word/Sheet tools or a suite skill.

## Two panes in one agwinterm session

A session holds up to two panes via a split. From the Claude pane:

```bash
agwintermctl split on                 # split the current pane
agwintermctl tree --json              # read back the new pane id
agwintermctl session type --target <paneB> 'docxy mydoc.docx\n'
```

Or manually: focus the pane, press **Ctrl+D**, and launch `docxy <file>` in the
new pane. (`agwintermctl session new` makes a *separate* session, not a split.)

## Discovery

On startup each editor writes a discovery file to
`%APPDATA%\<app>\ctl\<instance>.json` (Windows) or
`$XDG_CONFIG_HOME/<app>/ctl/<instance>.json` (Unix) — `<app>` being `docxy`,
`xlsxy`, or `yppxy` — where the instance is:

- `<app>-<AGWINTERM_SESSION_ID>` inside an agwinterm pane — and
  `AGWINTERM_SESSION_ID` **is the pane id** shown in `agwintermctl tree`, so an
  agent that knows the editor's pane id knows its discovery file exactly; or
- `<app>-<pid>` otherwise.

The file is `{"instance","port","token","pid"}`. Connect to `127.0.0.1:<port>`
and present `token` on every request. Stale files (editor gone) are swept the
next time any docxy starts; a client should also treat "connection refused" as
"not running" and move on.

## Protocol

One JSON object per line; one reply line per request:

```text
→ {"token":"…","verb":"doc.read","args":{"start":1,"end":3},"id":7}
← {"ok":true,"result":{ … },"id":7}
← {"ok":false,"error":"block 9 out of bounds","id":7}
```

`id` is optional and echoed back. Addressing is by **top-level block index**
(position in the document body); `doc.read`/`doc.outline` report each block's
`kind` so you know which indices are `paragraph`s — the ones the edit verbs take.

## Verbs

| Verb | Args | Result |
|---|---|---|
| `app-info` | — | the build: `{version, commit, short_commit, branch, commit_date, dirty, last_pr, issue, ahead, built_at, profile, target, host, kind, manual, summary, …}`: `kind` is `release`, `ci` or `local`; `manual` is `kind == local \|\| dirty` (#1023) |
| `doc.path` | — | `{path, format, modified, blocks, protection?, watermark?, final?}` — `final: true` only when Word marked the document as final |
| `doc.edit-anyway` | — | `{path, …, was_final}` — Word's Edit Anyway: clears Mark as Final so edits are allowed and a save writes the document without the mark |
| `doc.outline` | — | `{headings:[{index, level, text}]}` |
| `doc.read` | `{start?, end?}` or `{range?:"a..b"}` (default: whole doc) | `{total, start, end, text, blocks:[{index, kind, text, heading?}]}` |
| `doc.find` | `{query, case_sensitive?}` | `{query, count, matches:[{path, start, end, block?, text?}]}` — `start`/`end` are editor offsets (see notes) |
| `doc.replace-range` | `{start, end?, text, markdown?}` | `{replaced, total}` |
| `doc.insert` | `{at, text, markdown?}` | `{total}` |
| `doc.append` | `{text, markdown?}` | `{total}` |
| `doc.save` | — | `{path, …}` |
| `doc.reload` | — | `{path, …}` (re-reads the file, dropping unsaved edits) |
| `doc.open` | `{path}` | `{path, …}` |
| `doc.compare` | `{original, revised}` | `{path, insertions, deletions, skipped:[{kind, index?, revision?}]}` — Review ▸ Compare: opens a new, unsaved `Compare Result N.docx` (beside the revised file) whose tracked changes turn the original into the revised `.docx`; neither source is written. Refuses while the open document has unsaved changes. `skipped` kinds: `table`, `object`, `formatting` (original property markup whose namespace prefix the revised document binds differently; reported once), `note-ref`, `unsupported-revision`, `paragraph-mark` |
| `doc.export` | `{format:"markdown"\|"text"}` | `{format, text}` — the **live buffer** |
| `doc.export-pdf` | `{path}` | `{path}` (absolutized; refuses to overwrite — same `already exists:`/`bad path:`/`create failed:` error family as creating a new file) |
| `doc.comments` | — | `{comments:[{id,author,initials,date,text,anchor,resolved}]}` |
| `doc.comment-resolve` | `{id, resolved?}` | `{id,resolved}` — Review ▸ Resolve / Reopen: `w15:done` in `commentsExtended.xml` on save (the part, its relationship and the comment's `w14:paraId` are created when absent; reply threads and unknown attributes are kept). Without `resolved` the comment toggles. Not an undo step; comments-only protection allows it |
| `doc.comments-delete-all` | — | `{deleted}` — Review ▸ Delete All: every comment and its anchors (text stays), ONE undo step that brings markers and records back |
| `doc.notes` | — | `{notes:[{id,kind:"footnote"\|"endnote",text}]}` |
| `doc.header` / `doc.footer` | — | `{blocks:[{index,kind,text}]}` (empty list if the document has none) |
| `doc.metadata` | — | present-if-set keys: `{title?,author?,subject?,keywords?,comments?,last_saved_by?,revision?,created?,modified?}` |
| `doc.stats` | — | `{words, chars, paragraphs, blocks}` |
| `doc.replace-all` | `{query, text, case_sensitive?}` | `{replaced}` |
| `doc.undo` / `doc.redo` | — | `{done}` (`false` = nothing to undo/redo) |
| `doc.format` | `{start, end?, patch}` | `{formatted}` — block count; ONE undo checkpoint over the whole range |
| `doc.set-style` | `{start, end?, style?, align?}` | `{styled}` — block count; ONE undo checkpoint |
| `doc.page-color` | `{color:"#RRGGBB"\|"none"}` | `{pageColor, changed}` — Design ▸ Page Color; a package edit with no undo step; refuses Markdown (unlike `doc.format`/`doc.set-style`) |
| `doc.watermark` | `{text, layout?, font?, color?}` or `{remove:true}` | `{watermark, changed}` — Design ▸ Watermark; the header parts are package edits and the new header references are ONE undo step; refuses Markdown. When the document cannot take a header the error can follow a partial edit (existing watermarks already removed) — the message says so |
| `doc.page-borders` | `{border:"none"\|"box"\|"shadow", color?}` | `{pageBorders, changed}` — Design ▸ Page Borders on every section as ONE undo step; refuses Markdown |
| `doc.revisions` | — | `{count,revisions:[…]}` in document order, including stable target, kind, metadata, support state, nesting, and editor-safe locations |
| `doc.revision-current` | — | `{count,revision}` for the navigation selection or change at the caret; `revision:null` when none |
| `doc.revision-next` / `doc.revision-previous` | — | `{count,revision}` after selecting the wrapping next/previous change |
| `doc.revision-accept` / `doc.revision-reject` | `{revision}` | structured applied/stale/unsupported/malformed outcome |
| `doc.revisions-accept-all` / `doc.revisions-reject-all` | — | `{total,applied,outcomes:[…]}` from one undoable transaction |
| `doc.track-changes` | — | `{enabled, author}` — whether edits are recorded as tracked changes, and as whom |
| `doc.track-changes-set` | `{enabled}` | `{enabled, author}` — Review ▸ Track Changes: typing, paste, Replace and deletions are then recorded (`w:ins` / `w:del`, stamped with the reviewer and the time) and the document saves with `w:trackRevisions`. Not an undo step (the setting is package metadata). Refuses Markdown documents; while on, `doc.insert` / `doc.append` / `doc.replace-range` with `markdown:true` are refused (plain text is recorded) |
| `doc.display-mode` | `{mode?}` | `{mode, label, editable}` — Review ▸ Display for Review: `all`, `simple`, `none` (No Markup) or `original`. A view only: never a mutation, never saved. While `none` or `original` is shown every edit verb is refused with `protection_denied:display_mode` (comment verbs still work) |

Notes:

- In `text`, `\n` separates paragraphs, so `doc.insert`/`doc.append`/
  `doc.replace-range` can add several paragraphs at once.
- Edit verbs require **paragraph** endpoints (not tables/raw); mid-range blocks
  of any kind are replaced.
- A `doc.replace-range` is a delete-then-insert — the same two undo steps as a
  paste over a selection in the UI.
- **`doc.export` reads the live buffer.** Unlike opening the saved `.docx` in
  another tool, `doc.export`'s Markdown/text reflects **unsaved** edits —
  it serializes `editor.doc`, never the file on disk. This is the same
  live-buffer guarantee every read verb already has (`doc.read`, `doc.outline`,
  …); it's called out here because "export" more easily reads as "export the
  saved file" than "read" does. `xlsxy`'s `wb.export-csv` (below) is the same
  differentiator: both let an agent capture the document/workbook exactly as
  it currently stands, mid-edit, without a `doc.save`/`wb.save` first.
- **`doc.header`/`doc.footer` read the *default* section variant only.**
  A document can have distinct first-page and even-page headers/footers;
  those aren't surfaced by these verbs — only `app.headers.default`/
  `app.footers.default`.
- **`doc.find` and `doc.replace-all` see only the text the editor can edit.**
  A paragraph's editable text is its runs, tabs and breaks, including those
  inside hyperlinks, plus one offset (U+FFFC) for each field that shows a
  result, each equation and each inline (not floating) picture: each is
  edited as one unit, as in Word. Text it only shows is not
  searched or replaced: tracked changes (`w:ins`/`w:del`), field results,
  footnote/endnote references, an equation's text, SmartArt, chart titles and
  inline text boxes, including any of these inside a hyperlink. A link's bookmarks and
  proofing marks (`w:proofErr`) don't hide its text, and an edit keeps them in
  place. A match's `start`/`end` count only editable text (a field, an
  equation or an inline picture counting one), while `text` is the paragraph's full
  plain text (the form `doc.replace-range` round-trips), which includes the
  rest. So `text[start..end]` is the match only when the paragraph holds
  nothing but editable text; otherwise don't splice `text` at those offsets.
  A text box's own paragraphs are still searched and replaced, as matches
  under their own `path` (with no `block`/`text`). The editor's own Find bar
  (a person's, not these verbs) also shows the text it only draws, as
  read-only matches it can go to but never replaces.
- `doc.replace-all` and `doc.undo`/`doc.redo` no-op cleanly: a `query` that
  matches nothing, or an undo/redo on an empty stack, reports `replaced:0`/
  `done:false` and does **not** mark the document modified or flash the
  agent-status dot — nothing actually changed.

### DOCX protection and watermark behavior

`doc.path` reports a human-readable `protection` value when a document declares
one: `read-only` (including password-backed write protection), `comments only`,
`formatting locked`, `form fields only`,
`tracked changes only`, `restricted editing`, or the advisory
`read-only (recommended)`. The optional `watermark` value contains the first
applied text watermark, or `picture (preview unavailable)` /
`unsupported (preview unavailable)` when no text preview exists. These fields
are status hints; mutation policy uses parsed OOXML metadata rather than these
labels.

The terminal TUI and control dispatcher use the same five mutation classes.
MCP edit tools are thin mappings to those control verbs, so they inherit the
same checks and do not maintain a second policy table:

| Protection state | Content | Structure | Formatting | Comments | Package metadata |
|---|---:|---:|---:|---:|---:|
| absent, disabled, or recommendation-only write protection | allow | allow | allow | allow | allow |
| password-backed write protection | deny | deny | deny | deny | deny |
| enforced read-only | deny | deny | deny | deny | deny |
| enforced comments-only | deny | deny | deny | allow | deny |
| enforced formatting-only | allow | allow | deny | allow | allow |
| enforced forms-only | deny | deny | deny | deny | deny |
| enforced tracked-changes-only | deny | deny | deny | deny | deny |
| enforced unknown mode | deny | deny | deny | deny | deny |

The current mutating control/MCP operations cover Structure
(`doc.replace-range`, `doc.insert`, `doc.append`), Content (`doc.replace-all`,
`doc.undo`, `doc.redo`, `doc.revision-accept`, `doc.revision-reject`,
`doc.revisions-accept-all`, `doc.revisions-reject-all`), Formatting
(`doc.format`, `doc.set-style`, `doc.page-color`, `doc.watermark`,
`doc.page-borders`), Comment (`doc.comment-resolve`,
`doc.comments-delete-all`: the only automation edits comments-only protection
allows) and Package metadata (`doc.track-changes-set`). Display for Review
(`doc.display-mode`) is view state, not a mutation, but No Markup and Original
show text that is not the document's, so while either is chosen every edit
route except Comment is refused with `protection_denied:display_mode`.
Markdown control/MCP inserts that carry styles, numbering, or direct run
formatting additionally require Formatting authorization.
Read, navigation, inspection, export, same-format save, open/reload, compare, and
new-file operations remain available. Cross-format Save As in the TUI is package
metadata and is protected; same-format save only persists already-authorized
changes and is not a new mutation. When nothing was edited, the original main
document XML is preserved verbatim rather than regenerated.

Denied control and MCP requests return
`protection_denied:<stable_code>: <explanation>`, where `<stable_code>` is one
of `read_only`, `comments_only`, `formatting_locked`, `forms_unsupported`,
`tracked_changes_unsupported`, `unsupported_mode`, or `marked_final`. The check runs before
argument parsing and before any mutation, so a rejected request does not alter
the document, package parts, caret, undo/redo stacks, dirty state, or save
state. Invalid arguments and unknown verbs retain their existing non-protection
errors.

A document Word marked as final (`_MarkAsFinal` = true in
`docProps/custom.xml`) refuses every mutating verb with
`protection_denied:marked_final` until `doc.edit-anyway`, which removes the mark
from the package without modifying the document; a later save writes it as an
ordinary document. The TUI asks "Edit anyway?" at the first refused edit. There
is deliberately no MCP tool for Edit Anyway: unlocking a final document is a
control-surface decision.

Forms-only, tracked-changes-only, and unknown enforced modes deliberately fail
closed. docxy cannot yet make conforming form-field-only edits, and a
tracked-changes-only document still refuses ordinary edits even though Track
Changes can now record them (turn it on, or use Word, after removing the
protection); use Word for those edits until those editing models exist. Recommendation-only `w:writeProtection` is different: the
TUI shows a warning and `doc.path` reports `read-only (recommended)`, but all
edits remain allowed. A password/hash-backed declaration is enforced read-only
until docxy can verify the password.

In page view, applied text watermarks are rendered as muted page overlays using
the correct inherited default/first/even header. They are not part of document
text, selection, copy/export, caret/hit testing, or saved OOXML. Picture and
unsupported watermarks receive a page-associated `preview unavailable`
fallback. The status fields above remain available to control/MCP clients; the
overlay itself is visual TUI state and is not returned as document content.
The exhaustive route mapping is maintained in
[`docx-mutation-inventory.md`](docx-mutation-inventory.md).

### Tracked-change review

`doc.revisions` is the discovery call for review automation. Its `revision`
values are document-local stable ids encoded as strings; pass one unchanged to
`doc.revision-accept` or `doc.revision-reject`. Each entry reports `ordinal`,
`depth`, `kind`, `supported`, `current`, `start`, and `end`, with `parent`,
`scope`, `unsupported_kind`, `id`, `author`, and `date` when applicable.
Navigation wraps and updates the live editor's review selection; it does not
edit the document or create an undo entry.

Supported kinds are insertions, deletions, and property changes in run,
paragraph, table, row, cell, and section scopes. Accepting an insertion keeps
its content; rejecting it removes the content. Accepting a deletion removes its
content; rejecting it restores ordinary content. Accepting a property change
keeps current properties, while rejecting restores the prior snapshot. A
`paragraph mark insertion`/`paragraph mark deletion` is a tracked change of a
paragraph mark: accepting a mark deletion or rejecting a mark insertion joins the
paragraph with the next paragraph in its container (taking that paragraph's
properties), so top-level block indices shift — refresh them from `doc.outline`
or `doc.read` afterwards. Nested bulk changes are transformed innermost-first and reported in their original
document order. See [`docx-revision-inventory.md`](docx-revision-inventory.md)
for the complete fidelity and exclusion contract.

A successful single action is one undo step. An all-action applies every
supported initial target as one undo step and returns a per-target outcome;
unsupported or malformed records remain untouched. Applied results have
`status:"applied"`, `revision`, `action`, and `kind`. No-op results use
`status:"error"` and a structured `error.code`: `stale_revision`,
`unsupported_revision`, or `malformed_revision`. Refresh `doc.revisions` after
an action instead of reusing a removed target.

Review actions use the central Content mutation policy. In particular,
enforced tracked-changes-only protection does not grant permission to make
ordinary untracked edits or to accept/reject imported changes; those requests
fail with `protection_denied:tracked_changes_unsupported`. Reads and review
navigation remain available.

### Markdown-formatted writes

`doc.insert`, `doc.replace-range`, and `doc.append` all take an optional
`markdown` boolean (default `false`). `markdown:false` (or the arg omitted)
is byte-identical to today's plain-text behavior — `text` becomes one
paragraph per `\n`-separated line. `markdown:true` parses `text` as Markdown
and splices the resulting **blocks** (headings, styled runs, lists, tables,
…) into the body at the same position the plain-text form would target, into
the document's **existing** content — not a fresh package. Replies are
unchanged (`{total}` / `{replaced, total}`); undo-step parity with the
plain-text form is preserved (`insert`/`append` = one undo step;
`replace-range` = two steps when the replaced range is non-empty, one when
it's empty — same as plain text on the same range). An empty/whitespace-only
`text` that parses to zero blocks errors `"empty markdown"` and touches
nothing (no splice, no undo entry, no dirty flag). Undoing a markdown write
reverts the spliced *content*, but any style/numbering definitions it ensured
(`Heading1`, a list's numbering part, …) remain in the package — deliberate,
since ensures aren't checkpointed onto the undo stack.

Every construct below was verified spliced into an **existing** document
(not just a freshly generated one), including its round-trip through
`doc.export {format:"markdown"}`:

| Construct | Result |
|---|---|
| Headings `#`..`######` | Works — styles auto-ensured. |
| Bold / italic / strike | Works. |
| Inline code | Works structurally (round-trips); the `Code` character style is **not** auto-ensured (see below) — inline code never renders monospace in the TUI or PDF today regardless, a pre-existing, unrelated gap. |
| Links | Works. |
| Nested bullet lists | Works — all 9 indent levels are ensured (not just the top one), so a nested item gets a real marker, not a stray numeral. |
| Nested ordered lists | Works — all 9 indent levels are ensured (not just the top one), so a nested item gets a real marker, not a stray numeral. |
| Tables | Works. |
| Blockquote | Works — styles auto-ensured. |
| Horizontal rule | Works. |
| Fenced code (generic) | Works — styles auto-ensured. |
| Fenced code with a language tag | Same as generic fenced code; the language tag itself isn't preserved (pre-existing `from_markdown` limitation, unrelated to this feature). |
| `$inline math$` | Works. |
| `$$display math$$` | Works. |
| ` ```mermaid ` fences | Works. |

14 rows covering all 15 spec-listed constructs (`Bold / italic / strike`
bundles three) land correctly — nothing degrades silently. "Styles
auto-ensured" means: when a markdown write references a paragraph style the
target `.docx` doesn't already define (`Heading1`–`Heading6`, `Quote`,
`SourceCode`), the write injects that style's definition into `styles.xml`
first (strictly additive — an existing definition with the same id is left
byte-untouched), so headings/blockquotes/fenced code render correctly in
Word even when spliced into a package that never had those styles, not just
one built fresh from Markdown. The one deliberate exception is `Code`: it's
a run-level *character* style (`w:rStyle`), not a paragraph style, so it
falls outside this auto-ensure mechanism — inline code's `<w:rStyle
w:val="Code"/>` reference is written on save regardless, but the style
definition itself is only ensured for the six paragraph styles above.

### Formatting and styles

`doc.format {start, end?, patch}` applies direct run-level formatting to
every run in the block range `[start, end]` (`end` default `start`). Both
endpoints must be **paragraphs** (the same `require_para` rule other range
verbs use); a table block mid-range is skipped (untouched) but still counted
toward `formatted`. `patch` is an object with at least one of these eight
keys:

| Key | Type | Notes |
|---|---|---|
| `bold` | boolean | **set-to-value**, not toggle — `bold:true` on an already-bold run is a no-op on that run |
| `italic` | boolean | set-to-value |
| `underline` | boolean | set-to-value |
| `strike` | boolean | set-to-value |
| `color` | string | `"#RRGGBB"` |
| `highlight` | string | one of `yellow`, `green`, `cyan`, `magenta`, `red`, `blue`, `lightGray`, `darkYellow`, or `"none"` (clears the highlight) |
| `font` | string | any font-name string, unvalidated |
| `size` | number | points, fractional allowed (e.g. `10.5`) |

Errors mirror `cell.format`'s family: an empty patch → `"patch needs at
least one key"`; an unknown key → `"unknown patch key '<key>'"`; a malformed
value → a key-specific message (`"bad color '<v>' (want \"#RRGGBB\")"`,
`"bad highlight '<v>' (want one of yellow, green, cyan, magenta, red, blue,
lightGray, darkYellow, or none)"`, `"bad size '<v>' (want a positive number
of points)"`). `{formatted:N}` is
the number of blocks in `[start, end]` (tables included in the count even
though they're skipped structurally); a patch that changes nothing (e.g.
reapplying an already-set value) still checkpoints, matching `cell.format`'s
own always-snapshot behavior. **ONE undo checkpoint per call**, regardless
of how many keys the patch carries or how many blocks the range spans.

`doc.set-style {start, end?, style?, align?}` requires at least one of
`style`/`align` (`"set-style needs 'style' or 'align'"` otherwise, both
omitted). `style` accepts the Wave-2 markdown paragraph-style set —
`Heading1`–`Heading6`, `Quote`, `SourceCode` — plus `Normal`, which clears
the paragraph back to the default style. An unknown id errors naming it and
listing the full accepted set. Applying any of the seven non-`Normal` styles
runs the same `ensure_styles` mechanism Wave-2's markdown writes use
(strictly additive), so the paragraph actually renders styled in Word even
in a package that never defined that style before — `Normal` skips this,
since it only clears a reference rather than requiring one. `align` accepts
`left`, `center`, `right`, `justify` (`"bad align '<v>' (want
left/center/right/justify)"` otherwise). **ONE undo checkpoint per call**,
whether `style`, `align`, or both are given together.

On a `.md` (markdown-editor) tab, `doc.format`'s `underline`/`size` keys and
`doc.set-style`'s `align` still apply to the live buffer and report success —
but Markdown has no syntax for underline, alignment, or font size, so the next
save (`docx_to_md`) silently drops them; an agent formatting a markdown tab
this way won't see the change survive a save/reload.

## MCP (native tools in Claude Code)

`docxy --mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io)
stdio server that exposes the verbs as native tools — no shell glue, and Claude
Code's own permission prompts apply. It is a thin client of a running docxy
(discovered via the ctl directory above); it opens no document itself, except
via `docxy_new`, which creates the file on disk before handing off to an
instance to open it.

```bash
claude mcp add docxy -- docxy --mcp
```

The desktop suite has its own, for every tab it has open:
`claude mcp add suite -- <path>/suite --mcp` ([suite-control.md](suite-control.md)).

Tools: `docxy_list`, `docxy_new`, `docxy_status`, `docxy_outline`, `docxy_read`,
`docxy_find`, `docxy_replace_range`, `docxy_insert`, `docxy_append`,
`docxy_save`, `docxy_export`, `docxy_export_pdf`, `docxy_comments`,
`docxy_notes`, `docxy_header`, `docxy_footer`, `docxy_metadata`, `docxy_stats`,
`docxy_replace_all`, `docxy_undo`, `docxy_redo`, `docxy_format`,
`docxy_set_style`, `docxy_revisions`, `docxy_revision_current`,
`docxy_revision_next`, `docxy_revision_previous`, `docxy_revision_accept`,
`docxy_revision_reject`, `docxy_revisions_accept_all`,
`docxy_revisions_reject_all`, `docxy_compare`, `docxy_page_color`,
`docxy_watermark`, `docxy_page_borders`, `docxy_comment_resolve`,
`docxy_comments_delete_all`, `docxy_display_mode`, `docxy_track_changes` and
`docxy_track_changes_set` (40 total). Each edit
tool maps to the matching verb — except `docxy_new`, which composes a file
create with a `doc.open` — and results come back as JSON text. When several
docxy editors are open, pass `target` (a substring of the instance/pane id) to
pick one — `docxy_list` shows what's running. So the whole flow is: split the
pane, open a document in docxy, and ask Claude to "tighten the second paragraph
of my open document" — it calls `docxy_read` then `docxy_replace_range`, and you
watch the pane change live.

## Example (shell)

```bash
d=$APPDATA/docxy/ctl/docxy-$AGWINTERM_SESSION_ID.json     # docxy's pane, if it's your sibling
port=$(jq -r .port "$d"); tok=$(jq -r .token "$d")
send() { printf '{"token":"%s","verb":"%s","args":%s}\n' "$tok" "$1" "$2" | nc 127.0.0.1 "$port"; }

send doc.outline '{}'
send doc.read '{"start":1,"end":2}'
send doc.replace-range '{"start":1,"text":"A tighter second paragraph."}'
send doc.save '{}'
```

## VS Code tabs

The [`offxy` VS Code extension](../offxy-vscode) gives every open `.docx`/
`.xlsx` tab its own ctlcore-compatible control server
(`offxy-vscode/src/ctlserver.ts`) — discoverable and drivable exactly like a
terminal docxy/xlsxy pane: same discovery directory, same wire protocol, same
verb tables above (`doc.*` for Word tabs, the xlsxy verbs below for Excel
tabs). A tab's instance id is `<app>-vscode-<basename>-<pid>-<n>` (e.g.
`docxy-vscode-report_docx-4821-1`, where `4821` is the extension host's process
id), so it lists alongside terminal instances (`docxy-<pid>` /
`docxy-<AGWINTERM_SESSION_ID>`) in the same discovery dir and in
`docxy_list`/`xlsxy_list`. The pid keeps ids distinct across two VS Code
windows that open a same-basename file, which would otherwise mint the same
`<basename>-<n>` in both and clobber each other's discovery file. A tab exposes
**exactly** the terminal verb
surface, nothing more (except xlsxy's `wb.properties`/`wb.set-properties` and the
page-layout and printing verbs (`page.*`, `print-area.*`, `print-titles.set`,
`page-break.*`, `print.pages`, `wb.export-pdf`) and the filter and sort verbs
(`filter.*`, `range.sort`, `sheet.rows`, `wb.clock`), which only a terminal
xlsxy answers so far; and docxy's `doc.page-color`, `doc.watermark`,
`doc.page-borders`, `doc.compare`, `doc.comment-resolve`,
`doc.comments-delete-all`, `doc.display-mode`, `doc.track-changes` and
`doc.track-changes-set`, which only a terminal docxy answers so
far, and the `app-info` build verb (#1023), which only a terminal instance and
the suite answer — a tab answers `unknown verb`): a couple of internal-only verbs the extension host
uses to compose its own `doc.path`/`wb.path` replies (`doc.blocks`, `wb.info`)
are deliberately not in the tab's exposed verb set, and are rejected as
`"unknown verb"` — same as a terminal instance, which has no arm for them at
all.

Two behaviors differ from a terminal instance — worth knowing before
scripting against a tab:

- **`doc.open`/`wb.open` opens a new tab, not an in-place swap.** VS Code's
  per-tab document model has no equivalent of the terminal apps' single
  mutable "current document"; calling `doc.open`/`wb.open` on a tab's ctl
  instance opens the target file in its *own new tab* — a wholly separate ctl
  instance — instead of swapping the current instance's content the way the
  terminal apps do. An agent that opens a file via one instance and keeps
  issuing verbs to that *same* instance is still operating on the **old**
  file; it needs to re-resolve `target` (e.g. via `docxy_list`/`xlsxy_list`)
  to reach the instance for the file it just opened. A tab's
  `doc.open`/`wb.open` reply also carries just `{path}` (the path opened),
  whereas a terminal instance returns its full `doc.path`/`wb.path` info for
  the now-current document — a tab has no single "current document" to report.
- **`doc.reload` doesn't clear VS Code's dirty flag.** It re-reads the file
  from disk and repaints the tab with the fresh content (dropping unsaved
  edits, per its documented behavior) — but unlike VS Code's own "Revert
  File" command, there's no public API for a custom editor to clear the dirty
  indicator outside the edit-event path, which would wrongly put "reload" on
  the undo stack. So immediately after a `doc.reload`, the tab's title may
  still show the dirty dot even though its content now matches disk.

**Wave-1 additions on tabs** — every new verb above (docxy and xlsxy) is
reachable on a tab exactly like the original surface, with these mechanics
worth knowing:

- **`doc.undo`/`doc.redo` land as their own labeled entries on VS Code's undo
  stack**, not as a replay of whatever was already there. The wasm undo/redo
  runs immediately, and the tab fires a *new* edit event — labeled "Agent:
  undo"/"Agent: redo" — whose own undo/redo drives the **inverse** wasm op
  (agent `doc.undo` → the event's `undo()` sends a wasm redo, `redo()` sends a
  wasm undo), keeping VS Code's stack and the wasm stack in lockstep with no
  private API. A `{done:false}` no-op (nothing to undo/redo) fires no event.
  Every other mutating verb's edit event is labeled "Agent: `<verb>`" (e.g.
  "Agent: range.set", "Agent: comment.add").
- **Agent `sheet.remove` undo restores the sheet's content, comments,
  sheet-scoped defined names, and any pivot table registrations that lived
  on it, at its original index.** A workbook with sheets `[A, B, C]` where
  an agent removes `B` and the user then presses Ctrl+Z ends up `[A, B, C]`
  again. `sheet.remove` is Delete Sheet: every cell formula, table
  calculated-column formula and defined name (global, or scoped to another
  sheet) that refers to the removed sheet reads `#REF!`, as Excel turns them,
  a 3-D span whose end sheet went shrinks to the sheets left, and the cells
  that read a rewritten one recalculate; an in-memory chart drops its
  references to the sheet. The undo gives the names, rule formulas, table
  formulas and charts their text back one by one, each unless it changed
  meanwhile. A sheet's cell formulas come back only while none of that
  sheet's cells has been edited or moved since the removal (the rewrites
  make many formulas one text, so a moved cell cannot be told from the one
  stashed); otherwise they all stay as they are, and the
  `sheet.restore-removed` reply lists that sheet in `cellsKept` (absent when
  every sheet got its formulas back). A rename of another sheet that
  rewrote one of that sheet's other formulas is no edit there. Known limits:
  a formula the removal itself rewrote that also names the renamed sheet, and
  a row or column edit of another sheet that shifts a cell a formula there
  refers to, count as edits. The sheet's Excel tables come back with it, with
  their parts (style, totals row, filter); one whose name was taken since is
  left out and named in the reply's `tablesKept` (absent when every table came
  back). An out-of-order restore brings the tables of the sheets removed
  after it back for the unwind, so their formulas read as in stack order; it
  is refused, with nothing changed, while one of those tables could not come
  back (no part kept, its name taken since, or shared with a table of another
  sheet removed from it on, or with a defined name scoped to that table's
  sheet or one removed after it): restore that sheet first (the error names
  it). The cells then recalculate. Every restore clears the undo/redo
  history, as `sheet.remove` itself does.
- **Agent sheet-removals are undoable in any order**, except that an
  out-of-order undo is refused (`cannot restore …`, nothing changed) while a
  sheet removed after it has the same name, or holds a table that could not
  come back (restore that one first). The restore is backed by a stack of
  stashes (the latest 16 removals): two consecutive
  `sheet.remove`s followed by two undos restore the second removal, then the
  first. An undo out of order (a removal with later ones still stashed, as
  after undoing a remove and then an import) restores the sheet that removal
  stashed and leaves the later ones stashed, each sheet back where it stood,
  with the conditional-formatting and validation formulas the removals turned
  into `#REF!` read as before. It never restores a later sheet of the same
  name: while one is stashed above it, the undo warns (`cannot restore …`). A removal
  older than the 16th is forgotten, and its undo shows a warning (`"Offxy:
  couldn't undo … — nothing left to reverse"` or `restore mismatch: …`),
  instead of silently failing or reviving the wrong sheet.
- **An agent `sheet.remove`/`sheet.import-csv`/`sheet.restore-removed`
  invalidates earlier grid
  edits' undo entries.** These verbs clear the workbook's own undo history
  (mirroring the terminal apps, whose package-parts churn can't be represented
  as a stack entry), so any grid edits made *before* one of them can no longer
  be reversed on the wasm stack. VS Code still holds their edit-event entries,
  so pressing Ctrl+Z past that point reports success but changes nothing.
  (Per-edit epoch tracking that would surface this as a real warning is a
  disclosed fast-follow.)
- **Comment author defaults to `"agent"` on tabs**, not the OS username — the
  terminal apps stamp new threaded comments with the OS user
  (`$USER`/`%USERNAME%`, falling back to `"xlsxy"`); a tab's `comment.add`
  with no `author` arg stamps `"agent"` instead, since there's no terminal
  session to read a username from.
- **`doc.export-pdf` on a tab is written by the extension host, not the
  wasm.** `docxcore`'s PDF exporter is std-only and can't run inside the wasm
  sandbox, so the webview renders the PDF bytes and hands them to the
  extension host, which does the exclusive-create write to disk (same
  refuses-to-overwrite / `already exists:` semantics as the terminal, which
  writes directly). The reply shape is identical either way: `{path}`. Pass an
  **absolute** `path`: a relative one absolutizes against the serving process's
  cwd, which differs between a terminal instance and the extension host.

**Wave-2 additions on tabs** — markdown-formatted writes and the two new
xlsxy formatting verbs behave exactly like their terminal counterparts, with
one undo-mechanics distinction worth knowing:

- **Markdown writes and `cell.format` are true undo-stack entries** — a
  markdown `doc.insert`/`doc.append`/`doc.replace-range` and a `cell.format`
  both land on the same wasm undo-stack group their plain-text/`range.set`
  counterparts do, so a single <kbd>Ctrl+Z</kbd> undoes the whole write (one
  step for insert/append, matching the plain-text step count for
  replace-range; one step for `cell.format` regardless of how many cells the
  range covered).
- **`col.width` undoes via an inverse, like `comment.add`/`comment.remove`**
  — it is not on the wasm undo stack at all (matching the TUI's own `F7`/`F8`
  width keys), so the tab drives it the same host-orchestrated way Wave-1's
  comment verbs work: the wasm reply carries the prior width as a
  self-describing inverse `col.width` call, and the tab's "Agent: col.width"
  edit event's own undo/redo applies that inverse (and the inverse's own
  reply carries a fresh inverse back to the width just replaced, so redo
  keeps working indefinitely) — rather than an on-stack undo replay.

**Wave-3 additions on tabs** — both new docxy verbs and `pivot.create`
behave exactly like their terminal counterparts, with the same undo-bucket
split as the rest of the surface:

- **`doc.format` and `doc.set-style` are each a true wasm undo-stack
  entry**, like `cell.format` before them — a single <kbd>Ctrl+Z</kbd> undoes
  the whole call (every block in the range, every patch key, together),
  regardless of how many blocks or keys it touched.
- **`pivot.create` undoes via the same inverse mechanism as
  `sheet.import-csv`/`sheet.remove`, not the wasm undo stack.** Its declared
  inverse is `sheet.remove` on the sheet it just created, so a single
  <kbd>Ctrl+Z</kbd> removes the new sheet AND the pivot registration
  together — both-or-neither, never a dangling pivot entry or an orphaned
  empty sheet. Redoing that removal (<kbd>Ctrl+Shift+Z</kbd>/<kbd>Ctrl+Y</kbd>)
  restores BOTH the sheet and the pivot, via the same restore path
  `sheet.remove`/`sheet.restore-removed` already use — the restored pivot's
  output is immediately correct and keeps refreshing on subsequent
  `wb.recalc` calls, same as any other pivot.

`docxy_new`/`xlsxy_new` on a tab instance opens the created document as a
**new** tab (same as `doc.open`/`wb.open`, above); with no tab alive, the
file is still created on disk but nothing opens (`"opened":false`). The
reply's `instance` names the tab that *handled the open* and still serves its
**old** document — not the fresh tab the new file landed in (found via
`docxy_list`/`xlsxy_list`) — so don't reuse it as `target` for follow-up verbs
on the new file.

See the [extension's README](../offxy-vscode/README.md#ai-assistants) for how
to point an AI assistant at these tabs (Copilot: automatic; Claude Code: a
one-liner).

## JetBrains tabs

Documents open in the [offxy-jetbrains](../offxy-jetbrains) plugin advertise
on this same surface: instance `docxy-jetbrains-<basename>-<pid>-<n>` in
docxy's ctl dir (pid keeps two IDE windows on a same-basename file distinct,
as with VS Code tabs), identical wire protocol and token semantics. Any
`docxy --mcp` session lists IDE tabs next to terminal panes and VS Code tabs;
disambiguate with `target` as usual. The `doc.*` verb surface is served by
the same `docx_ctl` engine the VS Code tabs use; host verbs
(`doc.path`/`doc.save`/`doc.reload`/`doc.open`) are answered by the IDE.
Differences from a terminal pane:

- **`doc.open` opens a new tab**, not an in-place swap — same caveat as
  VS Code tabs above: re-resolve `target` to reach the new file's instance.
- **`doc.reload` drops unsaved edits** (terminal semantics) and, unlike a
  VS Code tab, correctly clears the IDE's dirty indicator.
- **Mutating verbs land as one IDE undo step each** (a snapshot-backed
  entry) — an agent edit is one Ctrl+Z away, interleaved cleanly with the
  user's own typing.
- **`doc.undo`/`doc.redo` are rejected** ("undo is IDE-owned…"): the tab's
  undo stack belongs to the platform; driving the engine's internal stack
  from outside would desync them. Agents undo by asking the user, or by
  making the inverse edit.
- **`doc.export-pdf` is not yet implemented** on JetBrains tabs (the
  host-side exclusive-create write is a follow-up); `doc.export`
  (markdown/text of the live buffer) works.
- `doc.blocks` is internal (composes `doc.path`) and answers
  `unknown verb 'doc.blocks'` externally, same as every other surface.

**Excel tabs** (`xlsxy-jetbrains-<basename>-<pid>-<n>` in xlsxy's ctl dir)
serve the full xlsxy verb surface through `grid_ctl` (except
`wb.properties`/`wb.set-properties`, the page-layout and printing verbs and the
filter and sort verbs (`filter.*`, `range.sort`, `sheet.rows`, `wb.clock`) and
`app-info`, terminal xlsxy only for now: a tab answers `unknown verb`), with the same host-verb
split (`wb.path`/`wb.save`/`wb.reload`/`wb.open`; `wb.open` opens a new tab;
`wb.info` internal). Every mutating agent verb lands as **one IDE undo step**
driving the engine's own undo stack — the same mechanism the grid UI uses,
detected generically via the engine's `edits` counter. Divergence from
VS Code tabs: an agent `sheet.remove` is not restorable from the IDE's undo
(no stash wiring yet); `sheet.restore-removed` still works over
the wire.

## The other editors

**xlsxy** (spreadsheet; A1-style refs/ranges, `sheet` selects by index or
name and defaults to the active sheet):

**Protected View (terminal xlsxy, #894).** A workbook read from a file Windows
marked as downloaded (`Zone.Identifier` ZoneId 3 or 4; never off Windows, and
never a file in the XLSTART folder) opens in Protected View, as in Excel and the
suite: `wb.path` reports `protected: true`, and only the verbs that read
(`wb.path`, `sheet.list`, `sheet.read`, `cell.get`, `find`, `comment.list`,
`wb.export-csv`, `sheet.pivot`, `formula.eval`, `sheet.stats`, `chart.list`,
`pivot.list`, `table.list`, `print.pages`, `filter.menu`, `sheet.rows`,
`wb.properties`, `app-info`, `field-read`), open or reload (`wb.open`,
`wb.reload`), recalculate (`wb.recalc`, pivots keep their cached values) or set
the clock or the app's options (`wb.clock`, `app.options`, `app.autocorrect`)
run. Every other verb answers `ok:false` with `Protected View — select Enable
Editing to edit` and changes nothing; nothing is written, Save As included.
`wb.enable-editing` leaves it, as the bar's **Enable Editing** does: it lifts a
gate the person is meant to decide, so no MCP tool forwards it. Enable Editing
trusts the file for the session: reopening it unchanged opens it editable.

Where a row below says a protected sheet is refused (`<verb>: the sheet is protected`), that is terminal xlsxy only; a VS Code or JetBrains tab does not check protection yet.

| Verb | Args | Result |
|---|---|---|
| `app-info` | — | the build: `{version, commit, short_commit, branch, commit_date, dirty, last_pr, issue, ahead, built_at, profile, target, host, kind, manual, summary, …}`: `kind` is `release`, `ci` or `local`; `manual` is `kind == local \|\| dirty` (#1023) |
| `wb.path` | — | `{path, modified, read_only, protected, format, compat, sheets, active, active_name, circular}` — `read_only` is true while the workbook is bound to the file `xlsxy --read-only` opened (terminal xlsxy; see `wb.save`); `protected` is true in Protected View (terminal xlsxy, #894; see above); `format` is the Save As type a save writes (`Excel Workbook`, `Excel 97-2003 Workbook`, `CSV UTF-8 (Comma delimited)`, …), and `compat` is true in Excel's Compatibility Mode (an Excel 97-2003 `.xls`, #874; see `wb.save`, `wb.convert`);  `circular` lists the cells on circular references (active sheet first, bare `E1`; other sheets as `Sheet2!A1`), empty when there are none. It lists them whether or not the workbook enables iterative calculation (the TUI's warning and footer note appear only when it does not, as in Excel). Without iterative calculation those cells are 0, as in Excel |
| `sheet.list` | — | `{active, sheets:[{index, name, rows, cols}]}` |
| `sheet.read` | `{sheet?, range?}` | `{sheet, name, rows, cols, cells:[…], truncated}` |
| `cell.get` | `{ref, sheet?}` | `{ref, row, col, value, formula?, text, format?}` — `format` is present only if the cell has non-default styling (see below) |
| `cell.set` | `{ref, text, sheet?}` | `{ref, value, text, …}` — typed the way the grid types it: leading `=` is a formula, validated + recalculated; numbers, currency, percents, fractions, dates and times are recognised (a General cell takes the matching number format); a Text-formatted cell keeps the text as typed; a leading `'` stores the rest as text with `quotePrefix`; more than 32,767 characters is refused and the cell is left as it was; an edit that would change part of a legacy CSE array (not its anchor) is refused with `cell.set: You can't change part of an array.` and nothing changes; a protected sheet is refused |
| `range.clear` | `{range, sheet?}` | `{cleared}`; a clear that would change part of a legacy CSE array (not its anchor) is refused with `range.clear: You can't change part of an array.` and nothing changes; a protected sheet is refused |
| `cell.format` | `{range, patch, sheet?}` | `{formatted}` — cell count; ONE undo group over every cell in `range`; a protected sheet is refused |
| `col.width` | `{col, width, sheet?}` | `{col, width}` — `col` accepts a letter or a 0-based index; the reply always echoes the **numeric** index; a protected sheet is refused (`col.width: the sheet is protected`) — terminal xlsxy only; a VS Code or JetBrains tab does not check protection yet |
| `find` | `{query, sheet?}` | `{query, count, matches:[…]}` |
| `wb.recalc` | `{sheet?}` | `{recalculated:true}` — Calculate Now (every sheet, pivots refreshed). With a `sheet` (index or name): Calculate Sheet (Shift+F9) — that sheet's stale and volatile formulas with their dependents there, no pivot refresh; other sheets' stale formulas stay stale. Reply adds `{sheet, stale}`; an unknown sheet is an error |
| `wb.calc` | — | `{mode:"auto"\|"autoNoTable"\|"manual", precisionAsDisplayed, iterate:{enabled,maxIterations,maxChange}, threads (null = all processors), concurrent, transitionEvaluation, stale}` — Formulas › Calculation Options and File › Options › Formulas; `stale` counts formulas out of date in manual mode (the status bar's `Calculate`). MCP: `xlsxy_calc` |
| `wb.calc.set` | `{mode?, precisionAsDisplayed?, acceptLoss?, iterate?:{enabled?,maxIterations?,maxChange?}, threads?, concurrent?, transitionEvaluation?}` | The new `wb.calc` reply. Everything given is checked before any is set (unknown keys; iterations 1–32767, change ≥ 0, threads 1–1024 or `null`). In `manual` an edit evaluates only the formulas typed (an edited formula evaluates on entry); their dependents, the volatile formulas and any spill's readers stay stale until `wb.recalc`; with iteration on, each Calculate runs one pass. `autoNoTable` behaves as `auto` (the engine has no data tables). `precisionAsDisplayed:true` replaces every constant by its displayed value (General, dates and text untouched; formula results round as they evaluate) as one undo step, and is refused without `acceptLoss:true` ("Data will permanently lose accuracy."). Switching it on is its own undo step: send it with only `acceptLoss` (any other key in the same call is refused). The other settings are not undoable (as in Excel). A file's `fullPrecision="0"` is kept on save, never applied. Refused in Protected View. MCP: `xlsxy_calc_set` |
| `wb.properties` | — | **Terminal xlsxy only for now** (a VS Code or JetBrains tab answers `unknown verb`). `{title, tags, categories, subject, comments, company, manager, hyperlinkBase, author, lastModifiedBy, created, modified, custom:[{name, type, value}]}` — the document properties File › Info shows; an absent one is `null`; a custom `type` is `text`/`number`/`bool`/`date`/`other` (a variant type xlsxy does not model, its raw XML as `value`) |
| `wb.set-properties` | `{title?, tags?, categories?, subject?, comments?, company?, manager?, hyperlinkBase?, custom?: {name: value\|null}}` | Terminal xlsxy only for now. `wb.properties` + `{changed}`. Only the given keys change; `null` or `""` removes one. A custom value is a string (text), a number, a bool (yes/no) or `{"date":"YYYY-MM-DD[THH:MM:SSZ]"}`; a name that exists (in any case) changes in place, keeping its position. An unknown key is an error and nothing changes, as is a change that would go into a `docProps/core.xml` or `app.xml` xlsxy can't read (e.g. UTF-16): `document properties can't be edited: <part> is unreadable`. Marks the workbook modified when something changed; not on the undo stack (Excel's Info edits aren't either). Author, Last Modified By, Created and Modified are read-only: every `wb.save` stamps Modified (UTC) and Last Modified By (the OS user name, as for comments), and Author and Created are set on a save only when the file has none (its first save, typically) |
| `wb.save` | — | `{path, …}`; a failed write answers `ok:false` with `save failed: …` (the status-bar text) and the workbook stays modified. When the workbook has Excel's *Always create backup* (`<workbookPr backupFile="1">`), the file being replaced is first kept as `Backup of <stem>.xlk` in the same folder (replacing an older backup); a backup that cannot be written fails the save with `save failed: …` naming the backup, and the workbook file untouched. Under `xlsxy --read-only` (`-r`), a save while bound to that file answers `ok:false` with `"<name>" is read-only. Save a copy under a new name.` and writes nothing; nothing else xlsxy writes (a Save As, a text type's supporting files, a backup, File › Export) may land on that file either. In Compatibility Mode (`compat`, #874) it writes the `.xls` back as Excel 97-2003 (BIFF8) **without** the TUI's compatibility prompt, and the reply's `lost` lists what that file can't hold (what the open already left out, such as charts or document properties, then what the writer can't write, such as tables or conditional formatting); `lost` is `[]` otherwise. A new workbook that has never been saved (terminal xlsxy: a bare launch, File › New / Ctrl+N, one from XLSTART's `book.xltx`, #907) is written to its bound `untitled.xlsx` without the TUI's Save As, or to the next free `untitled1.xlsx`, `untitled2.xlsx`, … when a file has that name, which is never replaced; the reply's `path` is the file written |
| `wb.convert` | `{overwrite?}` | Terminal xlsxy only. File › Info › Convert without its prompt (#874): a workbook in Compatibility Mode is written to `<name>.xlsx`, and once that is written `<name>.xls` is deleted and the workbook is bound to the `.xlsx`, out of Compatibility Mode and saved. `{path, compat, removed, overwrote, lost}`: `removed` false when the `.xls` couldn't be deleted (the `.xlsx` is kept), `lost` what the `.xls` had that the open left out. An existing `<name>.xlsx` is replaced only with `overwrite: true` (else an error, nothing written); refused out of Compatibility Mode and for a file opened `--read-only`; a failed write deletes nothing |
| `wb.reload` | — | `{path, …}` (re-reads the file, dropping unsaved edits; a file opened with `--read-only` stays refused). A workbook last saved as CSV UTF-8, CSV (Comma delimited), Text (Tab delimited), Unicode Text or a Macintosh or MS-DOS text type, or an opened `.csv`/`.txt`, is re-imported from that file (no dialog) and stays bound to it and its type: read as it was written, or, before a save, as its open read it (its delimiter, `sep=` line, encoding and wizard options). One last saved as Formatted Text (`.prn`) or Web Page is refused ("… cannot be read back; reload is not available for this file") and nothing changes. A workbook started from a template or a new one (#907) that this session has not written yet is refused ("nothing to revert: not saved yet"): a file of its bound name is someone else's |
| `wb.enable-editing` | — | Terminal xlsxy only (#894). `{path, …, protected:false}`: leaves Protected View, as the bar's Enable Editing does, and trusts the file, unchanged, for the session; `ok:false` when the workbook is not in Protected View. No MCP tool forwards it |
| `wb.open` | `{path}` | `{path, …}`; a `.csv`/`.tsv` opens as Excel opens it, and a `.txt`/`.prn` is imported with the Text Import Wizard's defaults (tab-delimited, General columns) without showing the wizard — use `sheet.import-text` for other options. Under `xlsxy --read-only`, opening that file again (or any other) keeps it refused to `wb.save`. An opened `.csv` or `.txt` stays **bound to itself**, as Excel keeps it: `wb.save` writes the active sheet back as text, in a type that keeps what the open read (CSV (Comma delimited) or Text (Tab delimited) for ASCII or Windows-1252, CSV UTF-8 or Unicode Text for other UTF-8, UTF-16 or code pages, the MS-DOS or Macintosh type for 437 or 10000; a `;` CSV is written back comma-delimited, without its `sep=` line), with Excel's possible-data-loss note, and never writes a `.xlsx` beside it. An opened `.tsv`/`.prn` is **rebound to `<name>.xlsx`**, or to `<name>1.xlsx`, `<name>2.xlsx`, … when that exists: `wb.save` writes that workbook, never the text file, and never replaces an existing workbook (the first save moves on to the next free name if the bound one has appeared since the open). A load that fails is the verb's error |
| `comment.list` | — | `{comments:[{sheet,ref,author,text}]}` (threads flattened in reply order) |
| `wb.export-csv` | `{sheet?}` | `{sheet, csv}` — display-formatted, Excel's CSV text (CR LF records, LF inside a quoted field; a file adds the UTF-8 BOM), the **live buffer** |
| `sheet.pivot` | `{range,rows:[col],cols?:[col],values:[{col,agg}],sheet?}` | `{table:[[string]]}` — **ad-hoc and read-only**, no workbook mutation |
| `pivot.create` | `{range,rows:[col],cols?:[col],values:[{col,agg}],name?,sheet?}` | `{sheet,name}` — builds a REAL, persistent workbook pivot on a NEW sheet |
| `formula.eval` | `{formula,ref?,sheet?}` | `{value,text}` — side-effect-free preview, writes nowhere |
| `sheet.stats` | `{range,sheet?}` | `{sum,count,countNums,average,min,max}` |
| `chart.list` | — | `{charts:[{kind,title?,categories,series:[{name?,values}]}]}` |
| `pivot.list` | — | `{pivots:[{sheet,rows,cols,values}]}` (persistent pivots, summarized) |
| `comment.add` | `{ref,text,author?,sheet?}` | `{sheet,ref}`; a protected sheet is refused |
| `comment.remove` | `{ref,sheet?}` | `{removed:bool}`; a protected sheet is refused |
| `range.set` | `{start,rows:[[string]],sheet?}` | `{set:N}` — each string typed like `cell.set`; **atomic**: every formula and length validated first, any invalid (a bad formula, or an entry over 32,767 characters) → an error naming the cell and nothing applied; a group that would change part of a legacy CSE array (not its anchor) is refused with `range.set: You can't change part of an array.` and nothing applied; one undo group; a protected sheet is refused |
| `sheet.import-csv` | `{text,name?}` | `{sheet,name,rows,cols}` — always a **new** sheet, never overwrites, its `name` taken as `sheet.add` takes one (`"sheet.import-csv: <reason>"` for a name Excel refuses); fields convert as opening a `.csv` does (a `sep=` first line, typed-entry dates/percentages/formulas, 15 digits, File › Options › Data) |
| `sheet.import-text` | `{text\|path,options?,name?}` | `{sheet,name,rows,cols}` — the Text Import Wizard without the dialog, into a **new** sheet, its `name` taken as `sheet.add` takes one (`"sheet.import-text: <reason>"` for a name Excel refuses). `options`: `kind` (`delimited`/`fixed`), `delimiters` (`tab`, `semicolon`, `comma`, `space` or a character), `consecutive`, `qualifier` (`"`, `'`, `none`), `breaks`, `start_row`, `origin` (`auto`, `utf-8`, `utf-16le`, `utf-16be`, `windows-1252`, or a code page by number or name: `437`/`cp437`, `850`, `852`, `866`, `874`, `1250`, `1251`, `1253`–`1258` (`windows-1251`, …), `10000`/`macintosh`, `28591`/`iso-8859-1`, `28605`/`iso-8859-15`), `columns` (`general`, `text`, `date:dmy`…, `skip`), `decimal`, `thousands`, `trailing_minus` |
| `app.options` | `{convert_leading_zeros?,convert_long_numbers?,convert_e_notation?,convert_dates?,edit_fixed_decimal?,edit_fixed_decimal_places?,edit_move_after_enter?,edit_move_direction?,edit_in_cell?,edit_autocomplete?,edit_formula_autocomplete?}` | every option — File › Options › Data › Automatic Data Conversion (four booleans, followed by the next `.csv`/text open and `sheet.import-csv`/`sheet.import-text`) and Advanced › Editing (booleans, places a whole number -300..=300, direction `down`/`right`/`up`/`left`); every given key is checked before any is set; saved with the app's preferences on exit. The fixed decimal point shifts only numbers typed into the grid, never `cell.set`/`range.set` |
| `range.text-to-columns` | `{range,options?,dest?,replace?,sheet?}` | `{rows}` — Data › Text to Columns on **one** column with the same `options`; refuses with "Do you want to replace the contents of the destination cells?" unless `replace:true`; one undo step |
| `range.flash-fill` | `{ref,sheet?}` | `{changed:[ref], blank:[ref]}` — Data › Flash Fill (Ctrl+E) on the column of `ref`: the examples typed at the top of the data (or below a header row: the column's top cell empty, or the examples showing no pattern with it), the non-empty columns next to it as sources, down to their last row; cells holding values are kept; results are typed like entries: text when every example is text that would not stay text typed bare (`'007`), and never with an apostrophe in a Text-formatted cell; one undo step. No pattern errors with "Flash Fill didn't see a pattern…"; a protected sheet is refused |
| `app.autocorrect` | `{options?:{ac_*:bool}, add?:{replace,with,overwrite?}, delete?, exception?:{kind:first_letter\|initial_caps, add?\|delete?}}` | `{options, entries:[{replace,with}], exceptions:{first_letter, initial_caps}}` — File › Options › Proofing › AutoCorrect: switches, the replace list (re-adding a word with another With needs `overwrite:true`, as the dialog asks) and the exceptions; everything given is checked before anything is set; saved with the app's preferences on exit |
| `wb.consolidate` | `{refs,dest?,fn?,top?,left?,links?}` | Terminal xlsxy only for now. `{sheet,range}` — Data › Consolidate (a protected destination sheet is refused): `refs` are source references such as `East!A1:C4` or `'My sheet'!$A$1:$D$9` (a bare range is on the destination's sheet), or a defined name whose definition is one area on a sheet (local to the destination sheet first, then global); other workbooks are not supported; `dest` is the output's top-left cell, `Sheet!B2` or `B2`, or a range `Sheet!B2:D9` whose size, where it is more than one cell tall or wide, limits the categories written that way (default: the cursor on the active sheet); `fn` is a dialog name or file token, case-insensitive (`Sum` by default, `Count`, `Average`, `Max`, `Min`, `Product`, `Count Numbers`/`countNums`, `StdDev`, `StdDevp`, `Var`, `Varp`); `top`/`left` match rows and columns by the labels in each source's top row / left column (case-insensitive, whole label, any order); `links` writes `=Sheet!$B$2` detail formulas in hidden outline rows under a summary formula, and is refused for a source on the destination sheet. A refusal (no or bad references, a source overlapping the output) changes nothing. The settings are kept on the destination sheet (`<dataConsolidate>`), and its local `_xlnm.Consolidate_Area` name is set to the output. MCP: `xlsxy_consolidate`. One undo step |
| `wb.replace-all` | `{query,text}` | `{replaced}` — spans **all sheets**, one undo group; the match runs on each cell's own input text (never on the `'` a quote prefix adds, which is kept on the result), and the replaced text is re-read with the entry rules of `cell.set`, except that a percent cell's number constant is not divided again; a result over the cell limit leaves that cell as it was; refused, changing nothing, when any sheet is protected |
| `sheet.add` | `{name?}` | `{sheet,name}` — a taken name (in any case) is deduplicated as `Name 2`, `Name 3`, … cut to fit 31 characters, never an error; a name Excel refuses (empty, over 31 characters, any of `[ ] : * ? / \`, a control character (tab and line breaks too), an apostrophe first or last) errors `"sheet.add: <reason>"` and adds nothing |
| `sheet.remove` | `{sheet}` | `{removed:true}` (errors on the last sheet; `sheet` is required, no active-sheet default). The cell formulas that name the sheet read `#REF!` (a 3-D span whose end sheet went shrinks) and the cells that read those recalculate, as in Delete Sheet, in terminal xlsxy and in the VS Code tab, whose undo gives them back on each sheet not edited since (else its `sheet.restore-removed` reply's `cellsKept` names the sheet); its Excel tables come back with it (`tablesKept` names one that could not) |
| `sheet.rename` | `{sheet,name}` | `{name}` — rewrites formula/defined-name references; a name Excel refuses, or one another sheet has in any case, errors with the reason (`"Sheet name already taken"`) and changes nothing |
| `table.list` | — | Terminal xlsxy only for now. `{tables:[{name,sheet,sheet_name,ref,columns,header_rows,totals_rows}]}` |
| `table.rename` | `{name,new}` | Terminal xlsxy only for now. The renamed table, as `table.list` shows it. Excel's name rules (letter, `_` or `\` first; letters, digits, `_`, `.`; not a cell reference; unique among tables and defined names). Every formula naming it, defined names, rules, PivotTable sources and the data model follow. One undo step; refused when the table's sheet is protected |
| `table.resize` | `{name,ref}` | Terminal xlsxy only for now. The table. The header row stays, the new range overlaps the old one, keeps a data row ("A table needs at least one data row") and covers no other table, PivotTable or array formula; a table with a Total Row keeps its bottom row ("Turn off the Total Row first"). A new column is named from its header cell (or `ColumnN`), made unique ignoring case (`Qty` beside `Qty` becomes `Qty2`), and that name is written into the header cell. One undo step; refused when the table's sheet is protected |
| `table.convert` | `{name}` | Terminal xlsxy only for now. `{converted}` — Convert to Range: structured references become cell references (`$B$2:$B$9`, `$B5` for `[@Col]`), the table part leaves the file at the next save. Refused while a PivotTable, a SUMX-style formula or the data model uses the table. One undo step; refused when the table's sheet is protected |
| `row.insert` / `row.delete` | `{at,count?,sheet?}` | `{inserted\|deleted:N}`; a protected sheet is refused, and so is an insert that would push data off the sheet (`"row.insert: To prevent possible loss of data, …"`); nothing changes |
| `col.insert` / `col.delete` | `{at,count?,sheet?}` | `{inserted\|deleted:N}`; a protected sheet is refused, and so is an insert that would push data off the sheet (`"col.insert: To prevent possible loss of data, …"`); nothing changes |
| `page.setup` | `{sheet?\|sheets?, …fields}` | Terminal xlsxy only for now. The sheet's page layout. Settable fields: `margins:{left,right,top,bottom,header,footer}` (inches), `paperSize` (1 Letter, 9 A4, …), `orientation` (`portrait`/`landscape`/`default`), `scale`, `fitToPage`, `fitToWidth`, `fitToHeight` (0 = Automatic; absent in the file means 1), `firstPageNumber` (`null` = Auto), `pageOrder`, `blackAndWhite`, `draft`, `cellComments`, `errors`, `gridLines`, `headings`, `horizontalCentered`, `verticalCentered`, `differentOddEven`, `differentFirst`, `scaleWithDoc`, `alignWithMargins`. Reply-only (set them with their own verbs): `headers:{oddHeader…firstFooter}` (stored codes; `page.header`), `printArea` (`print-area.*`), `printTitles:{rows,cols}` (`print-titles.set`), `rowBreaks`, `colBreaks` (`page-break.*`). Any settable field given sets it and the reply adds `changed`; a reply-only key is an unknown field; the save rewrites only the attributes that changed. A fit count turns `fitToPage` on and `scale` turns it off, unless `fitToPage` is given. Scale outside 10–400, a fit count over 32767, a negative margin or an unknown field is an error and nothing changes. With `sheets`, the fields go to the first sheet and its page setup is then copied to the others, as Page Setup on grouped sheets does: print areas and titles stay each sheet's own, header pictures (`&G`) are not copied. One undo step |
| `page.header` | `{sheet?, kind?:odd\|even\|first, part?:header\|footer, left?, center?, right?}` | Terminal xlsxy only for now. `{stored, left, center, right, changed}`. The three sections in the header editor's form: `&[Page]`, `&[Pages]`, `&[Date]`, `&[Time]`, `&[Path]`, `&[File]`, `&[Tab]` are stored as Excel's `&P`, `&N`, `&D`, `&T`, `&Z`, `&F`, `&A`; `&&` stays a literal ampersand; formatting codes (`&"Arial,Bold"`, `&12`) pass through. With none of `left`/`center`/`right` it only reads; when setting, an absent section is empty and all three empty removes the header. A section over 255 characters is refused, and so is `&L`, `&C` or `&R` inside a section (it would start another; type a literal ampersand as `&&`). `&[Picture]` is accepted only where the section already shows a picture (header pictures can't be inserted yet). One undo step |
| `print-area.set` / `print-area.add` | `{range, sheet?}` | Terminal xlsxy only for now. `{printArea, changed}` — `range` is `A1:C10`, several ranges `A1:C10,E1:F5`, whole columns `A:C` or rows `1:5`; written as `Sheet1!$A$1:$C$10,…`. `add` appends to the print area (or sets one). One undo step |
| `print-area.clear` | `{sheet?}` | Terminal xlsxy only for now. `{printArea:null, changed}`; the save removes the `_xlnm.Print_Area` name. One undo step when there was one |
| `print-titles.set` | `{rows?, cols?, sheet?}` | Terminal xlsxy only for now. `{printTitles:{rows,cols}, changed}` — rows to repeat at top (`"1:2"`) and columns at left (`"A:A"`), written columns first; an absent key keeps that part, `null` or `""` clears it. They repeat on every page that doesn't already show them, except that titles that would fill a page by themselves, at the print scale, don't repeat (our rule; the spec is silent). One undo step |
| `page-break.insert` / `page-break.remove` | `{cell, sheet?}` | Terminal xlsxy only for now. `{rowBreaks, colBreaks, changed}` — the manual breaks' ids (a row break with id 13 starts its page at row 14). Insert at a cell adds a break above it (unless it is in row 1) and left of it (unless it is in column A); remove takes the manual breaks bordering it. One undo step when something changed |
| `page-break.reset` | `{sheet?}` | Terminal xlsxy only for now. `{rowBreaks, colBreaks, changed}` — Reset All Page Breaks: every manual break goes, automatic ones stay |
| `print.pages` | `{what?, sheet?\|sheets?, range?, ignorePrintAreas?, from?, to?}` | Terminal xlsxy only for now. `{total, pages:[{sheet, name, range, number, titleRows, titleCols, scale}]}` — the pages printing lays out. `what`: `active` (default; `sheets`, `sheet` or the active sheet, each starting new pages), `workbook` (every visible sheet) or `selection` (`range` of `sheet`, comma-separated ranges each on pages of their own). A print area's ranges each start new pages; hidden rows and columns don't print, nor do hidden sheets with `workbook` (a hidden sheet named by `sheet`/`sheets`, or active, prints); title rows/columns repeat on pages that don't show them, except that titles that would fill a page by themselves, at the print scale, don't repeat; numbering continues across sheets and honours a first page number; `from`/`to` pick pages by position (1-based), `total` counts them all. A selected range prints only as far as its printed cells, and one with none prints nothing. A job over 100,000 pages is an error, `This would print more than 100000 pages; set a print area or select less.`, as for `wb.export-pdf` |
| `wb.export-pdf` | `{path, …print.pages args}` | Terminal xlsxy only for now. `{path, pages}` — the job as PDF (the active sheet by default), the **live buffer**; `&D`/`&T` are the local date and time. Refuses to overwrite (`already exists: …`). Nothing to print errors with `We didn't find anything to print.` and writes no file, and so does a job over 100,000 pages (`print.pages`' error). Text outside Windows-1252 prints as `?` (standard PDF fonts). Doesn't mark the workbook modified |
| `filter.set` | `{range?, col, criteria, sheet?}` | Terminal xlsxy only for now. `{shown, total, status, changed, range}` — AutoFilter: turns the filter on over `range` when the sheet has none (a `range` with the filter's header row and columns is that filter: a shorter one names it after it grew over rows typed below, a longer one extends it, its criteria kept; any other `range` replaces it and its criteria; `range` in the reply is the filter's), then sets column `col` (a header's text or a column letter) and applies the whole filter (columns combine with AND; values match the **displayed** text). `criteria`: `{values:[…], blanks?, dates?:[{year,month?,day?}]}`, `{custom:{and?, conds:[[op,val],…]}}` (one or two; `equal notEqual greaterThan greaterThanOrEqual lessThan lessThanOrEqual beginsWith endsWith contains notContains`, `*` `?` `~` wildcards), `{top:{n, percent?, bottom?}}`, `{dynamic:"aboveAverage"\|"thisWeek"\|"yearToDate"\|"M3"\|"Q1"\|…}`, `{cellColor:"FF00B050"\|null}`, `{fontColor:…}` (both read conditional formatting too; `null` is No Fill / automatic), `{icon:{set,id}}`, `{search:"7*1", add?}` (Select All Search Results: every item `filter.menu` lists for that search — a date by its year, month name or day; `add` joins the current checklist), or `null` (clear the column). `status` is `<n> of <m> records found`. Filters are not live: an edit changes nothing until `filter.reapply`. One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `filter.reapply` | `{sheet?}` | Terminal xlsxy only for now. `{shown, total, status, changed}` — works Top 10, the averages and the date periods out again from the current data and today, then applies the filter. One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `filter.clear` | `{col?, sheet?}` | Terminal xlsxy only for now. `{shown, total, status, changed}` — clears one column's criteria (the rest apply again), or all of them: every row of the list shows and the filter buttons stay. With no AutoFilter it shows the rows an in-place Advanced Filter hid. One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `filter.off` | `{sheet?}` | Terminal xlsxy only for now. `{off, range, changed}` — turns AutoFilter off: every row of its range shows (hand-hidden ones too, as in Excel) and its `_xlnm._FilterDatabase` goes. One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `filter.menu` | `{col, search?, sheet?}` | Terminal xlsxy only for now. `{col, header, submenu, items:[{label, depth, checked}], truncated, total, filtered, colors}` — a column's drop-down: `submenu` is `Text Filters`, `Number Filters` or `Date Filters` by the column's dominant type; `items` are the distinct values of the records the other columns keep (dates as a year › month › day tree, `depth` 0–2; `(Blanks)` last), at most 10,000 (`truncated` says so); `search` narrows them; `colors` lists Filter by Color's choices (`Cell Color 00B050`, `Cell Color No Fill`, `Font Color Automatic`, `Icon 3Arrows/2`; empty when no record shows a colour or an icon). Read only |
| `filter.by-cell` | `{ref, by?:value\|cellColor\|fontColor\|icon, sheet?}` | Terminal xlsxy only for now. `{shown, total, status, changed}` — Filter by Selected Cell's Value / Color / Font Color / Icon (turns the filter on over the cell's list first). One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `filter.advanced` | `{list, criteria?, copyTo?, unique?, sheet?}` | Terminal xlsxy only for now. `{shown, total, status, changed}` — Advanced Filter: `criteria` a range (`E1:E2`, `Sheet2!A1:B3`) read with the D-functions' rules (AND across a row, OR down rows); in place it hides the other records (an AutoFilter goes first), with `copyTo` it writes the records there instead — one cell gets every column, a header row only those columns in that order; `unique` drops repeated records. With `copyTo`, a protected sheet is refused (`filter.advanced: the sheet is protected`); in place stays allowed. Copying to another sheet is refused: "You can only copy filtered data to the active sheet." Defines `_xlnm._FilterDatabase`, `_xlnm.Criteria` (when `criteria` is given; otherwise the last one's stays) and, copying, `_xlnm.Extract`. One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `sheet.rows` | `{range, sheet?}` | Terminal xlsxy only for now. `{rows:[{row, hidden, hiddenBy}]}` — `row` is 1-based; `hiddenBy` is `filter`, `hand`, or `null` for a visible row. Read only |
| `range.sort` | `{range, keys:[…], header?, caseSensitive?, orientation?:rows\|columns, expand?, sheet?}` | Terminal xlsxy only for now. `{sorted, range, count, changed}` — sorts the cells of `range` only (hidden rows stay put). A key is `{col, order?:asc\|desc\|"list:Jan,Feb,…"\|"list:months", direction?, on?:value\|cell-color\|font-color\|icon, color?, icon?:{set,id}, position?:top\|bottom}` (`row` instead of `col` with `orientation:"columns"`, which sorts left to right); keys may repeat a column. A selection inside a wider list answers `{sorted:false, warning, expanded}` and moves nothing until `expand` answers it (`true`: the whole list, its header guessed; `false`: the selection alone). Merged cells of different sizes are refused with "To do this, all the merged cells need to be the same size." One undo step when it changes something (a no-op pushes none; `changed` says which) |
| `wb.clock` | `{date}` | Terminal xlsxy only for now. `{date}` — fixes today at `YYYY-MM-DD[THH:MM[:SS]]` for `TODAY`/`NOW`, the date filters and a typed `3/4`'s year; `null` returns to the local clock. Not an edit (no undo step) |

Notes:

- **`wb.export-csv` reads the live buffer** — same live-buffer guarantee as
  `doc.export` above: it reflects unsaved edits, not the saved file.
- **`sheet.pivot` is read-only and ad-hoc.** It computes a grid straight from
  a snapshot of `range` and never writes a persistent pivot table into the
  workbook — `pivot.list` (also read-only) lists *existing* persistent
  pivots, a separate thing. `pivot.create` (below) is the mutating
  counterpart that actually creates one.
- **`wb.recalc` also refreshes every persistent pivot table**, not just
  formulas — a source-cell edit followed by `wb.recalc` recomputes any
  pivot's output sheet along with the rest of the recalc. Cost scales with
  the number of pivots in the workbook, not just the number of dirty cells.
- **`wb.replace-all` spans every sheet** in the workbook, unlike a find/replace
  scoped to one sheet — the whole multi-sheet edit lands as a single undo
  group.
- `sheet.remove`/`sheet.rename` require `sheet` explicitly (not defaulted to
  the active sheet) — a destructive or renaming op shouldn't silently land on
  "whichever sheet happens to be showing".

### Cell formatting

`cell.format`'s `patch` is an object with at least one of these six optional
keys — an empty or all-unknown-key patch is an error (below), and setting a
key applies it to every cell in `range`; keys left out of the patch leave
that aspect of each cell's existing style untouched:

| Key | Type | Notes |
|---|---|---|
| `numFmt` | string | a number-format code, as `numfmt::parse_format` accepts |
| `bold` | boolean | |
| `italic` | boolean | |
| `fontColor` | string | `"#RRGGBB"` |
| `fillColor` | string | `"#RRGGBB"` |
| `align` | string | `"left"` \| `"center"` \| `"right"` |

Errors: an empty patch → `"patch needs at least one key"`; an unknown key →
`"unknown patch key '<key>'"` naming the offending key; a malformed value for
a known key → a key-specific message (e.g. `"bad numFmt code '<code>'"`,
`"bad color '<value>' (want \"#RRGGBB\")"`). A rejected patch applies
nothing. `col.width`'s `width` is a fractional **number** (Excel
column-width units, e.g. `20.5`), not an integer; a negative or non-finite width
errors `"col.width: 'width' must not be negative"`. In terminal xlsxy, a
protected target sheet errors `"col.width: the sheet is protected"`.

`col.width`'s undo behavior differs from `cell.format`'s: `cell.format` lands
on the same true undo-stack group `range.set` uses (one undo step, all
formatted cells restored together). `col.width` is **not** on the undo
stack at all (matching the TUI's own `F7`/`F8` width keys) — the wasm/tab
surfaces instead carry the prior width as a self-describing inverse (see
"VS Code tabs" below), the same pattern Wave-1 used for `comment.add`/
`comment.remove`.

### Format read-back (`cell.get` only)

`cell.get`'s reply gains an additive, present-if-set `format` object echoing
whichever of the six `patch` keys above differ from the cell's style
defaults — an unstyled cell (or one explicitly reset back to the default for
every key it touched) has **no** `format` key at all, not an empty object.
This read-back is deliberately scoped to `cell.get` **only**: `sheet.read`,
`find`, and `cell.set`'s own reply never carry a `format` key, even for a
heavily styled cell, to keep bulk reads and the busiest mutating verb lean.

The "differs from default" rule has one subtlety: `numFmt` compares by
**classification**, not by raw stored code string, specifically so a real
loaded `.xlsx`'s implicit `numFmtId="0"` ("General") — present on every
unstyled cell in any file Excel actually wrote — never echoes as
`numFmt:"General"`. The other five fields have no equivalent implicit
default-but-present value, so they compare directly against the workbook's
default style. One consequence: explicitly patching `numFmt:"General"` as a
deliberate reset also echoes nothing afterward, matching how the other five
fields already behave when reset to their default.

### Persistent pivots

`pivot.create` takes the same arg shape as `sheet.pivot` above (first row of
`range` is the header, `rows`/`cols` name grouping columns, `values` is
`[{col,agg}]` using the same 11 aggregation strings and the same
unknown-header error family — `"pivot.create: unknown column '<col>'"`),
plus an optional `name`: the **destination sheet's** name (default: a
generated `PivotN`, unique among existing sheet names; an explicit name that
collides with any existing sheet, in any case, errors `"pivot.create: sheet
name '<name>' is already taken"`, and one Excel refuses errors
`"pivot.create: <reason>"`, as `sheet.add` words it). No value fields at all errors `"pivot.create needs at
least one value field"`.

Unlike `sheet.pivot`, this builds a REAL, persistent workbook pivot table
via the TUI's own pivot-creation machinery — not an ad-hoc computed grid —
and lands its output on a **new** sheet, exactly mirroring where the TUI
would place it. Reply: `{sheet, name}` — `sheet` is the new destination
sheet's index, `name` is its name. The created pivot immediately shows up in
`pivot.list`, its output is refreshed by `wb.recalc` like any other pivot,
and — the one engine question this feature was probed against before
shipping — **it survives `wb.save` → reload**: a saved and reopened
workbook's pivot definition and refresh both keep working (proven by a
create → save → reload → refresh round-trip test before the verb shipped;
had the write path proved incomplete, `pivot.create` would have shipped as
an honest error instead of a silently session-only pivot).

Undo is a **history-clear + host-orchestrated inverse** — the same bucket
`sheet.import-csv`/`sheet.remove` use — not a true undo-stack entry. The
inverse is `sheet.remove` on the newly created destination sheet, which
removes the pivot registration along with the sheet: `sheet.remove`'s own
cascade drops a pivot's parts/registration whenever its destination sheet is
removed, so no separate `pivot.remove` verb exists or is needed — removing
the pivot's sheet is both-or-neither by construction. See "VS Code tabs"
below for how this plays out through the tab's inverse-based undo.

MCP: `claude mcp add xlsxy -- xlsxy --mcp` → `xlsxy_list`, `xlsxy_new`,
`xlsxy_status`, `xlsxy_sheets`, `xlsxy_read`, `xlsxy_get`, `xlsxy_set`,
`xlsxy_clear`, `xlsxy_find`, `xlsxy_recalc`, `xlsxy_save`, `xlsxy_comments`,
`xlsxy_comment_add`, `xlsxy_comment_remove`, `xlsxy_range_set`,
`xlsxy_export_csv`, `xlsxy_import_csv`, `xlsxy_pivot`, `xlsxy_replace_all`,
`xlsxy_sheet_add`, `xlsxy_sheet_remove`, `xlsxy_sheet_rename`,
`xlsxy_row_insert`, `xlsxy_row_delete`, `xlsxy_col_insert`,
`xlsxy_col_delete`, `xlsxy_eval`, `xlsxy_stats`, `xlsxy_charts`,
`xlsxy_pivots`, `xlsxy_format`, `xlsxy_col_width`, `xlsxy_pivot_create`,
`xlsxy_properties`, `xlsxy_set_properties`, `xlsxy_page_setup`,
`xlsxy_page_header`, `xlsxy_print_area_set`, `xlsxy_print_area_add`,
`xlsxy_print_area_clear`, `xlsxy_print_titles`, `xlsxy_page_break_insert`,
`xlsxy_page_break_remove`, `xlsxy_page_break_reset`, `xlsxy_print_pages`,
`xlsxy_export_pdf`, `xlsxy_flash_fill`, `xlsxy_autocorrect`,
`xlsxy_import_text`, `xlsxy_text_to_columns`, `xlsxy_options`,
`xlsxy_convert`, `xlsxy_consolidate`, `xlsxy_calc`, `xlsxy_calc_set` (55 total;
docxy's 40 + xlsxy's 55 = **95 tools** total across both apps).
Skill: `xlsxy install skill`.

**yppxy** (project schedule; tasks addressed by UID, durations like `3d`/`4h`):
`proj.path`, `task.list` (scheduled dates, critical path, slack, links),
`task.get/set/add/del`, `task.fields` (`task.list`/`task.get`/`find` take
`fields: [...]` to read any listed field by Project's name), `link.add {uid, pred, type?, lag?}` / `link.del`,
`find {query}`, `assign.list/get/add/set/del` and `assign.fields` (a task's
resource assignments, by assignment UID), `proj.save {path?}`, `proj.reload`,
`proj.open {path}`, `proj.view` / `proj.sort {column?, descending?}` /
`proj.filter {column, values? | clear}` (the grid's sort and AutoFilter, view
state: `values` are cell texts, `(Blanks)` for an empty cell, or on a date
column `YYYY`, `YYYY-MM`, `YYYY-MM-DD`; #1533), `proj.highlight
{field, values}` (`values: null` or `{clear: true}` clears; #1667, view state;
yppxy draws no text styles), `app-info` (the build; #1023). Edits
reschedule the plan (CPM) live. MCP: `claude mcp add yppxy -- yppxy --mcp` →
`yppxy_list`, `yppxy_status`, `yppxy_tasks`, `yppxy_get`, `yppxy_set`,
`yppxy_fields`, `yppxy_add`, `yppxy_del`, `yppxy_link`, `yppxy_unlink`,
`yppxy_find`, `yppxy_save`, `yppxy_assign_list`, `yppxy_assign_get`,
`yppxy_assign_fields`, `yppxy_assign_add`, `yppxy_assign_set`,
`yppxy_assign_del` (the task and assign tools take `fields`). Skill: `yppxy install skill`.

Everything else — discovery, the wire protocol, tokens, `target`
disambiguation, the status-dot flash on agent edits — works identically across
the three.

## Format plugins (yppxy and the desktop suite)

`yppxy` can open and save more project file types through **format plugins**:
shared libraries named `yppx_*.dll` / `yppx_*.so` / `yppx_*.dylib`, loaded once
at start from `<config>/yppxy/plugins` (`%APPDATA%\yppxy\plugins` on Windows,
else `$XDG_CONFIG_HOME/yppxy/plugins` or `~/.config/yppxy/plugins`: the
directory beside `ctl/`) and then from `$YPPX_PLUGIN_DIR` when set. The
desktop suite loads them for its Project tabs from `<config>/docxy/plugins`
(beside its `session.json`, under `DOCXY_CONFIG_DIR` when that is set) and
then `$YPPX_PLUGIN_DIR`. Of two libraries with the same file name (in any
case), only the later directory's loads, or the earlier one when the later
does not load. No plugin ships with docxy, and with none every verb behaves
as described above.

- `proj.save {"path"}` (and `yppxy_save`) accepts any extension a loaded
  plugin writes, besides `.yppx`/`.xml`; an unwritable extension is refused
  with a message that lists the writable ones. Headless,
  `yppxy plan.xml --save out.<ext>` does the same.
- `proj.open` / `proj.reload` read a plugin's types through the plugin. A file
  of a type a plugin also writes is not an import: its status line is
  `Opened <path> — N tasks` (no "imported"), and `proj.save` without a path
  writes it back in place, handing the plugin the bytes of the file the plan
  was opened from so it can keep what yppxy does not model.
- A plugin that does not load is skipped: headless runs print
  `yppxy: plugin not loaded: <file>: <why>` on stderr, the editor shows the
  first such message on its status line.
- In the suite, `proj.save {"path"}` likewise takes any extension a plugin
  writes, and `proj.save` without a path on a plan that needs Save As says
  which it takes (`pass "path" to save this project (.yppx or .xml)` with
  none). `proj.path` reports `imported: true` only for a type nothing
  writes, so a `.mpp` is an import unless a plugin writes `.mpp`; then
  `proj.save` writes it in place with the opened file as the plugin's source.
  `proj.open` and `proj.reload` read a plugin's types through it. A plugin
  that does not load is reported on stderr, in `<config>/docxy/crash.log`
  and on the first window's status line.
- A format plugin may be the default save type (`"default": true` in its
  formats JSON): Save As then proposes its type for a new plan and for an
  import nothing writes, while a plan opened from a writable type keeps
  proposing its own; `proj.path`'s `default_save_ext` is that type (`yppx`
  without such a plugin).

The ABI (C, MSPDI XML text across the boundary) is `projcore::plugin_abi`;
the loader is `projcore::formats::plugin` (cargo feature `plugins`). See
[PROJECT.md](../PROJECT.md#format-plugins) for the registry and the test
fixture plugin.

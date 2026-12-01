//! Project's [MCP](https://modelcontextprotocol.io) tool table, shared by
//! yppxy's `--mcp` server and the desktop suite's (#2327): the tool
//! definitions and the control verb each one forwards to. The table is
//! written with yppxy's names (`yppxy_tasks`); [`tool_defs_for`] and
//! [`tool_verb_for`] give it under another prefix (the suite's `project`).

use ctlcore::json::Json;
use ctlcore::mcp::{item_ty, prop, prop_array, tool};

/// The prefix the table is written with.
const OWN_PREFIX: &str = "yppxy";

/// The tool that lists running instances: the app's own business, so
/// another app's table leaves it out ([`tool_defs_for`]).
const LIST_TOOL: &str = "yppxy_list";

/// [`tool_defs`] under `prefix`: every tool name and every mention of one
/// in a description says `<prefix>_…`, the instance argument names only
/// the suite, and the instance list (`yppxy_list`) is left out: the app
/// that serves the table lists its own. `"yppxy"` gives [`tool_defs`]
/// unchanged.
pub fn tool_defs_for(prefix: &str) -> Json {
    if prefix == OWN_PREFIX {
        return tool_defs();
    }
    let Json::Arr(tools) = tool_defs() else {
        unreachable!("tool_defs is an array")
    };
    Json::Arr(
        tools
            .into_iter()
            .filter(|t| t.get_str("name") != Some(LIST_TOOL))
            .map(|t| renamed(t, prefix))
            .collect(),
    )
}

/// The control verb `name` forwards to, `name` under `prefix` (see
/// [`tool_defs_for`]).
pub fn tool_verb_for(prefix: &str, name: &str) -> Option<&'static str> {
    let rest = name.strip_prefix(prefix)?.strip_prefix('_')?;
    let own = format!("{OWN_PREFIX}_{rest}");
    if prefix != OWN_PREFIX && own == LIST_TOOL {
        return None;
    }
    tool_verb(&own)
}

/// Every string in `json` with yppxy's tool names under `prefix`, and the
/// instance argument's "yppxy or suite instance" as the suite's alone.
fn renamed(json: Json, prefix: &str) -> Json {
    match json {
        Json::Str(s) => Json::Str(
            s.replace(TARGET_DESC, SUITE_TARGET_DESC)
                .replace(&format!("{OWN_PREFIX}_"), &format!("{prefix}_"))
                .replace("loaded by that yppxy", "loaded by that suite"),
        ),
        Json::Arr(items) => Json::Arr(items.into_iter().map(|j| renamed(j, prefix)).collect()),
        Json::Obj(pairs) => Json::Obj(
            pairs
                .into_iter()
                .map(|(k, v)| (k, renamed(v, prefix)))
                .collect(),
        ),
        other => other,
    }
}

const SUITE_TARGET_DESC: &str = "Optional: which suite instance to act on (a substring of its instance/pane id) when several are open.";

/// The control verb a tool forwards to.
pub fn tool_verb(name: &str) -> Option<&'static str> {
    Some(match name {
        "yppxy_status" => "proj.path",
        "yppxy_tasks" => "task.list",
        "yppxy_get" => "task.get",
        "yppxy_fields" => "task.fields",
        "yppxy_set" => "task.set",
        "yppxy_add" => "task.add",
        "yppxy_del" => "task.del",
        "yppxy_link" => "link.add",
        "yppxy_unlink" => "link.del",
        "yppxy_find" => "find",
        "yppxy_save" => "proj.save",
        "yppxy_assign_list" => "assign.list",
        "yppxy_assign_get" => "assign.get",
        "yppxy_assign_fields" => "assign.fields",
        "yppxy_assign_add" => "assign.add",
        "yppxy_assign_set" => "assign.set",
        "yppxy_assign_del" => "assign.del",
        "yppxy_resource_list" => "resource.list",
        "yppxy_resource_get" => "resource.get",
        "yppxy_resource_add" => "resource.add",
        "yppxy_resource_set" => "resource.set",
        "yppxy_resource_del" => "resource.del",
        "yppxy_level_all" => "level.all",
        "yppxy_level_clear" => "level.clear",
        "yppxy_level_overallocations" => "level.overallocations",
        "yppxy_cal_list" => "cal.list",
        "yppxy_cal_get" => "cal.get",
        "yppxy_cal_day" => "cal.day",
        "yppxy_cal_add" => "cal.add",
        "yppxy_cal_set" => "cal.set",
        "yppxy_cal_exception_set" => "cal.exception.set",
        "yppxy_cal_exception_del" => "cal.exception.del",
        "yppxy_cal_workweek_set" => "cal.workweek.set",
        "yppxy_cal_workweek_del" => "cal.workweek.del",
        "yppxy_cal_del" => "cal.del",
        _ => return None,
    })
}

const FIELDS_DESC: &str = "Optional: Project field names to read for each task returned, e.g. [\"% Complete\", \"Actual Start\", \"Baseline Finish\", \"Total Slack\"] (yppxy_fields lists them). Each comes back under `fields` as {text: as the sheet shows it, value: dates \"YYYY-MM-DD HH:MM\", durations, work and slack in minutes, money a number, null when unset}. An unknown name fails the call before any edit.";

const ASSIGN_FIELDS_DESC: &str = "Optional: Project assignment field names to read for each assignment returned, e.g. [\"Work\", \"Actual Work\", \"Baseline Cost\", \"Units\"] (yppxy_assign_fields lists them). Each comes back under `fields` as {text: as the sheet shows it, value: dates \"YYYY-MM-DD HH:MM\", work and delay in minutes (unlike work_hours/delay_hours and the work/delay arguments, which are hours), money a number, units a number, null when unset}. Custom fields (Text1, Number1, Cost1, Flag1, Date1, Duration1, ...) read the same way: Text a string, Number and Cost a number, Flag a bool, dates as above, Duration in minutes. An unknown name fails the call before any edit.";

const UNITS_DESC: &str = "Assignment units: a fraction (0.5) or a percent string (\"50%\"); for a material resource, its quantity.";

const TARGET_DESC: &str = "Optional: which yppxy or suite instance to act on (a substring of its instance/pane id) when several are open.";

pub fn tool_defs() -> Json {
    let target = || ("target", prop("string", TARGET_DESC));
    let tab = || {
        (
            "tab",
            prop_types(
                &["integer", "string"],
                "Suite only: absolute zero-based tab index or case-insensitive Project title/path substring. Omit for the active tab.",
            ),
        )
    };
    let uid = || ("uid", prop("integer", "The task's UID (from yppxy_tasks)."));
    let fields = || ("fields", prop_array(item_ty("string"), FIELDS_DESC));
    let assign_uid = || {
        (
            "uid",
            prop(
                "integer",
                "The assignment's own UID (from yppxy_assign_list).",
            ),
        )
    };
    let assign_fields = || ("fields", prop_array(item_ty("string"), ASSIGN_FIELDS_DESC));
    let units = || ("units", prop_types(&["number", "string"], UNITS_DESC));
    let work = || {
        (
            "work",
            prop_types(
                &["number", "string"],
                "Assignment work: a number of hours (a bare number is hours, even as a string such as \"8\"), or a duration such as \"40h\" or \"5d\".",
            ),
        )
    };
    Json::Arr(vec![
        tool(
            "yppxy_list",
            "List running yppxy and suite editors (instance/pane id, app, port, pid).",
            vec![],
            &[],
        ),
        tool(
            "yppxy_status",
            "Report the open project's path, modified flag, task count, and scheduled start/finish.",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_tasks",
            "List every task of the live schedule (including unsaved edits): uid, name, outline \
             level, manual (true = Manually Scheduled), duration, scheduled start/finish, critical \
             flag, slack, and predecessors. Summaries add rollup_start/rollup_finish, the span of \
             their subtasks; a manually scheduled summary keeps its own start/finish and adds \
             warning (true when its subtasks finish after it, or it finishes after its parent \
             manual summary). Each task also has its row id and outline_number; pass `fields` \
             to read more.",
            vec![fields(), target(), tab()],
            &[],
        ),
        tool(
            "yppxy_get",
            "Read one task by UID; pass `fields` to read any Project field (progress, actuals, \
             work, cost, baselines, variances, slack, constraints, ...) as shown and as a value.",
            vec![uid(), fields(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_fields",
            "List the Project field names `fields` can read, so a missing one is known to be \
             unsupported rather than empty.",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_set",
            "Edit a task: rename, change duration (\"3d\", \"4h\", \"2w\"; \"0d\" = milestone), \
             change outline level (1..20), or switch between Manually and Auto Scheduled \
             (\"manual\": true pins the task at its current dates; false lets the scheduler \
             place it). One undo step; the plan reschedules.",
            vec![
                uid(),
                ("name", prop("string", "New task name.")),
                ("duration", prop("string", "New duration, e.g. \"3d\".")),
                ("level", prop("integer", "New outline level (1..20).")),
                (
                    "manual",
                    prop(
                        "boolean",
                        "true = Manually Scheduled (pinned at its current dates), false = Auto Scheduled.",
                    ),
                ),
                fields(),
                target(),
                tab(),
            ],
            &["uid"],
        ),
        tool(
            "yppxy_add",
            "Insert a new task after the task with uid `after` (or append at the end). When a \
             finish-to-start link joins `after` to the next task, the new task is linked into \
             that chain (A->B becomes A->N->B) while the plan's Autolink is on (the default). \
             Returns the new task with its uid. Undoable.",
            vec![
                (
                    "after",
                    prop(
                        "integer",
                        "UID of the task to insert after (default: append).",
                    ),
                ),
                ("name", prop("string", "Task name (default \"New task\").")),
                (
                    "duration",
                    prop(
                        "string",
                        "Duration, e.g. \"3d\" (default 1 day, estimated unless the plan's \
                         NewTasksEstimated is off).",
                    ),
                ),
                fields(),
                target(),
                tab(),
            ],
            &[],
        ),
        tool(
            "yppxy_del",
            "Delete a task by UID; a summary takes its subtasks with it (reply `removed` lists \
             every UID). Links pointing at removed tasks are dropped. One undo step.",
            vec![uid(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_link",
            "Make task `uid` depend on task `pred` (type FS/SS/FF/SF, default FS; optional lag \
             like \"1d\"). Undoable; the plan reschedules.",
            vec![
                uid(),
                ("pred", prop("integer", "UID of the predecessor task.")),
                (
                    "type",
                    prop("string", "Link type: FS, SS, FF, or SF (default FS)."),
                ),
                (
                    "lag",
                    prop("string", "Lag duration, e.g. \"1d\" (default none)."),
                ),
                fields(),
                target(),
                tab(),
            ],
            &["uid", "pred"],
        ),
        tool(
            "yppxy_unlink",
            "Remove the dependency of task `uid` on task `pred`. Undoable.",
            vec![
                uid(),
                ("pred", prop("integer", "UID of the predecessor to unlink.")),
                fields(),
                target(),
                tab(),
            ],
            &["uid", "pred"],
        ),
        tool(
            "yppxy_find",
            "Find tasks whose name contains the query (case-insensitive).",
            vec![
                ("query", prop("string", "Text to search for.")),
                fields(),
                target(),
                tab(),
            ],
            &["query"],
        ),
        tool(
            "yppxy_save",
            "Save the open project to its file (or to `path` for save-as). Only .yppx/.xml are writable, plus any type a format plugin loaded by that yppxy writes; extensionless paths gain .yppx. As in Project, a successful save clears undo and redo, so edits made before it can no longer be undone.",
            vec![
                ("path", prop("string", "Optional new file path (save-as).")),
                target(),
                tab(),
            ],
            &[],
        ),
        tool(
            "yppxy_assign_list",
            "List resource assignments of the live schedule: every one, or those of task `uid` \
             and/or of `resource` (a resource uid, or a name matched ignoring ASCII case). Each \
             assignment has its own uid (which the other yppxy_assign_* tools take), task, \
             resource, resource_name, units (a fraction, 1.0 = 100%; a material's quantity), \
             work_hours, regular/overtime work, cost, rate_table (a letter, A when unset), \
             baseline, actual and remaining work and cost, percent_work_complete, its own \
             start/finish, delay_hours and contour; pass `fields` to read more.",
            vec![
                (
                    "uid",
                    prop(
                        "integer",
                        "Optional: only this task's assignments (the task's UID, from yppxy_tasks).",
                    ),
                ),
                (
                    "resource",
                    prop_types(
                        &["integer", "string"],
                        "Optional: only this resource's assignments (a resource uid, or a name matched ignoring ASCII case).",
                    ),
                ),
                assign_fields(),
                target(),
                tab(),
            ],
            &[],
        ),
        tool(
            "yppxy_assign_get",
            "Read one assignment by its own UID; pass `fields` to read any Project assignment \
             field as shown and as a value.",
            vec![assign_uid(), assign_fields(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_assign_fields",
            "List the Project assignment field names `fields` can read on the yppxy_assign_* \
             tools, so a missing one is known to be unsupported rather than empty.",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_assign_add",
            "Assign a resource to task `task`. `resource` is a resource uid, or a name: a new \
             name is created as a work resource, but a new name that is a number or contains a \
             comma is refused (pass a uid as a number). Returns the new assignment with its \
             uid. One undo step; the task reschedules.",
            vec![
                (
                    "task",
                    prop("integer", "The task's UID (from yppxy_tasks)."),
                ),
                (
                    "resource",
                    prop_types(
                        &["integer", "string"],
                        "The resource: its uid, or its name (a new name creates a work resource).",
                    ),
                ),
                units(),
                work(),
                assign_fields(),
                target(),
                tab(),
            ],
            &["task", "resource"],
        ),
        tool(
            "yppxy_assign_set",
            "Edit an assignment: units, work, overtime work, work contour, cost rate table, \
             delay, or actuals (actual work, or percent work complete). The task is rescheduled \
             by its type, as in Project: a units edit on a Fixed Units task keeps the work and \
             moves the duration; on Fixed Duration the work follows the units, and units given \
             together with work are recomputed from the work. Overtime (a work resource's, at \
             most the work; a work edit clears it, so given together it applies after the work) \
             is priced at the overtime rate but does not shorten the task. A contour keeps the \
             work, units and duration, and the assignment spans its task. Actual work (at most \
             the work) sets the actual start, at the whole work the actual finish, prices the \
             actual cost by the resource's accrual and derives remaining work, remaining cost \
             and percent work complete; it does not update the task's own progress. A contour \
             or an actual start ends a delayed assignment's extension of its task. Every \
             argument is checked before the edit, so a rejected call changes nothing. Returns \
             the updated assignment. One undo step.",
            vec![
                assign_uid(),
                units(),
                work(),
                (
                    "rate_table",
                    prop("string", "Cost rate table: a letter \"A\" to \"E\"."),
                ),
                (
                    "delay",
                    prop_types(
                        &["number", "string"],
                        "Assignment delay: a number of hours (a bare number is hours, even as a string), or a duration such as \"5d\".",
                    ),
                ),
                (
                    "overtime_work",
                    prop_types(
                        &["number", "string"],
                        "Overtime work, part of the work: a number of hours, or a duration such as \"1d\". A work resource's only.",
                    ),
                ),
                (
                    "contour",
                    prop_types(
                        &["string", "integer"],
                        "Work contour: Flat, Back Loaded, Front Loaded, Double Peak, Early Peak, Late Peak, Bell or Turtle (ASCII case ignored), or its code 0 to 7. Contoured is refused.",
                    ),
                ),
                (
                    "actual_work",
                    prop_types(
                        &["number", "string"],
                        "Actual work, at most the work: a number of hours, or a duration such as \"2d\". 0 clears the actual dates.",
                    ),
                ),
                (
                    "percent_work_complete",
                    prop_types(
                        &["integer", "string"],
                        "Instead of actual_work: the actual work as a whole percent of the work, 0 to 100, or \"50%\".",
                    ),
                ),
                assign_fields(),
                target(),
                tab(),
            ],
            &["uid"],
        ),
        tool(
            "yppxy_assign_del",
            "Remove an assignment by its own UID; the reply is {deleted, task}. One undo step; \
             the task reschedules.",
            vec![assign_uid(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_resource_list",
            "List the plan's resources: uid, id, name, type (work, material or cost), initials, \
             group, code, email, material_label, max_units (a fraction; null for a material or \
             cost resource), standard_rate and overtime_rate (currency per hour, per unit for a \
             material), cost_per_use (currency units), accrue_at (Start, End or Prorated), \
             base_calendar {uid, name}, notes, and assignments (how many it has).",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_resource_get",
            "Read one resource by its UID (from yppxy_resource_list), with the fields \
             yppxy_resource_list reports.",
            vec![resource_uid(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_resource_add",
            "Add a resource: a work resource at 100%, costs prorated, unless the fields say \
             otherwise. The name is unique (ASCII case ignored), not a number and holds no \
             comma. Returns the new resource with its uid. One undo step.",
            [
                vec![(
                    "name",
                    prop(
                        "string",
                        "The resource's name, as the Resource Names cell spells it.",
                    ),
                )],
                resource_fields(),
                vec![target(), tab()],
            ]
            .concat(),
            &["name"],
        ),
        tool(
            "yppxy_resource_set",
            "Edit a resource's fields by its UID. null clears a text or a rate; type changes \
             only while the resource has no assignments (they are priced and scheduled by it); \
             a rate edit keeps cost rate table A's current row in step, and a max_units edit \
             the availability period in effect. Every argument is checked before the edit, so \
             a rejected call changes nothing. Returns the updated resource. One undo step; the \
             assignments' costs follow.",
            [
                vec![resource_uid()],
                vec![(
                    "name",
                    prop(
                        "string",
                        "A new name: unique (ASCII case ignored), not a number, no comma.",
                    ),
                )],
                resource_fields(),
                vec![target(), tab()],
            ]
            .concat(),
            &["uid"],
        ),
        tool(
            "yppxy_resource_del",
            "Delete a resource by its UID with its assignments (each removed as the Resource \
             Names cell removes a name, so its task follows its type); the reply is {deleted, \
             assignments: [uid…]}. One undo step.",
            vec![resource_uid(), target(), tab()],
            &["uid"],
        ),
        tool(
            "yppxy_level_all",
            "Show the plan resource-leveled, as Resource > Level > Level All: tasks are delayed \
             so no work resource is booked past its capacity. A display overlay, not an undo \
             step; the reply is {leveled: true, overallocated} (resources still over capacity).",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_level_clear",
            "Show the plan as scheduled again, as Clear Leveling; the reply is {leveled: false, \
             overallocated}.",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_level_overallocations",
            "List the work resources booked past their capacity on the plan as shown: uid, \
             name, max_units, peak_units (1.0 = 100%) and first (the first overallocated \
             instant), earliest first.",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_cal_list",
            "List the plan's calendars, base calendars first: uid, name, base {uid, name} or \
             null, default (the project calendar), resources and tasks (the uids using it).",
            vec![target(), tab()],
            &[],
        ),
        tool(
            "yppxy_cal_get",
            "Read one calendar: its resolved week (seven days: day, working, times as \
             [\"HH:MM\",\"HH:MM\"] pairs, stated), exceptions (index, name, from, to, working, \
             times, recurring) and work weeks (index, name, from, to, week).",
            vec![calendar(), target(), tab()],
            &["calendar"],
        ),
        tool(
            "yppxy_cal_day",
            "What a calendar works on a date and where that comes from: {date, working, times, \
             based_on: {kind: exception | work_week | default, calendar, name}}, as Change \
             Working Time's 'Working times for' and 'Based on' show it.",
            vec![
                calendar(),
                ("date", prop("string", "The date, YYYY-MM-DD.")),
                target(),
                tab(),
            ],
            &["calendar", "date"],
        ),
        tool(
            "yppxy_cal_add",
            "Add a calendar: derived from `base`, else a base calendar with Project's standard \
             week (Monday to Friday, 08:00-12:00 and 13:00-17:00), or a copy of the base \
             calendar `copy` (its week, exceptions and work weeks; a derived calendar is \
             refused). Names are unique (ASCII case ignored). Returns the calendar. One undo \
             step.",
            vec![
                ("name", prop("string", "The new calendar's name.")),
                (
                    "base",
                    prop_types(
                        &["integer", "string"],
                        "A calendar to derive from, by uid or name.",
                    ),
                ),
                (
                    "copy",
                    prop_types(
                        &["integer", "string"],
                        "A calendar to copy, by uid or name.",
                    ),
                ),
                target(),
                tab(),
            ],
            &["name"],
        ),
        tool(
            "yppxy_cal_set",
            "Rename a calendar, rebase a derived one, or set days of its default week: `week` \
             is an object of weekdays (Mon..Sun) to {working?, times?: [[\"08:00\",\"12:00\"], \
             ...]}; working false is a non-working day; null for a derived calendar's day \
             inherits the base again. A calendar a task schedules on cannot lose all its \
             working time. Returns the calendar. One undo step.",
            vec![
                calendar(),
                ("name", prop("string", "A new name.")),
                (
                    "base",
                    prop_types(
                        &["integer", "string"],
                        "A derived calendar's new base, by uid or name.",
                    ),
                ),
                (
                    "week",
                    prop(
                        "object",
                        "Weekdays to set: {\"Mon\": {\"working\": true, \"times\": [[\"08:00\",\"12:00\"]]}, \"Sat\": {\"working\": false}}.",
                    ),
                ),
                target(),
                tab(),
            ],
            &["calendar"],
        ),
        tool(
            "yppxy_cal_exception_set",
            "Add (no index) or replace (index) a date-range exception of a calendar: from and \
             to dates, non-working unless `times` (or working true, the standard day) are given; \
             a replace keeps the name unless given. A repeating exception (recurring in \
             yppxy_cal_get) is read only. Returns the calendar. One undo step.",
            vec![
                calendar(),
                (
                    "index",
                    prop(
                        "integer",
                        "The exception to replace (from yppxy_cal_get); absent adds one.",
                    ),
                ),
                ("name", prop("string", "The exception's name.")),
                ("from", prop("string", "First day, YYYY-MM-DD.")),
                ("to", prop("string", "Last day, YYYY-MM-DD.")),
                ("working", prop("boolean", "Whether the days work.")),
                (
                    "times",
                    prop_array(
                        item_ty("array"),
                        "Working times as [\"HH:MM\",\"HH:MM\"] pairs.",
                    ),
                ),
                target(),
                tab(),
            ],
            &["calendar", "from", "to"],
        ),
        tool(
            "yppxy_cal_exception_del",
            "Remove exception `index` of a calendar (a repeating exception is read only). \
             Returns the calendar. One undo step.",
            vec![
                calendar(),
                (
                    "index",
                    prop("integer", "The exception's index (from yppxy_cal_get)."),
                ),
                target(),
                tab(),
            ],
            &["calendar", "index"],
        ),
        tool(
            "yppxy_cal_workweek_set",
            "Add (no index) or replace (index) a work week of a calendar: from and to dates and \
             the days it states, as yppxy_cal_set's `week` ({} states none; a replace keeps the \
             name unless given). Returns the calendar. One undo step.",
            vec![
                calendar(),
                (
                    "index",
                    prop(
                        "integer",
                        "The work week to replace (from yppxy_cal_get); absent adds one.",
                    ),
                ),
                ("name", prop("string", "The work week's name.")),
                ("from", prop("string", "First day, YYYY-MM-DD.")),
                ("to", prop("string", "Last day, YYYY-MM-DD.")),
                (
                    "week",
                    prop(
                        "object",
                        "The days the work week states, as yppxy_cal_set's week.",
                    ),
                ),
                target(),
                tab(),
            ],
            &["calendar", "from", "to", "week"],
        ),
        tool(
            "yppxy_cal_workweek_del",
            "Remove work week `index` of a calendar. Returns the calendar. One undo step.",
            vec![
                calendar(),
                (
                    "index",
                    prop("integer", "The work week's index (from yppxy_cal_get)."),
                ),
                target(),
                tab(),
            ],
            &["calendar", "index"],
        ),
        tool(
            "yppxy_cal_del",
            "Delete a calendar nothing uses (not the project calendar, no task's or resource's, \
             no other calendar's base); the reply is {deleted}. One undo step.",
            vec![calendar(), target(), tab()],
            &["calendar"],
        ),
    ])
}

/// The calendar argument of the cal.* tools.
fn calendar() -> (&'static str, Json) {
    (
        "calendar",
        prop_types(
            &["integer", "string"],
            "The calendar, by uid or name (from yppxy_cal_list).",
        ),
    )
}

/// The resource's own UID argument.
fn resource_uid() -> (&'static str, Json) {
    (
        "uid",
        prop(
            "integer",
            "The resource's own UID (from yppxy_resource_list).",
        ),
    )
}

/// The fields yppxy_resource_add and yppxy_resource_set share.
fn resource_fields() -> Vec<(&'static str, Json)> {
    let text = |desc: &str| prop_types(&["string", "null"], desc);
    let rate = |desc: &str| prop_types(&["number", "string", "null"], desc);
    vec![
        (
            "type",
            prop(
                "string",
                "\"work\", \"material\" or \"cost\" (ASCII case ignored).",
            ),
        ),
        ("initials", text("Initials; null clears.")),
        ("group", text("Group; null clears.")),
        ("code", text("Code; null clears.")),
        ("email", text("Email address; null clears.")),
        (
            "material_label",
            text("A material's unit label (such as \"t\" or \"m³\"); null clears."),
        ),
        (
            "max_units",
            prop_types(
                &["number", "string"],
                "A work resource's Max. Units: a fraction (0.5) or a percent string (\"50%\").",
            ),
        ),
        (
            "standard_rate",
            rate(
                "Currency per hour (per unit for a material), a number or numeric string; null clears.",
            ),
        ),
        (
            "overtime_rate",
            rate("Currency per hour, a number or numeric string; null clears."),
        ),
        (
            "cost_per_use",
            rate("Currency units charged per use, a number or numeric string; null clears."),
        ),
        (
            "accrue_at",
            prop(
                "string",
                "When costs accrue: \"Start\", \"End\" or \"Prorated\".",
            ),
        ),
        (
            "base_calendar",
            prop_types(
                &["integer", "string"],
                "A base calendar of the plan, by name or uid; the resource's own calendar derives from it.",
            ),
        ),
        ("notes", text("Notes; null clears.")),
    ]
}

/// A JSON-schema property that accepts any of `types`.
fn prop_types(types: &[&str], desc: &str) -> Json {
    Json::obj(vec![
        (
            "type",
            Json::Arr(types.iter().map(|t| Json::Str((*t).into())).collect()),
        ),
        ("description", Json::Str(desc.into())),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(defs: &Json) -> Vec<String> {
        defs.as_array()
            .unwrap()
            .iter()
            .map(|t| t.get_str("name").unwrap().to_string())
            .collect()
    }

    /// The suite's table is yppxy's under its prefix, less the instance
    /// list, and every one of its tools forwards to yppxy's verb.
    #[test]
    fn a_prefix_renames_every_tool_and_mention() {
        let own = tool_defs();
        let suite = tool_defs_for("project");
        let own_names = names(&own);
        let suite_names = names(&suite);
        assert_eq!(suite_names.len() + 1, own_names.len());
        for name in &own_names {
            if name == LIST_TOOL {
                assert!(tool_verb_for("project", "project_list").is_none());
                continue;
            }
            let other = name.replacen("yppxy_", "project_", 1);
            assert!(suite_names.contains(&other), "{other}");
            assert_eq!(tool_verb_for("project", &other), tool_verb(name), "{name}");
        }
        let text = suite.to_string();
        assert!(!text.contains("yppxy"), "a yppxy mention is left: {text}");
        assert_eq!(tool_defs_for("yppxy").to_string(), own.to_string());
        assert_eq!(tool_verb_for("yppxy", "yppxy_tasks"), Some("task.list"));
        assert_eq!(tool_verb_for("project", "yppxy_tasks"), None);
    }
}

# Driving the desktop suite from an agent (MCP and control verbs)

The desktop suite (the `suite` binary) can be driven from outside by an agent
(#2327): the running app serves every open tab — Word documents, workbooks,
Projects, and the tabs an extension adds — on one loopback control server,
and `suite --mcp` is a thin MCP stdio client of it. A tool acts on the live
app through the same code paths as the ribbon and the keys: an edit shows in
the window at once and is one step on that tab's undo stack, so the person
undoes it as they would a keypress.

## Adding it to Claude Code

```
claude mcp add suite -- <path>/suite --mcp
```

`<path>` is where the suite is installed (`suite.exe` on Windows). The suite
must be running: `--mcp` does not start it (the suite has no hidden or tray
mode to start in), and a call with no suite running answers an error result,
`the suite is not running: start it, then try again`. `tools/list` needs no
running suite.

`suite install skill` writes a skill that teaches an agent the rules below to
`~/.claude/skills/suite/SKILL.md` (and `~/.codex/skills/suite/SKILL.md` when
`~/.codex` exists), and prints where; it opens no window.

## The setting

File › Options › General › **Allow control by agents (MCP)**, on by default,
saved in `session.json` (`agent_control`). Off, the control server does not
run and its discovery file is not there; turning it off stops the server and
removes the file at once (a request in flight then gets no answer), and
turning it on starts it again. A `--harness` instance's own server ignores
the setting.

## Transport

`ctlcore`, as [agent-control.md](agent-control.md) describes: loopback TCP
with a token, and a discovery file `<config root>/suite/ctl/suite-<id>.json`
readable only by the user (Unix: the file `0600` in a `0700` directory, as for
every ctlcore app; Windows: the per-user config directory). The config root
is `DOCXY_CONFIG_DIR` when set, else the OS config directory; `--mcp` looks
there too. Requests are served one at a time on the app's thread.

## Tools and verbs

A tool is `<namespace>_<verb>` with `.` and `-` as `_`, and forwards to the
wire verb `<verb>` (a mounted namespace's to `<namespace>.<verb>`). Project's
tools keep yppxy's names under `project_` (`project_tasks` is `task.list`),
the one exception: both serve the same table (`projctl::mcp`). Every tool
carries MCP's `annotations`: `readOnlyHint` on reads, `destructiveHint` on
what deletes, discards or can replace a file (`suite_save_as`,
`word_doc_save`, `sheet_wb_save` with `replace`, `project_save` with a
`path`) or a workbook's macros (`suite_save` and the others with
`drop_macros`), so a client asks before it runs one.

Every tool takes an optional `target`: a part of a running suite's instance id
(`suite_list`) when several run. The Word, Sheet, Project and mounted tools
take an optional `tab`: a zero-based index among all the window's tabs, or a
case-insensitive part of a tab's title or path, of that tool's kind. Without
it the active tab answers, and it must be of that kind: a Word verb on a
workbook says `the active tab is not a Word document`. Bare `find` is
Project's alone, as it was before (yppxy's bridge and `project_find` ask a
Project and never get cells back); xlsxy's `find` is served as `sheet.find`.

The verbs act on the selected window (the one `window-select` or the last
focus chose).

### `suite`

| Tool | Verb | Hints | What it does |
|---|---|---|---|
| `suite_list` | — | read-only | List the running suites (instance id, port, pid): pass one's id as target when several run. |
| `suite_tabs_list` | `tabs.list` | read-only | List the open tabs of the suite's selected window: index, kind (word, sheet, project, mail, help, pdf or an extension's kind), title, path, dirty, … |
| `suite_tab_activate` | `tab.activate` | — | Bring a tab to the front, as a click on it does. |
| `suite_open` | `open` | — | Open a file as File > Open does (any type the suite opens: Word, workbook, Project, PDF, ...), and bring its tab to the front; a file already open … |
| `suite_new` | `new` | — | Make a new tab, as File > New does. |
| `suite_save` | `save` | destructive | Save a tab to its own file, as Save does. |
| `suite_save_as` | `save-as` | destructive | Save a tab under a new name, as Save As does; the type follows the extension. |
| `suite_close` | `close` | destructive | Close a tab. |
| `suite_window_activate` | `window.activate` | — | Bring the suite's selected window to the front of the desktop. |
| `suite_app_info` | `app-info` | read-only | The suite's build: version, commit, last merged PR, build kind, loaded plugins and manuals. |

### `word`

| Tool | Verb | Hints | What it does |
|---|---|---|---|
| `word_doc_path` | `doc.path` | read-only | The document's path, format, modified flag and block count, with its tab index and title, and whether it is final, in Protected View or read-only. |
| `word_doc_outline` | `doc.outline` | read-only | The document's headings: block index, level and text. |
| `word_doc_read` | `doc.read` | read-only | Read blocks (paragraphs and tables) with their index, kind and text; the whole document by default. |
| `word_doc_find` | `doc.find` | read-only | Find text: each match's block path, offsets, and for a top-level paragraph its block index and text. |
| `word_doc_export` | `doc.export` | read-only | The live document as Markdown or plain text (nothing is written). |
| `word_doc_stats` | `doc.stats` | read-only | Word, character, paragraph and block counts. |
| `word_doc_metadata` | `doc.metadata` | read-only | The document's properties (title, author, subject, keywords, comments, dates) that are set. |
| `word_doc_comments` | `doc.comments` | read-only | The review comments: id, author, initials, date, text, the text they anchor and whether resolved. |
| `word_doc_notes` | `doc.notes` | read-only | Footnotes then endnotes: id, kind and text. |
| `word_doc_header` | `doc.header` | read-only | The last section's default header: its blocks' index, kind and text. |
| `word_doc_footer` | `doc.footer` | read-only | The last section's default footer: its blocks' index, kind and text. |
| `word_doc_replace_range` | `doc.replace-range` | — | Replace blocks start..end with text (one paragraph per line, or Markdown). |
| `word_doc_insert` | `doc.insert` | — | Insert text as new paragraphs before block at (the block count appends). |
| `word_doc_append` | `doc.append` | — | Append text as new paragraphs at the end. |
| `word_doc_replace_all` | `doc.replace-all` | — | Replace every match of query with text, as Replace All does (read-only text is skipped and counted). |
| `word_doc_format` | `doc.format` | — | Set character formatting over blocks start..end: patch keys bold, italic, underline, strike, font, size, color (#RRGGBB), highlight. |
| `word_doc_set_style` | `doc.set-style` | — | Set the paragraph style (Heading1-Heading6, Quote, SourceCode, Normal) and/or alignment (left, center, right, justify) of blocks start..end. |
| `word_doc_undo` | `doc.undo` | — | Undo the document's last edit, as Undo does; done is false when there is nothing to undo. |
| `word_doc_redo` | `doc.redo` | — | Redo the last undone edit; done is false when there is nothing to redo. |
| `word_doc_save` | `doc.save` | destructive | Save the document to its file, or with path under a new name (save-as's rules: an existing file is refused unless replace is true). |

### `sheet`

| Tool | Verb | Hints | What it does |
|---|---|---|---|
| `sheet_wb_path` | `wb.path` | read-only | The workbook's path, modified, read-only and Protected View flags, its sheet count and the sheet in view, with its tab index and title. |
| `sheet_sheet_list` | `sheet.list` | read-only | The sheets: index, name and used size. |
| `sheet_sheet_read` | `sheet.read` | read-only | Read a sheet's non-empty cells (ref, value, text, formula); the used range by default, at most 5000 cells. |
| `sheet_cell_get` | `cell.get` | read-only | Read one cell: value, display text and formula. |
| `sheet_sheet_find` | `sheet.find` | read-only | Find text in a workbook's values and formulas, every sheet or one: at most 200 matches (xlsxy's find; bare find is Project's). |
| `sheet_formula_eval` | `formula.eval` | read-only | Evaluate a formula against the live workbook at ref (A1 by default) without writing it anywhere. |
| `sheet_sheet_stats` | `sheet.stats` | read-only | Sum, count, numeric count, average, min and max over a range. |
| `sheet_comment_list` | `comment.list` | read-only | Every comment of the workbook: sheet, cell, author and text. |
| `sheet_cell_set` | `cell.set` | — | Enter text into a cell as typing does (=formula, number, date, text), checked as an entry is: a locked cell of a protected sheet, an unfinished … |
| `sheet_range_set` | `range.set` | — | Enter a block of texts from start, each checked as cell.set checks it before any is written. |
| `sheet_range_clear` | `range.clear` | destructive | Clear a range's values and formulas, keeping formats, as Delete does. |
| `sheet_sheet_add` | `sheet.add` | — | Add a sheet and show it. |
| `sheet_sheet_rename` | `sheet.rename` | — | Rename a sheet; formulas follow. |
| `sheet_sheet_remove` | `sheet.remove` | destructive | Delete a sheet (never the last one). |
| `sheet_row_insert` | `row.insert` | — | Insert rows before zero-based row at. |
| `sheet_row_delete` | `row.delete` | destructive | Delete rows from zero-based row at. |
| `sheet_col_insert` | `col.insert` | — | Insert columns before zero-based column at. |
| `sheet_col_delete` | `col.delete` | destructive | Delete columns from zero-based column at. |
| `sheet_wb_save` | `wb.save` | destructive | Save the workbook to its file, or with path under a new name (save-as's rules: an existing file is refused unless replace is true). |

### `project`

| Tool | Verb | Hints | What it does |
|---|---|---|---|
| `project_status` | `proj.path` | read-only | Report the open project's path, modified flag, task count, and scheduled start/finish. |
| `project_tasks` | `task.list` | read-only | List every task of the live schedule (including unsaved edits): uid, name, outline level, manual (true = Manually Scheduled), duration, scheduled … |
| `project_get` | `task.get` | read-only | Read one task by UID; pass `fields` to read any Project field (progress, actuals, work, cost, baselines, variances, slack, constraints, ...) as … |
| `project_fields` | `task.fields` | read-only | List the Project field names `fields` can read, so a missing one is known to be unsupported rather than empty. |
| `project_set` | `task.set` | — | Edit a task: rename, change duration ("3d", "4h", "2w"; "0d" = milestone), change outline level (1..20), or switch between Manually and Auto … |
| `project_add` | `task.add` | — | Insert a new task after the task with uid `after` (or append at the end). |
| `project_del` | `task.del` | destructive | Delete a task by UID; a summary takes its subtasks with it (reply `removed` lists every UID). |
| `project_link` | `link.add` | — | Make task `uid` depend on task `pred` (type FS/SS/FF/SF, default FS; optional lag like "1d"). |
| `project_unlink` | `link.del` | destructive | Remove the dependency of task `uid` on task `pred`. |
| `project_find` | `find` | read-only | Find tasks whose name contains the query (case-insensitive). |
| `project_save` | `proj.save` | destructive | Save the open project to its file (or to `path` for save-as). |
| `project_assign_list` | `assign.list` | read-only | List resource assignments of the live schedule: every one, or those of task `uid` and/or of `resource` (a resource uid, or a name matched ignoring … |
| `project_assign_get` | `assign.get` | read-only | Read one assignment by its own UID; pass `fields` to read any Project assignment field as shown and as a value. |
| `project_assign_fields` | `assign.fields` | read-only | List the Project assignment field names `fields` can read on the project_assign_* tools, so a missing one is known to be unsupported rather than empty. |
| `project_assign_add` | `assign.add` | — | Assign a resource to task `task`. |
| `project_assign_set` | `assign.set` | — | Edit an assignment: units, work, overtime work, work contour, cost rate table, delay, or actuals (actual work, or percent work complete). |
| `project_assign_del` | `assign.del` | destructive | Remove an assignment by its own UID; the reply is {deleted, task}. |
| `project_resource_list` | `resource.list` | read-only | List the plan's resources: uid, id, name, type (work, material or cost), initials, group, code, email, material_label, max_units (a fraction; null … |
| `project_resource_get` | `resource.get` | read-only | Read one resource by its UID (from project_resource_list), with the fields project_resource_list reports. |
| `project_resource_add` | `resource.add` | — | Add a resource: a work resource at 100%, costs prorated, unless the fields say otherwise. |
| `project_resource_set` | `resource.set` | — | Edit a resource's fields by its UID. |
| `project_resource_del` | `resource.del` | destructive | Delete a resource by its UID with its assignments (each removed as the Resource Names cell removes a name, so its task follows its type); the … |
| `project_level_all` | `level.all` | — | Show the plan resource-leveled, as Resource > Level > Level All: tasks are delayed so no work resource is booked past its capacity. |
| `project_level_clear` | `level.clear` | destructive | Show the plan as scheduled again, as Clear Leveling; the reply is {leveled: false, overallocated}. |
| `project_level_overallocations` | `level.overallocations` | read-only | List the work resources booked past their capacity on the plan as shown: uid, name, max_units, peak_units (1.0 = 100%) and first (the first … |
| `project_cal_list` | `cal.list` | read-only | List the plan's calendars, base calendars first: uid, name, base {uid, name} or null, default (the project calendar), resources and tasks (the … |
| `project_cal_get` | `cal.get` | read-only | Read one calendar: its resolved week (seven days: day, working, times as ["HH:MM","HH:MM"] pairs, stated), exceptions (index, name, from, to, … |
| `project_cal_day` | `cal.day` | read-only | What a calendar works on a date and where that comes from: {date, working, times, based_on: {kind: exception \| work_week \| default, calendar, … |
| `project_cal_add` | `cal.add` | — | Add a calendar: derived from `base`, else a base calendar with Project's standard week (Monday to Friday, 08:00-12:00 and 13:00-17:00), or a copy … |
| `project_cal_set` | `cal.set` | — | Rename a calendar, rebase a derived one, or set days of its default week: `week` is an object of weekdays (Mon..Sun) to {working?, times?: … |
| `project_cal_exception_set` | `cal.exception.set` | — | Add (no index) or replace (index) a date-range exception of a calendar: from and to dates, non-working unless `times` (or working true, the … |
| `project_cal_exception_del` | `cal.exception.del` | destructive | Remove exception `index` of a calendar (a repeating exception is read only). |
| `project_cal_workweek_set` | `cal.workweek.set` | — | Add (no index) or replace (index) a work week of a calendar: from and to dates and the days it states, as project_cal_set's `week` ({} states … |
| `project_cal_workweek_del` | `cal.workweek.del` | destructive | Remove work week `index` of a calendar. |
| `project_cal_del` | `cal.del` | destructive | Delete a calendar nothing uses (not the project calendar, no task's or resource's, no other calendar's base); the reply is {deleted}. |

### Replies

The Word verbs answer terminal docxy's shapes and the Sheet verbs terminal
xlsxy's ([agent-control.md](agent-control.md)), with these differences:

- xlsxy's `find` is `sheet.find` (same arguments and reply).
- `doc.path` and `wb.path` add the tab's `tab` index and `title`; `doc.path`
  says `final`, `protected_view` and `read_only` when they hold, `wb.path`
  `read_only` and `protected` always.
- `doc.replace-all` is the ribbon's Replace All: what Find shows, read-only
  text skipped and counted in `read_only_skipped`.
- `doc.save` and `wb.save` are `save` (no `path`) or `save-as` (`path`, with
  `replace`) on that tab, answering its `doc.path` / `wb.path` with its
  `status`.
- A workbook saved as a macro-free type (`.xlsx`, `.xltx`) that would drop
  its macros (a VB project, Excel 4.0 macro sheets) is refused in the
  UI's question's words unless `drop_macros: true` (`save`, `save-as`,
  `wb.save`), which saves without them and drops the VB project from the
  tab, as Yes on the question does.
- `cell.get` has no `format` object.
- `range.set` writes nothing when any cell is refused; the error names it.
- `sheet.remove` answers `{removed, sheets, active}`.

The suite verbs:

| Verb | Arguments | Answer |
|---|---|---|
| `tabs.list` | — | `{tabs: [{index, kind, title, path, dirty, active, read_only, placeholder?}], active}`: `kind` is `word`, `sheet`, `project`, `mail`, `help`, `pdf` or an extension's kind id; `read_only` when the tab was opened read-only; `placeholder` when the tab's body is not drawn |
| `tab.activate` | `{tab}` (any kind) | the tab's row, after bringing it to the front as a click does |
| `open` | `{path, read_only?}` | the tab's row and `status`: an absolute path opened as File › Open opens it (recorded as a recent file), or a file already open brought to the front as it is; `read_only` opens a workbook read-only and is refused for any other file (`read_only opens only workbooks; open it normally and use save-as to keep the original`) |
| `new` | `{kind}`: `word`, `sheet`, `project` or an extension's kind id | the new tab's row (File › New) |
| `save` | `{tab?, drop_macros?}` | the row and `status`; a tab Save would ask a name for (never saved, read-only, repaired, converted, an imported Word 97-2003 file) is refused: `this tab needs a name: use save-as with a "path"` |
| `save-as` | `{tab?, path, replace?, drop_macros?}` | the row and `status`; the type follows the extension, as Save As; a relative path is against the tab's folder; a file that exists, other than the tab's own, is refused unless `replace` |
| `close` | `{tab?, discard?}` | `{closed: <row>}`; a tab with unsaved changes is refused (`tab has unsaved changes: save it, or pass discard: true`) unless `discard`, which is Don't Save (its changes are lost; a workbook's last AutoRecover copy is kept as a draft when the suite keeps drafts); an extension tab that refuses to close keeps it |
| `window.activate` | `{token?}` | `{activated: true}`: the selected window to the front; on Linux a `token` (an activation token or startup id another process handed over, #2325) is used for it |
| `app-info` | — | the build, the plugins and manuals |

### Refusals

A verb refuses what the UI refuses, in the UI's words, and changes nothing:

- every write verb, and `save`, `save-as`, `close`, `open`, `new` and
  `tab.activate`, while a modal dialog is open (`a dialog is open: <title>`);
- Word writes in Protected View, on a document marked as final, while Review
  shows No Markup or Original, while the header or footer is open for editing
  (`the header or footer is being edited: close it first`), and Markdown
  writes while Track Changes is on;
- Sheet writes in Protected View, while the person has a cell entry open
  (`a cell entry is open on Sheet1!B2: finish or cancel it first`), and an
  entry the grid would refuse: a locked cell of a protected sheet, an
  unfinished formula, part of an array, a data-validation rule (its alert's
  title and message), an insert that would push data off the sheet, a
  `range.set` block that would run past the sheet's last row or column.

`save`, `save-as`, `doc.save`, `wb.save` and a `close` without `discard`
wait the same way while the person has a workbook's cell entry, a Project
cell or the header or footer open, and a `close` also while a PDF form field
is being filled in: the UI's save and close would commit what they are
typing. A Word write, and a `close` without `discard` of a Word tab, also
wait while a new comment is being written on it (`a comment is being
written: post or cancel it first`); saves leave the comment alone.

A verb that switches, opens, creates, closes or saves a tab (`tab.activate`,
`open`, `new`, `close`, `save`, `save-as`, `doc.save`, `wb.save`, and
Project's `proj.new` and `proj.open`) waits while the person has anything
open on the window: the sheet's comment bar, the sheet-rename bar, a File ›
Info property, a range field, a rule or row-height bar, the Name Box or an
edited Font or Font Size box, a file dialog on Windows (requests wait
unanswered while one is up, see `docs/claude/suite-shell.md`; one that runs
anyway, when another window's move or resize loop drains the queue, is
refused), or the Project prompt of the tab in front. It answers that bar's message,
whichever tab it names. The one exception is a `close` of the tab in front
with `discard`: its bars go with it, as Don't Save. A verb that moves rows,
columns or sheets (`row.*`, `col.*`, `sheet.add`, `sheet.remove`,
`sheet.rename`) on the tab in front waits for the same bars, since it would
move the cells and sheets they name. Nothing is committed for the person.
`tab.activate` on the tab already in front changes nothing, and a save leaves
the File page as it was.

`doc.replace-range`, `doc.insert`, `doc.append`, `doc.format`,
`doc.set-style` and `doc.replace-all` keep the person's caret and selection
on their own text: an edit before them moves them with it, one after them
(or a format) leaves them, and one over them puts the caret at the edit's
start, with no selection. `doc.undo` and `doc.redo` move the caret as the
ribbon's Undo and Redo do.

A write that changes nothing (a `range.clear` of empty cells, a rename to
the same name) leaves the tab clean and takes no undo step.

A Sheet entry is read as typed text is, without typing's fixed decimal
places (`5` stays 5).

## In harness mode

A `--harness` instance serves these verbs too, after its own: the harness's
`open` and `save-as` (a superset, for case setup) win over the suite verbs
of those names; `close`, `new`, `tabs.list`, `tab.activate` and
`window.activate` are the suite's.

## Mounting an extension's verbs

A build that links an extension (a Mail surface, a chat surface) passes
`ext::Extensions` to `run`, and may mount control namespaces in its
`control` field. Build `Extensions` with `..Default::default()`, so a field
added later does not break the build.

```rust
use docxy_suite::ext::{self, ControlAnswer, ControlNamespace, ControlTool, Json};

let schema = Json::parse(r#"{"type":"object","properties":{"folder":{"type":"string"}}}"#).unwrap();
let mail = ControlNamespace::new(
    "mail",
    vec![
        ControlTool::new("messages.list", "List a folder's messages.", schema.clone()).read_only(),
        ControlTool::new("message.send", "Send a draft.", schema).destructive(),
    ],
)
.kinds(["mail"])
.app(|verb, args, window, cx| ControlAnswer::Ready(Err("no mail tab is open".into())));

docxy_suite::run(ext::Extensions {
    mail: Some(factory),
    control: vec![mail],
    ..Default::default()
});
```

The suite serves an extension's namespace whether or not the user switched
the extension off in Settings (#2328). A handler that should answer nothing
while it is off asks `ext::enabled("mail", cx)` (an `ExtKind`'s id for a
further kind).

- **Names.** A namespace is lowercase letters and digits, starting with a
  letter; a verb lowercase letters, digits, `.` and `-`. The wire verb is
  `<namespace>.<verb>` (`mail.messages.list`), the tool
  `<namespace>_<verb>` with `.` and `-` as `_` (`mail_messages_list`), at
  most 64 characters. The suite's namespaces (`suite`, `word`, `sheet`,
  `project`) and the first part of every built-in verb (`doc`, `wb`, `cell`,
  `range`, `row`, `col`, `tab`, `tabs`, `window`, `proj`, `task`, ...) are
  taken. A namespace that breaks a rule, repeats an earlier one, or has a
  tool whose name is too long or repeats another tool's is left out, said on
  stderr and in the crash log as a tab kind that does not load is.
- **Tools.** `ControlTool::new(verb, description, input_schema)`: the schema
  is a JSON Schema object; the suite adds `target`, and `tab` when the
  namespace has `kinds`. `.read_only()` sets `readOnlyHint`,
  `.destructive()` `destructiveHint` (anything that sends, posts, deletes,
  accepts or declines). `suite --mcp` lists the build's namespaces after the
  suite's own.
- **Routing.** `kinds` are the tab kinds whose surfaces answer: `"mail"`
  for the Mail tab, or an `ExtKind` id. A call's `tab` must name a tab of
  one of them; without one, the active tab answers when it is one, else the
  namespace's `app` handler (tab-less verbs), else the call fails with
  `no <namespace> tab is open`.
- **Answering.** The tab's surface answers in `TabSurface::control(verb,
  args, window, cx)`: `verb` without the namespace, `args` without `tab` and
  `target`; `None` is `unknown verb`. It is called while the suite's view is
  being updated, so it must not update the suite. `ControlAnswer::Ready`
  answers now; `ControlAnswer::Pending(task)` hands a `cx.spawn` task the
  suite awaits outside its update, for at most 50 s
  (`ext::CONTROL_PENDING_MAX`), then answers `<verb> timed out after 50 s`.
  Requests are served one at a time, so a pending verb holds the next ones:
  answer `Pending` only for work actually started (a server round trip), and
  keep it short.
- **Edits.** A verb that edits goes through the path the extension's own UI
  takes (its undo stack, its outbox), so the result shows at once and is
  undone as a keypress's would be.

The test extension (`ext_fixture.rs`, a harness case's `ext fixture` line)
mounts `fixture`: `fixture.status` (read, answered now) and `fixture.mark`
(write, answered by a task); `uiharness/cases/suite-control.uit` drives both.

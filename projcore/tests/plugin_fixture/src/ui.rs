//! The fixture's version target and user interface (the optional symbols
//! `projcore::plugin_abi` documents): one of everything the hosts render, so
//! their plumbing is covered end to end without any real plugin.
//!
//! - Ribbon: on the Task tab a group "Fixture" with a large button
//!   `fixture.hello`, a toggle `fixture.flag`, a toggle `fixture.plain` with
//!   no icon (its label is drawn, #1608; `fixture.flat` on the Gantt Chart
//!   Format tab is the same) and a gallery `fixture.palette` of two swatches
//!   (`fixture.blue`, `fixture.red`), and a dialog launcher `fixture.font`
//!   (KeyTip ZN, #1669).
//!   The Gantt Chart Format tab's "Fixture Format" has the same launcher: it
//!   is drawn in place at every CI width, where the Task tab's group is
//!   collapsed.
//!   On the Gantt Chart Format tab a second group "Fixture Percent" after
//!   "Fixture Format" declares `priority` 120 and holds five small labelled
//!   buttons (`fixture.pct0` to `fixture.pct100`, #1685).
//! - On the Report tab a group "Fixture Wide" holds `fixture.wide`, nine
//!   colour swatches: in place a window of six and a More button (#1823). Its
//!   swatches are not commands; the state checks the eighth
//!   (`fixture.wide.7`), so the window shows tiles 2 to 7.
//! - Menus: a row-menu item `fixture.rename` after "Notes...", and
//!   `fixture.mark` after it (#1667).
//! - Dialogs: a Task Information page "Fixture" with a multiline, a grid and
//!   a `cell` grid (#1558: a dropdown, a checkbox, a date and a number in
//!   one column) (and a header label drawn above every page, #1609), and a dialog
//!   `fixture.options` (a number and a label the state fills from the number
//!   and the first selected task's name in a `Numbers` group box, a grid of
//!   the plan's task names whose selected row the state keeps on the
//!   selected task (#1610), a sample box the state styles, a filling memo,
//!   a Styles page whose font style follows a changed number (#1670); a
//!   fixed size, two columns, Help bottom left, #1609; a Bump button) that
//!   `fixture.hello` opens; OK sends `fixture.hello` again with the values,
//!   Bump sends it with `button: "bump"` (one `task.set` op naming the task
//!   "Bumped by fixture", the dialog kept open), Help is the host's (#1609: the
//!   dialog names no `help` URL, so the host says its documentation is
//!   coming). A header text `fixture.title` sits above the page and the
//!   echo label repeats its value, which the state sees at open; the header
//!   text spans two columns beside a tag field. The modeless `fixture.sheet`
//!   has its buttons down the right (Help last, opening its `help` page) and
//!   a grid of six rows.
//! - Commands: `fixture.hello` (the dialog, then a status with its number),
//!   `fixture.flag`, `fixture.plain` and `fixture.flat` (each flips its
//!   toggle: a view switch of its own name the host stores in the plan's
//!   formatting, #1553), the swatches (set the palette,
//!   returned as `view.palette`), `fixture.rename` (one `task.set` op
//!   renaming the first selected task to "Renamed by fixture"), and
//!   `task-information` (the page's OK: a status with the note's length),
//!   and `fixture.format` (#1575: sets the plan's gridlines through
//!   `view.gridlines`: dotted red Gantt rows with every second one solid
//!   blue, no sheet rows, solid green sheet columns and a solid red project
//!   start line, and #1666: a normal-weight 9 pt Middle Timescale Tier and
//!   a red italic light-fill Bottom Timescale Tier through
//!   `view.text_styles`; a second press, seeing the view's Gantt Rows
//!   dotted, clears them all with null).
//!   and `fixture.bars` (#1696: sets two bar style rows through `view.bars`,
//!   a normal-task row 1 with Resource Names to the right and a not-summary
//!   row 2 with other marks, one `view.task_bars` override of task 1 and
//!   the `fixture.names` switch; a second press, seeing rows in the view,
//!   clears both with null and leaves the switch on).
//!   and `fixture.layout` (#1695: sets the Layout object through `view.layout`:
//!   12 pt bars, roll-up on, round bars off, splits and drawings off and the
//!   date format `1/28`; a second press, seeing a bar height in the view,
//!   clears it with null).
//!   and `fixture.font` (#1669: the Fixture group's launcher; a status only,
//!   which adds the settings applied when they are not the defaults, #2328).
//!   and `fixture.richnote` (#1801, no control: a host runs it by id): the
//!   first selected task's notes back through `task.set rich_notes`, bold
//!   from the plan's plain notes, or with an italic bullet added to the
//!   markup `view.rich_notes` holds for it.
//!   and `fixture.mark` (#1667, a row-menu item after Rename: one
//!   `task.set` marking the first selected task and making it 3 days long,
//!   one `proj.highlight` of its name, and `view.text_styles` styling Marked
//!   Tasks bold, Highlighted Tasks on pale yellow and Changed Cells red
//!   italic).
//! - Overlay: a polyline with an arrowhead from the first bar's end to the
//!   second bar's start, a text label at the first bar, and a `selected N`
//!   label at the selected task's bar when the request names one (#1565),
//!   italic and underlined (#1668).
//!   With the `fixture.names` switch on it also writes each row's Resource
//!   Names right of its bar, unless a bar style row of the view already has
//!   a text field of that name (#1696), in the font, bold, italic,
//!   underline and strikethrough of the view's `Bar Text - Right` style
//!   (#1668).

use crate::json::{Json, quote};
use crate::{OK, UNSUPPORTED_EXTENSION, YppxBuf, bytes, fail, give};
use std::sync::Mutex;

/// The hosts this build of the fixture is for: the suite's 1.x and
/// yppxy's 0.1.x (yppxy keeps its own version line).
const TARGET: &str = r#"{"suite":"1.*","yppxy":"0.1.*","built_against":"fixture"}"#;

const MANIFEST: &str = r##"{
  "ribbon":[{"tab":"Task","groups":[{"title":"Fixture","launcher":{"id":"fixture.font","tip":"Font (fixture launcher)","keytip":"ZN"},"controls":[
    {"id":"fixture.hello","kind":"button","label":"Hello","tip":"Say hello from the fixture","keytip":"XH","icon":"comment","large":true},
    {"id":"fixture.flag","kind":"toggle","label":"Flag","tip":"A toggle the fixture keeps","keytip":"XF","icon":"lock"},
    {"id":"fixture.plain","kind":"toggle","label":"Plain","tip":"A toggle with no icon: its label is drawn (#1608)","keytip":"XP","icon":""},
    {"id":"fixture.palette","kind":"gallery","label":"Palette","tip":"Bar palettes","swatches":[
      {"id":"fixture.blue","label":"Blue","color":"#3366CC","preview":"fixture.blue"},
      {"id":"fixture.red","label":"Red","color":"#CC3333","preview":"fixture.red"}]},
    {"id":"fixture.bold","kind":"toggle","label":"Bold","tip":"Bold on the selected cells (the view's cells)","keytip":"XB","icon":"bold"},
    {"id":"fixture.sheet","kind":"button","label":"Sheet (fixture)","tip":"A modeless dialog with a grid and buttons of its own","keytip":"XS","icon":"table"},
    {"id":"fixture.bars","kind":"button","label":"Bars (fixture)","tip":"Sets or resets the view's bar style rows and one task's bar override (#1696)","keytip":"XR","icon":"table"},
    {"id":"fixture.layout","kind":"button","label":"Layout (fixture)","tip":"Sets or clears the Layout dialog's chart settings (#1695)","keytip":"XL","icon":"table"}]}]},
    {"tab":"Gantt Chart Format","groups":[{"title":"Fixture Format","before":"Bar Styles","launcher":{"id":"fixture.font","tip":"Font (fixture launcher)","keytip":"ZN"},"controls":[
    {"id":"fixture.format","kind":"button","label":"Format (fixture)","tip":"A group placed before Bar Styles; sets or clears the plan's gridlines","icon":"font-name"},
    {"id":"fixture.flat","kind":"toggle","label":"Flat","tip":"A toggle with no icon on a tab that fits: its drawn label is measured (#1608)","icon":""}]},
    {"title":"Fixture Percent","after":"Fixture Format","priority":120,"controls":[
    {"id":"fixture.pct0","kind":"button","label":"0%","tip":"Five small labelled buttons stack three deep (#1685)"},
    {"id":"fixture.pct25","kind":"button","label":"25%"},
    {"id":"fixture.pct50","kind":"button","label":"50%"},
    {"id":"fixture.pct75","kind":"button","label":"75%"},
    {"id":"fixture.pct100","kind":"button","label":"100% Complete"}]}]},
    {"tab":"Report","groups":[{"title":"Fixture Wide","priority":1,"controls":[
    {"id":"fixture.wide","kind":"gallery","label":"Wide","tip":"Nine colour swatches: in place a window of six and a More button (#1823)","swatches":[
      {"id":"fixture.wide.0","label":"Wide 0","color":"#3366CC"},
      {"id":"fixture.wide.1","label":"Wide 1","color":"#CC3333"},
      {"id":"fixture.wide.2","label":"Wide 2","color":"#44AA66"},
      {"id":"fixture.wide.3","label":"Wide 3","color":"#AA8833"},
      {"id":"fixture.wide.4","label":"Wide 4","color":"#7744AA"},
      {"id":"fixture.wide.5","label":"Wide 5","color":"#33AAAA"},
      {"id":"fixture.wide.6","label":"Wide 6","color":"#AA3388"},
      {"id":"fixture.wide.7","label":"Wide 7","color":"#555555"},
      {"id":"fixture.wide.8","label":"Wide 8","color":"#88AA22"}]}]}]},
    {"tab":"View","groups":[{"title":"Fixture Styles","priority":0,"controls":[
    {"id":"fixture.styles","kind":"gallery","label":"Styles","keytip":"XG","tip":"Two sections of palette tiles (#1761)","swatches":[
      {"id":"fixture.styles.0","label":"Blue one","section":"Scheduling Styles","preview":"fixture.blue","color":"#3366CC"},
      {"id":"fixture.styles.1","label":"Red one","section":"Scheduling Styles","preview":"fixture.red","color":"#CC3333"},
      {"id":"fixture.styles.2","label":"Blue two","section":"Scheduling Styles","preview":"fixture.blue"},
      {"id":"fixture.styles.3","label":"Red two","section":"Presentation Styles","preview":"fixture.red"},
      {"id":"fixture.styles.4","label":"Colour only","section":"Presentation Styles","color":"#44AA66"},
      {"id":"fixture.styles.5","label":"Blue three","section":"Presentation Styles","preview":"fixture.blue"}]}]}]}],
  "menus":[{"menu":"row","items":[{"id":"fixture.rename","label":"Rename (fixture)","icon":"comment","after":"Notes..."},{"id":"fixture.mark","label":"Mark (fixture)","icon":"comment","after":"Rename (fixture)"}]}],
  "dialogs":[
    {"id":"task-information","header":[{"name":"fixture.head","label":"Fixture head:","kind":"label","value":"on every page"}],
     "pages":[{"name":"Fixture","columns":2,"controls":[
      {"name":"fixture.note","label":"Fixture &note:","kind":"multiline","value":""},
      {"name":"fixture.grid","label":"Fixture items","kind":"grid","columns":[{"name":"Name","kind":"text"},{"name":"Done","kind":"checkbox"}],"value":[["a","false"],["b","true"]]},
      {"name":"fixture.pick","label":"Fixture p&ick:","kind":"dropdown","items":["none"],"value":"none"},
      {"name":"fixture.locked","label":"Fixture locked","kind":"checkbox","value":true},
      {"name":"fixture.rich","label":"Fixture &rich:","kind":"richtext","value":"","span":2},
      {"name":"fixture.cells","label":"Fixture cells","kind":"grid","span":2,"columns":[{"name":"Field","kind":"label"},{"name":"Value","kind":"cell"}],"value":[["Discipline",{"kind":"dropdown","items":["Civil","Electrical"],"value":"Civil"}],["Done",{"kind":"checkbox","value":false}],["Due",{"kind":"date","value":"2026-01-02"}],["Qty",{"kind":"number","value":3}]]}]}]},
    {"id":"fixture.options","title":"Fixture Options","size":[460,400],"header":[{"name":"fixture.title","label":"&Title:","kind":"text","value":"Fixture","span":2},{"name":"fixture.tag","label":"Ta&g:","kind":"text","value":""}],"pages":[{"name":"General","columns":2,"controls":[
      {"name":"n","label":"&Number:","kind":"number","value":"1","group":"Numbers"},
      {"name":"fixture.echo","label":"","kind":"label","value":"","group":"Numbers"},
      {"name":"fixture.tasks","label":"Tasks","kind":"grid","columns":[{"name":"Name","kind":"text"}],"value":[],"min_rows":3},
      {"name":"fixture.sample","label":"Sample","kind":"sample","value":{"text":"AaBbYyZz"}},
      {"name":"fixture.memo","label":"&Memo:","kind":"multiline","value":"","span":2,"fill":true}]},
      {"name":"Styles","columns":3,"controls":[
      {"name":"fixture.font","label":"&Font:","kind":"list","items":["Calibri","Segoe UI","Times New Roman"],"value":"Segoe UI"},
      {"name":"fixture.style","label":"Font st&yle:","kind":"list","items":["Regular","Italic","Bold","Bold Italic"],"value":"Regular"},
      {"name":"fixture.size","label":"&Size:","kind":"list","items":["8","9","10","11","12","14"],"value":"11"}]}],
     "buttons":["OK","Cancel",{"id":"help","label":"Help","cancel":true},{"id":"bump","label":"&Bump"}]},
    {"id":"fixture.sheet","title":"Fixture Sheet","modeless":true,"placement":"right","help":"https://example.test/fixture-help","pages":[{"name":"Sheet","controls":[
      {"name":"fixture.rows","label":"Tasks","kind":"grid","commit_command":true,"min_rows":6,"columns":[{"name":"Pick","kind":"check"},{"name":"Name","kind":"text"},{"name":"Units","kind":"number"}],"value":[]}]}],
     "buttons":[{"id":"apply","label":"&Apply","default":true},{"id":"clear","label":"Clear"},{"id":"close","label":"Close","cancel":true},"Help"]}],
  "palettes":[
    {"id":"fixture.blue","label":"Blue","bars":[{"kind":"on-track","color":"#3366CC","shape":"bar"},{"kind":"critical","color":"#1F3763","shape":"bar"}]},
    {"id":"fixture.red","label":"Red","bars":[{"kind":"on-track","color":"#CC3333","shape":"bar"},{"kind":"critical","color":"#7F0000","shape":"bar"}]}],
  "text_style_categories":["Fixture Tasks","Late Tasks","Placeholder Tasks","External Tasks","Marked Tasks","Highlighted Tasks","Changed Cells"]
}"##;

/// The chosen palette, kept across calls.
static PALETTE: Mutex<String> = Mutex::new(String::new());

/// The selection's first task and column, when the request has them: the
/// cursor cell, as the host lists the cursor's task and column first (#1756).
fn cursor_cell(req: &Json) -> Option<(i64, String)> {
    let sel = req.get("selection")?;
    let uid = sel.get("uids")?.list().first()?.num()? as i64;
    let col = sel.get("cols")?.list().first()?.str()?.to_string();
    Some((uid, col))
}

/// Whether the cursor cell is bold in the view's `cells` (#1572).
fn bold(req: &Json) -> bool {
    let Some((uid, col)) = cursor_cell(req) else {
        return false;
    };
    req.get("view")
        .and_then(|v| v.get("cells"))
        .map(Json::list)
        .unwrap_or(&[])
        .iter()
        .find(|c| {
            c.get("uid").and_then(Json::num).map(|n| n as i64) == Some(uid)
                && c.get("column").and_then(Json::str) == Some(col.as_str())
        })
        .and_then(|c| c.get("bold"))
        .and_then(Json::bool)
        .unwrap_or(false)
}

/// The toggle's state: the `fixture.flag` switch of the request's view.
fn flag(req: &Json) -> bool {
    switch_on(req, "fixture.flag")
}

/// A named switch of the request's view (#1553); off when absent.
fn switch_on(req: &Json, name: &str) -> bool {
    req.get("view")
        .and_then(|v| v.get("switches"))
        .and_then(|s| s.get(name))
        .and_then(Json::bool)
        .unwrap_or(false)
}

fn palette() -> String {
    let p = PALETTE.lock().unwrap_or_else(|e| e.into_inner());
    if p.is_empty() {
        "fixture.blue".to_string()
    } else {
        p.clone()
    }
}

/// # Safety
/// `out` is a valid buffer pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_plugin_target(out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    unsafe { give(out, TARGET.as_bytes().to_vec()) };
    OK
}

#[unsafe(no_mangle)]
pub extern "C" fn yppx_ui_abi() -> u32 {
    1
}

/// # Safety
/// `out` is a valid buffer pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_ui_manifest(out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    unsafe { give(out, MANIFEST.as_bytes().to_vec()) };
    OK
}

/// The request's JSON, or the malformed-input code.
///
/// # Safety
/// `input` points at `len` bytes.
unsafe fn request(input: *const u8, len: usize) -> Result<Json, i32> {
    // SAFETY: the caller's contract.
    let text = std::str::from_utf8(unsafe { bytes(input, len) })
        .map_err(|_| fail(crate::MALFORMED_INPUT, "the request is not UTF-8"))?;
    Json::parse(text).map_err(|e| fail(crate::MALFORMED_INPUT, &format!("bad request JSON: {e}")))
}

/// Each `<Task>`'s first `<tag>` text, in order, read off the MSPDI text
/// (the fixture parses no plan).
fn task_field(req: &Json, tag: &str) -> Vec<String> {
    let plan = req.get("plan").and_then(Json::str).unwrap_or_default();
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = plan;
    while let Some(at) = rest.find("<Task>") {
        rest = &rest[at + 6..];
        let end = rest.find("</Task>").unwrap_or(rest.len());
        let task = &rest[..end];
        out.push(match task.find(&open) {
            Some(n) => {
                let after = &task[n + open.len()..];
                after[..after.find(&close).unwrap_or(after.len())].to_string()
            }
            None => String::new(),
        });
        rest = &rest[end..];
    }
    out
}

/// The plan's task names, in order.
fn task_names(req: &Json) -> Vec<String> {
    task_field(req, "Name")
}

/// The name of the plan's task `uid`.
fn task_name_of(req: &Json, uid: i64) -> Option<String> {
    let uids = task_field(req, "UID");
    let at = uids.iter().position(|u| u.trim() == uid.to_string())?;
    task_names(req).get(at).cloned()
}

/// A number control's value as text: the host sends what was typed, a
/// test may send a number.
fn number_text(n: &Json) -> String {
    match n {
        Json::Str(s) => s.clone(),
        Json::Num(x) => x.to_string(),
        _ => String::new(),
    }
}

/// The Fixture Sheet dialog's rows (#1602): one per task, `Pick` kept from
/// the open dialog's values by name, `Units` 100.
fn sheet_rows(req: &Json, values: Option<&Json>) -> String {
    let picked: Vec<String> = values
        .and_then(|v| v.get("fixture.rows"))
        .map(Json::list)
        .unwrap_or(&[])
        .iter()
        .filter(|row| row.list().first().and_then(Json::str) == Some("true"))
        .filter_map(|row| row.list().get(1).and_then(Json::str))
        .map(str::to_string)
        .collect();
    let rows: Vec<String> = task_names(req)
        .iter()
        .map(|name| format!(r#"["{}",{},"100"]"#, picked.contains(name), quote(name)))
        .collect();
    format!("[{}]", rows.join(","))
}

/// How many rows of the open Fixture Sheet are picked.
fn picked_count(values: Option<&Json>) -> usize {
    values
        .and_then(|v| v.get("fixture.rows"))
        .map(Json::list)
        .unwrap_or(&[])
        .iter()
        .filter(|row| row.list().first().and_then(Json::str) == Some("true"))
        .count()
}

/// The first selected uid of a request's `selection`.
fn first_uid(req: &Json) -> Option<i64> {
    req.get("selection")?
        .get("uids")?
        .list()
        .first()?
        .num()
        .map(|n| n as i64)
}

/// # Safety
/// The pointers follow the ABI: `input` `len` bytes, `out` a valid buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_ui_state(input: *const u8, len: usize, out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    let req = match unsafe { request(input, len) } {
        Ok(req) => req,
        Err(code) => return code,
    };
    let selected = first_uid(&req).is_some();
    let mut reply = format!(
        r#"{{"controls":{{"fixture.flag":{{"enabled":true,"checked":{}}},"fixture.plain":{{"enabled":true,"checked":{}}},"fixture.flat":{{"enabled":true,"checked":{}}},"fixture.bold":{{"enabled":{selected},"checked":{}}},"fixture.rename":{{"enabled":{selected}}},"fixture.mark":{{"enabled":{selected}}}}},"gallery":{{"fixture.palette":{},"fixture.styles":"fixture.styles.1","fixture.wide":"fixture.wide.7"}}"#,
        flag(&req),
        switch_on(&req, "fixture.plain"),
        switch_on(&req, "fixture.flat"),
        bold(&req),
        quote(&palette())
    );
    // A Task Information dialog about to open: the page's values.
    if let Some(dialog) = req.get("dialog") {
        // The modeless Fixture Sheet (#1602): its rows follow the plan (a
        // row per task, the picks kept by name) and Clear is enabled while
        // a row is picked, asked again on every change of its controls.
        if dialog.get("id").and_then(Json::str) == Some("fixture.sheet") {
            let values = dialog.get("values");
            reply.push_str(&format!(
                r#","values":{{"fixture.rows":{}}},"enabled":{{"clear":{}}}"#,
                sheet_rows(&req, values),
                picked_count(values) > 0
            ));
        }
        // Fixture Options (#1610): the label says the number typed and the
        // first selected task's name, so it follows the number (a control
        // change) and Bump's rename (the plan moved under a modal dialog).
        if dialog.get("id").and_then(Json::str) == Some("fixture.options") {
            let n = dialog
                .get("values")
                .and_then(|v| v.get("n"))
                .map_or_else(String::new, number_text);
            // The header's declared value reaches the state at open (#1609).
            let title = dialog
                .get("values")
                .and_then(|v| v.get("fixture.title"))
                .and_then(Json::str)
                .unwrap_or("?");
            let name = first_uid(&req)
                .and_then(|uid| task_name_of(&req, uid))
                .unwrap_or_default();
            // The grid: one row per task, the selected task's row selected
            // (a modal dialog's grid follows the plan, #1610); the sample
            // follows the number (odd: bold; size 12 + n, #1609).
            let names = task_names(&req);
            let rows: Vec<String> = names.iter().map(|n| format!("[{}]", quote(n))).collect();
            let selected = first_uid(&req)
                .and_then(|uid| {
                    task_field(&req, "UID")
                        .iter()
                        .position(|u| u.trim() == uid.to_string())
                })
                .map_or("null".to_string(), |i| i.to_string());
            let n_val: f64 = n.parse().unwrap_or(0.0);
            // The number is the dialog's "item to change" (#1670): when it
            // differs from the one the label last showed (the label is the
            // fixture's memory, empty at open), the font style follows it
            // (odd: Bold, even: Regular); a re-ask the style itself caused,
            // a rename or a title edit leaves the style as picked.
            let shown = dialog
                .get("values")
                .and_then(|v| v.get("fixture.echo"))
                .and_then(Json::str)
                .and_then(|echo| echo.strip_prefix("Number "))
                .and_then(|rest| rest.split_once(" for "))
                .map(|(shown, _)| shown.to_string());
            let style = match shown {
                Some(shown) if shown != n => format!(
                    r#","fixture.style":{}"#,
                    quote(if n_val as i64 % 2 == 1 {
                        "Bold"
                    } else {
                        "Regular"
                    })
                ),
                _ => String::new(),
            };
            let follow = if style.is_empty() {
                ""
            } else {
                r#","follow":["fixture.style"]"#
            };
            // Help is greyed while the number is 0 (#1609: the host refuses a
            // disabled Help like any button).
            reply.push_str(&format!(
                r#","values":{{"fixture.echo":{},"fixture.tasks":[{}],"fixture.tasks.selected_row":{selected},"fixture.sample":{{"text":"AaBbYyZz","bold":{},"size":{}}}{style}}},"enabled":{{"help":{}}}{follow}"#,
                quote(&format!("Number {n} for {name} ({title})")),
                rows.join(","),
                n_val as i64 % 2 == 1,
                12 + (n_val as i64).clamp(0, 12),
                n_val != 0.0
            ));
        }
        if dialog.get("id").and_then(Json::str) == Some("task-information") {
            let uid = dialog.get("uid").and_then(Json::num).unwrap_or(0.0) as i64;
            // The values, the dropdown's items for this plan (#1556) and a
            // control greyed by the state.
            reply.push_str(&format!(
                r#","values":{{"fixture.note":{},"fixture.rich":{},"fixture.grid":[["task","false"],["{uid}","true"]],"fixture.pick":"{uid}"}},"items":{{"fixture.pick":["task","{uid}"]}},"enabled":{{"fixture.locked":false}}"#,
                quote(&format!("note for task {uid}")),
                // A richtext's value is markup (#1557).
                quote(&format!("<p>rich <b>text</b> for task {uid}</p>"))
            ));
        }
    }
    reply.push('}');
    // SAFETY: the ABI's contract.
    unsafe { give(out, reply.into_bytes()) };
    OK
}

/// # Safety
/// The pointers follow the ABI: `input` `len` bytes, `out` a valid buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_ui_command(input: *const u8, len: usize, out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    let req = match unsafe { request(input, len) } {
        Ok(req) => req,
        Err(code) => return code,
    };
    let id = req.get("id").and_then(Json::str).unwrap_or_default();
    let reply = match id {
        // The gridlines (#1575) and the timescale tiers' text styles
        // (#1666): set them, or, seeing the gridlines set in the view, put
        // every line back to its default and clear the two styles.
        "fixture.format" => {
            let set = req
                .get("view")
                .and_then(|v| v.get("gridlines"))
                .and_then(|g| g.get("Gantt Rows"))
                .and_then(|g| g.get("type"))
                .and_then(Json::str)
                == Some("dotted");
            if set {
                r#"{"ops":[],"status":"Fixture: format","view":{"gridlines":null,
                    "text_styles":{"Middle Timescale Tier":null,"Bottom Timescale Tier":null}}}"#
                    .to_string()
            } else {
                r##"{"ops":[],"status":"Fixture: format","view":{"gridlines":{
                    "Gantt Rows":{"type":"dotted","color":"#CC3333","interval":2,"interval_type":"solid","interval_color":"#3366CC"},
                    "Sheet Rows":{"type":"none"},
                    "Sheet Columns":{"type":"solid","color":"#33AA33"},
                    "Project Start":{"type":"solid","color":"#CC3333"}},
                    "text_styles":{
                    "Middle Timescale Tier":{"bold":false,"size":9},
                    "Bottom Timescale Tier":{"color":"#C00000","italic":true,"pattern":"light-fill"}}}}"##
                    .to_string()
            }
        }
        // The bar style rows (#1696): set them, or, seeing rows in the view,
        // clear the table and the overrides.
        "fixture.bars" => {
            let set = req
                .get("view")
                .and_then(|v| v.get("bars"))
                .map(Json::list)
                .is_some_and(|rows| !rows.is_empty());
            if set {
                r#"{"ops":[],"status":"Fixture: bars reset","view":{"bars":null,"task_bars":null}}"#
                    .to_string()
            } else {
                r##"{"ops":[],"status":"Fixture: bars","view":{"switches":{"fixture.names":true},
                    "bars":[
                      {"name":"Main","show_for":["Normal"],"row":1,
                       "start":{"shape":"diamond","type":"framed","color":"#CC3333"},
                       "middle":{"shape":"full","color":"#CC3333"},
                       "end":{"shape":"arrow-right","type":"solid"},
                       "text":{"right":"Resource Names"}},
                      {"name":"Detail","show_for":["Not Summary"],"row":2,
                       "start":{"shape":"square"},
                       "middle":{"shape":"narrow-middle","pattern":"light-fill","color":"#3366CC"},
                       "end":{"shape":"circle","type":"dashed"},
                       "text":{"inside":"Name"}}],
                    "task_bars":[{"uid":1,"middle":{"color":"#33AA33"},"text":{"top":"Overridden"}}]}}"##
                    .to_string()
            }
        }
        // The Layout fields (#1695): set them, or, seeing a bar height in
        // the view, clear them all.
        "fixture.layout" => {
            let set = req
                .get("view")
                .and_then(|v| v.get("layout"))
                .and_then(|l| l.get("bar_height"))
                .is_some_and(|h| !h.is_null());
            if set {
                r#"{"ops":[],"status":"Fixture: layout reset","view":{"layout":null}}"#.to_string()
            } else {
                r#"{"ops":[],"status":"Fixture: layout","view":{"layout":{"bar_height":12,
                    "rollup":true,"hide_rollup_expanded":false,"round_bars":false,
                    "show_splits":false,"show_drawings":false,"bar_text_date_format":"1/28"}}}"#
                    .to_string()
            }
        }
        // The categories that need a model feature (#1667): marks the first
        // selected task and makes it 3 days long (a visible change, so its
        // Duration and Finish are changed cells), highlights it by name, and
        // styles Marked Tasks, Highlighted Tasks and Changed Cells, all in
        // the command's one batch.
        "fixture.mark" => match first_uid(&req) {
            Some(uid) => {
                let name = task_name_of(&req, uid).unwrap_or_default();
                format!(
                    r##"{{"ops":[{{"verb":"task.set","args":{{"uid":{uid},"marked":true,"duration":"3d"}}}},
                    {{"verb":"proj.highlight","args":{{"field":"Name","values":[{}]}}}}],
                    "status":{},"view":{{"text_styles":{{
                    "Marked Tasks":{{"bold":true}},
                    "Highlighted Tasks":{{"background":"#FFFF99"}},
                    "Changed Cells":{{"color":"#C00000","italic":true}}}}}}}}"##,
                    quote(&name),
                    quote(&format!("Fixture: marked task {uid}"))
                )
            }
            None => r#"{"ops":[],"status":"Fixture: select a task first"}"#.to_string(),
        },
        // Rich task notes (#1801), the downstream's loop: read the first
        // selected task's markup from `view.rich_notes`, else its plain
        // notes from the plan (MSPDI, already escaped as markup needs),
        // and write it back through `task.set rich_notes`: plain notes come
        // back bold, line by line; stored markup gains an italic bullet.
        "fixture.richnote" => match first_uid(&req) {
            Some(uid) => {
                let stored = req
                    .get("view")
                    .and_then(|v| v.get("rich_notes"))
                    .and_then(|n| n.get(&uid.to_string()))
                    .and_then(Json::str);
                let markup = match stored {
                    Some(m) => format!("{m}\n<li><i>again</i></li>"),
                    None => {
                        let uids = task_field(&req, "UID");
                        let plain = uids
                            .iter()
                            .position(|u| u.trim() == uid.to_string())
                            .and_then(|at| task_field(&req, "Notes").get(at).cloned())
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| "note".to_string());
                        plain
                            .split('\n')
                            .map(|line| format!("<p><b>{line}</b></p>"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                };
                format!(
                    r#"{{"ops":[{{"verb":"task.set","args":{{"uid":{uid},"rich_notes":{}}}}}],"status":{}}}"#,
                    quote(&markup),
                    quote(&format!("Fixture: rich note on task {uid}"))
                )
            }
            None => r#"{"ops":[],"status":"Fixture: select a task first"}"#.to_string(),
        },
        // The Fixture group's dialog launcher (#1669).
        // With settings other than the defaults applied (#2328), it says them.
        "fixture.font" => match crate::settings::changed() {
            None => r#"{"ops":[],"status":"Fixture: font launcher"}"#.to_string(),
            Some(applied) => format!(
                r#"{{"ops":[],"status":{}}}"#,
                quote(&format!("Fixture: font launcher; settings {applied}"))
            ),
        },
        "fixture.hello" => match (req.get("button").and_then(Json::str), req.get("values")) {
            // Bump (#1610): one op on the first selected task, the dialog
            // kept open.
            (Some("bump"), _) => match first_uid(&req) {
                Some(uid) => format!(
                    r#"{{"ops":[{{"verb":"task.set","args":{{"uid":{uid},"name":"Bumped by fixture"}}}}],"status":{}}}"#,
                    quote(&format!("Fixture: bumped task {uid}"))
                ),
                None => r#"{"ops":[],"status":"Fixture: select a task first"}"#.to_string(),
            },
            (_, None) => {
                r#"{"ops":[],"dialog":"fixture.options","status":"Fixture: asking"}"#.to_string()
            }
            (_, Some(values)) => {
                let n = values.get("n").map_or_else(String::new, number_text);
                format!(
                    r#"{{"ops":[],"status":{}}}"#,
                    quote(&format!("Fixture: hello {n}"))
                )
            }
        },
        "fixture.bold" => {
            // Bold on every selected cell, off when the cursor cell is bold.
            // It also strikes the cell through and gives it a dark
            // diagonal pattern, `solid` when off (#1664).
            let on = !bold(&req);
            let uids: Vec<i64> = req
                .get("selection")
                .and_then(|s| s.get("uids"))
                .map(Json::list)
                .unwrap_or(&[])
                .iter()
                .filter_map(Json::num)
                .map(|n| n as i64)
                .collect();
            let cols: Vec<String> = req
                .get("selection")
                .and_then(|s| s.get("cols"))
                .map(Json::list)
                .unwrap_or(&[])
                .iter()
                .filter_map(Json::str)
                .map(str::to_string)
                .collect();
            if uids.is_empty() || cols.is_empty() {
                r#"{"ops":[],"status":"Fixture: select a cell first"}"#.to_string()
            } else {
                let cells: Vec<String> = uids
                    .iter()
                    .flat_map(|uid| {
                        cols.iter().map(move |col| {
                            format!(
                                r#"{{"uid":{uid},"column":{},"bold":{on},"strikethrough":{on},"pattern":"{}"}}"#,
                                quote(col),
                                if on { "dark-diagonal-left" } else { "solid" }
                            )
                        })
                    })
                    .collect();
                format!(
                    r#"{{"ops":[],"status":"Fixture: bold {}","view":{{"cells":[{}]}}}}"#,
                    if on { "on" } else { "off" },
                    cells.join(",")
                )
            }
        }
        // The Fixture Sheet (#1602): the button pressed sends the command
        // with its id; Apply reports and stays open, Clear closes.
        "fixture.sheet" => match req.get("button").and_then(Json::str) {
            // A committed cell (#1602): a Name cell renames its task at once.
            None if req.get("edit").is_some() => {
                let edit = req.get("edit").unwrap();
                let row = edit.get("row").and_then(Json::num).unwrap_or(0.0) as usize;
                let col = edit.get("col").and_then(Json::num).unwrap_or(0.0) as usize;
                let value = edit.get("value").and_then(Json::str).unwrap_or_default();
                let uid = task_field(&req, "UID")
                    .get(row)
                    .cloned()
                    .unwrap_or_default();
                if col == 1 && !uid.is_empty() {
                    format!(
                        r#"{{"ops":[{{"verb":"task.set","args":{{"uid":{uid},"name":{}}}}}],"status":{}}}"#,
                        quote(value),
                        quote(&format!("Fixture: renamed row {row}"))
                    )
                } else {
                    format!(
                        r#"{{"ops":[],"status":{}}}"#,
                        quote(&format!("Fixture: edited row {row} col {col} to {value}"))
                    )
                }
            }
            None => r#"{"ops":[],"dialog":"fixture.sheet","status":"Fixture: sheet"}"#.to_string(),
            Some("apply") => {
                let values = req.get("values");
                let row = values
                    .and_then(|v| v.get("fixture.rows.selected_row"))
                    .and_then(Json::num)
                    .map_or_else(|| "none".to_string(), |r| (r as i64).to_string());
                format!(
                    r#"{{"ops":[],"status":{}}}"#,
                    quote(&format!(
                        "Fixture: applied {} picked, row {row}",
                        picked_count(values)
                    ))
                )
            }
            Some(_) => r#"{"ops":[],"status":"Fixture: cleared","close":true}"#.to_string(),
        },
        // The percent buttons (#1685) only say which was pressed.
        "fixture.pct0" | "fixture.pct25" | "fixture.pct50" | "fixture.pct75" | "fixture.pct100" => {
            format!(
                r#"{{"ops":[],"status":"Fixture: {}"}}"#,
                id.trim_start_matches("fixture.")
            )
        }
        "fixture.flag" | "fixture.plain" | "fixture.flat" => {
            let on = !switch_on(&req, id);
            let word = match id {
                "fixture.flag" => "flag",
                "fixture.plain" => "plain",
                _ => "flat",
            };
            format!(
                r#"{{"ops":[],"status":"Fixture: {word} {}","view":{{"switches":{{"{id}":{on}}}}}}}"#,
                if on { "on" } else { "off" }
            )
        }
        "fixture.blue" | "fixture.red" => {
            *PALETTE.lock().unwrap_or_else(|e| e.into_inner()) = id.to_string();
            format!(
                r#"{{"ops":[],"status":{},"view":{{"palette":{}}}}}"#,
                quote(&format!("Fixture: palette {id}")),
                quote(id)
            )
        }
        // Task Information's OK with the fixture page's values: the note's
        // length, so a test can see the values arrive.
        "task-information" => {
            let note = req
                .get("values")
                .and_then(|v| v.get("fixture.note"))
                .and_then(Json::str)
                .unwrap_or_default();
            // The richtext's markup, as it arrived (#1557).
            let rich = req
                .get("values")
                .and_then(|v| v.get("fixture.rich"))
                .and_then(Json::str)
                .unwrap_or_default();
            format!(
                r#"{{"ops":[],"status":{}}}"#,
                quote(&format!(
                    "Fixture: note saved ({} chars); rich {rich}",
                    note.chars().count()
                ))
            )
        }
        "fixture.rename" => match first_uid(&req) {
            Some(uid) => {
                // The selection's size shows the host kept the range (#1571).
                let selected = req
                    .get("selection")
                    .and_then(|s| s.get("uids"))
                    .map(|u| u.list().len())
                    .unwrap_or(1);
                let status = if selected > 1 {
                    format!("Fixture: renamed task {uid} of {selected} selected")
                } else {
                    format!("Fixture: renamed task {uid}")
                };
                format!(
                    r#"{{"ops":[{{"verb":"task.set","args":{{"uid":{uid},"name":"Renamed by fixture"}}}}],"status":{}}}"#,
                    quote(&status)
                )
            }
            None => r#"{"ops":[],"status":"Fixture: select a task first"}"#.to_string(),
        },
        _ => {
            return fail(
                UNSUPPORTED_EXTENSION,
                &format!("not a fixture command: {id}"),
            );
        }
    };
    // SAFETY: the ABI's contract.
    unsafe { give(out, reply.into_bytes()) };
    OK
}

/// # Safety
/// The pointers follow the ABI: `input` `len` bytes, `out` a valid buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yppx_ui_overlay(input: *const u8, len: usize, out: *mut YppxBuf) -> i32 {
    // SAFETY: the ABI's contract.
    let req = match unsafe { request(input, len) } {
        Ok(req) => req,
        Err(code) => return code,
    };
    // The bars in view: (x, y, w, h) of the rows that have one.
    let bars: Vec<(f64, f64, f64, f64)> = req
        .get("rows")
        .map(Json::list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|row| {
            let bar = row.get("bar")?;
            if bar.is_null() {
                return None;
            }
            let f = |k: &str| bar.get(k).and_then(Json::num);
            Some((f("x")?, f("y")?, f("w")?, f("h")?))
        })
        .collect();
    let mut shapes = Vec::new();
    if let Some((x, y, _, _)) = bars.first() {
        shapes.push(format!(
            r##"{{"kind":"text","x":{x},"y":{},"text":"fixture","color":"#333333","size":10}}"##,
            y - 4.0
        ));
    }
    if let [(x0, y0, w0, h0), (x1, y1, _, h1), ..] = bars.as_slice() {
        let (xe, yc0) = (x0 + w0, y0 + h0 / 2.0);
        let yc1 = y1 + h1 / 2.0;
        shapes.push(format!(
            r##"{{"kind":"polyline","points":[[{xe},{yc0}],[{},{yc0}],[{},{yc1}]],"color":"#000000","width":1}}"##,
            xe + 6.0,
            xe + 6.0
        ));
        shapes.push(format!(
            r##"{{"kind":"arrow","from":[{},{yc1}],"to":[{x1},{yc1}],"color":"#000000","width":1}}"##,
            xe + 6.0
        ));
    }
    // The selected task's bar, when the request names one and it is shown.
    let selected = req
        .get("selected")
        .map(Json::list)
        .and_then(|l| l.first())
        .and_then(Json::num);
    if let Some(uid) = selected {
        let row = req
            .get("rows")
            .map(Json::list)
            .unwrap_or(&[])
            .iter()
            .find(|row| row.get("uid").and_then(Json::num) == Some(uid));
        if let Some(bar) = row.and_then(|r| r.get("bar")).filter(|b| !b.is_null()) {
            let f = |k: &str| bar.get(k).and_then(Json::num).unwrap_or(0.0);
            // Italic and underlined, so the host's text style keys (#1668)
            // reach the harness end to end.
            shapes.push(format!(
                r##"{{"kind":"text","x":{},"y":{},"text":"selected {}","color":"#333333","size":10,"italic":true,"underline":true}}"##,
                f("x") + f("w") + 6.0,
                f("y"),
                uid as i64
            ));
        }
    }
    // Resource Names right of each bar, as the fixture's own bar text,
    // unless a bar style row of the view writes them itself (#1696).
    let flags = req.get("flags");
    let names_on = flags
        .and_then(|f| f.get("switches"))
        .and_then(|s| s.get("fixture.names"))
        .and_then(Json::bool)
        .unwrap_or(false);
    let row_writes_names = flags
        .and_then(|f| f.get("bars"))
        .map(Json::list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|row| row.get("text"))
        .any(|text| {
            ["left", "right", "top", "bottom", "inside"]
                .iter()
                .any(|pos| text.get(pos).and_then(Json::str) == Some("Resource Names"))
        });
    // The names take the font and the effects of the view's `Bar Text -
    // Right` text style (#1668), only its well-typed values.
    let right = flags
        .and_then(|f| f.get("text_styles"))
        .and_then(|t| t.get("Bar Text - Right"));
    let mut style = String::new();
    if let Some(font) = right.and_then(|r| r.get("font")).and_then(Json::str) {
        style.push_str(&format!(r#","font":{}"#, quote(font)));
    }
    for key in ["bold", "italic", "underline", "strikethrough"] {
        if let Some(on) = right.and_then(|r| r.get(key)).and_then(Json::bool) {
            style.push_str(&format!(r#","{key}":{on}"#));
        }
    }
    if names_on && !row_writes_names {
        for row in req.get("rows").map(Json::list).unwrap_or(&[]) {
            let names = row
                .get("resource_names")
                .and_then(Json::str)
                .unwrap_or_default();
            let Some(bar) = row.get("bar").filter(|b| !b.is_null()) else {
                continue;
            };
            if names.is_empty() {
                continue;
            }
            let f = |k: &str| bar.get(k).and_then(Json::num).unwrap_or(0.0);
            shapes.push(format!(
                r##"{{"kind":"text","x":{},"y":{},"text":{},"color":"#333333","size":10{style}}}"##,
                f("x") + f("w") + 6.0,
                f("y"),
                quote(&format!("names {names}"))
            ));
        }
    }
    let reply = format!(r#"{{"shapes":[{}]}}"#, shapes.join(","));
    // SAFETY: the ABI's contract.
    unsafe { give(out, reply.into_bytes()) };
    OK
}

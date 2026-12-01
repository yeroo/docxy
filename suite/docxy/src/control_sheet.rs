//! Sheet control verbs over live workbook tabs (#2327): terminal xlsxy's
//! names and reply shapes, through the suite's own edit paths. An entry is
//! checked as a typed one is ([`SheetView::checked_entry`], the cell's
//! data-validation rule after it), lands as one undo step (`push_undo_*`;
//! a sheet rename takes none, as the rename bar's takes none), and ends in
//! [`DocTab::sheet_edited`], as the grid's commits do. GPUI-free: the host
//! applies the [`Effect`].
use crate::control::{Effect, Want, resolve_tab};
use crate::*;
use ctlcore::json::Json;
use gridcore::engine::{cell_to_value, eval_formula_at};
use gridcore::formula::Value;
use gridcore::frame::range_stats;
use gridcore::sheet::{Cell, CellValue, cell_name, fmt_general, parse_cell_name, parse_range_name};

/// The most cells one `sheet.read` returns; a larger read says `truncated`.
const READ_CAP: usize = 5000;
/// What `range.set` says of a block that would run past the sheet's edge.
pub(crate) const RANGE_PAST_THE_EDGE: &str =
    "range.set: the block would run past the edge of the sheet (nothing written)";

/// The most matches one `find` returns.
const FIND_CAP: usize = 200;

/// The Sheet verbs, with whether each only reads. `wb.save` is the
/// suite's own `save`/`save-as` ([`crate::control_suite`]).
pub(crate) const SHEET_VERBS: &[(&str, bool)] = &[
    ("wb.path", true),
    ("sheet.list", true),
    ("sheet.read", true),
    ("cell.get", true),
    ("sheet.find", true),
    ("formula.eval", true),
    ("sheet.stats", true),
    ("comment.list", true),
    ("cell.set", false),
    ("range.set", false),
    ("range.clear", false),
    ("sheet.add", false),
    ("sheet.rename", false),
    ("sheet.remove", false),
    ("row.insert", false),
    ("row.delete", false),
    ("col.insert", false),
    ("col.delete", false),
    ("wb.save", false),
];

/// Whether `verb` moves cells or sheets: rows, columns, and the sheets
/// themselves, under whatever names a position (#2327).
pub(crate) fn moves_cells(verb: &str) -> bool {
    matches!(
        verb,
        "row.insert"
            | "row.delete"
            | "col.insert"
            | "col.delete"
            | "sheet.add"
            | "sheet.remove"
            | "sheet.rename"
    )
}

/// Whether `verb` is a Sheet verb that changes the workbook.
pub(crate) fn sheet_writes(verb: &str) -> bool {
    SHEET_VERBS.iter().any(|&(v, read)| v == verb && !read) && verb != "wb.save"
}

/// Run Sheet verb `verb` on the tab its `tab` argument names, else the
/// active one. `None` when `verb` is not a Sheet verb (`wb.save` is the
/// host's).
pub(crate) fn sheet_verb(
    tabs: &mut [DocTab],
    active: usize,
    verb: &str,
    args: &Json,
) -> Option<Result<(Json, Effect), String>> {
    if !SHEET_VERBS.iter().any(|&(v, _)| v == verb) || verb == "wb.save" {
        return None;
    }
    Some((|| {
        let index = resolve_tab(tabs, active, args.get("tab"), Want::Sheet)?;
        let tab = &mut tabs[index];
        if sheet_writes(verb) {
            refuse_sheet_write(tab)?;
        }
        let read = |json: Json| Ok((json, Effect::default()));
        match verb {
            "wb.path" => read(path_info(tab, index)),
            "sheet.list" => read(sheet_list(view(tab))),
            "sheet.read" => read(sheet_read(view(tab), args)?),
            "cell.get" => read(cell_get(view(tab), args)?),
            "sheet.find" => read(find(view(tab), args)?),
            "formula.eval" => read(formula_eval(view(tab), args)?),
            "sheet.stats" => read(sheet_stats(view(tab), args)?),
            "comment.list" => read(comment_list(view(tab))),
            _ => {
                let done = write(view_mut(tab), verb, args)?;
                if !done.changed {
                    return read(done.json);
                }
                tab.sheet_edited();
                Ok((
                    done.json,
                    Effect {
                        repaint: true,
                        activity: true,
                        sheets_moved: done.sheets_moved,
                        edited_tab: Some(index),
                        ..Effect::default()
                    },
                ))
            }
        }
    })())
}

/// Why `tab` takes no edit now, in the words the grid says it with.
pub(crate) fn refuse_sheet_write(tab: &DocTab) -> Result<(), String> {
    if tab.access.protected {
        return Err(open_mode::PROTECTED_STATUS.into());
    }
    if let Some(d) = tab.dialogs.top().filter(|_| tab.dialogs.modal_open()) {
        return Err(format!("a dialog is open: {}", d.title));
    }
    refuse_open_entry(tab)
}

/// Why a workbook waits for the person: a cell entry is open, which a
/// write would throw away and a save or close would commit for them.
pub(crate) fn refuse_open_entry(tab: &DocTab) -> Result<(), String> {
    let Surface::Sheet(v) = &tab.surface else {
        return Ok(());
    };
    if v.editing.is_some() {
        let (s, r, c) = v.edit_origin.unwrap_or((v.active, v.sel.0, v.sel.1));
        let sheet = v.pkg.workbook.sheets.get(s).map_or("", |s| s.name.as_str());
        return Err(format!(
            "a cell entry is open on {sheet}!{}: finish or cancel it first",
            cell_name(r, c)
        ));
    }
    Ok(())
}

fn view(tab: &DocTab) -> &SheetView {
    let Surface::Sheet(v) = &tab.surface else {
        unreachable!("resolve_tab gives a loaded workbook")
    };
    v
}

fn view_mut(tab: &mut DocTab) -> &mut SheetView {
    let Surface::Sheet(v) = &mut tab.surface else {
        unreachable!("resolve_tab gives a loaded workbook")
    };
    v
}

// ---- reads ----------------------------------------------------------------

/// `wb.path`: xlsxy's fields for this tab, with its index and title.
fn path_info(tab: &DocTab, index: usize) -> Json {
    let v = view(tab);
    let wb = &v.pkg.workbook;
    let path = tab
        .path
        .as_ref()
        .map_or(Json::Null, |p| Json::Str(p.display().to_string()));
    Json::obj(vec![
        ("path", path),
        ("modified", Json::Bool(tab.dirty)),
        ("read_only", Json::Bool(tab.access.read_only)),
        ("protected", Json::Bool(tab.access.protected)),
        ("sheets", Json::Num(wb.sheets.len() as f64)),
        ("active", Json::Num(v.active as f64)),
        (
            "active_name",
            Json::Str(
                wb.sheets
                    .get(v.active)
                    .map_or(String::new(), |s| s.name.clone()),
            ),
        ),
        ("tab", Json::Num(index as f64)),
        ("title", Json::Str(tab.title.to_string())),
    ])
}

fn sheet_list(v: &SheetView) -> Json {
    let sheets = v
        .pkg
        .workbook
        .sheets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (rows, cols) = s.used_size();
            Json::obj(vec![
                ("index", Json::Num(i as f64)),
                ("name", Json::Str(s.name.clone())),
                ("rows", Json::Num(rows as f64)),
                ("cols", Json::Num(cols as f64)),
            ])
        })
        .collect();
    Json::obj(vec![
        ("active", Json::Num(v.active as f64)),
        ("sheets", Json::Arr(sheets)),
    ])
}

fn sheet_read(v: &SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let s = &v.pkg.workbook.sheets[si];
    let (used_r, used_c) = s.used_size();
    let (r1, c1, r2, c2) = match args.get_str("range") {
        Some(rg) => parse_range(rg)?,
        None => (0, 0, used_r.saturating_sub(1), used_c.saturating_sub(1)),
    };
    let mut cells = Vec::new();
    let mut truncated = false;
    for (&(r, c), cell) in s.cells.range((r1, 0)..=(r2, u32::MAX)) {
        if c < c1 || c > c2 || cell.is_blank() {
            continue;
        }
        if cells.len() >= READ_CAP {
            truncated = true;
            break;
        }
        cells.push(cell_json(r, c, cell));
    }
    Ok(Json::obj(vec![
        ("sheet", Json::Num(si as f64)),
        ("name", Json::Str(s.name.clone())),
        ("rows", Json::Num(used_r as f64)),
        ("cols", Json::Num(used_c as f64)),
        ("cells", Json::Arr(cells)),
        ("truncated", Json::Bool(truncated)),
    ]))
}

fn cell_get(v: &SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let (r, c) = ref_arg(args)?;
    Ok(match v.pkg.workbook.sheets[si].cell(r, c) {
        Some(cell) => cell_json(r, c, cell),
        None => Json::obj(vec![
            ("ref", Json::Str(cell_name(r, c))),
            ("row", Json::Num(r as f64)),
            ("col", Json::Num(c as f64)),
            ("value", Json::Null),
            ("text", Json::Str(String::new())),
        ]),
    })
}

/// `sheet.find`: xlsxy's `find` under its own name, as bare `find` stays
/// Project's (yppxy's bridge and the `project_find` tool ask it of a
/// Project and must never get cells back).
fn find(v: &SheetView, args: &Json) -> Result<Json, String> {
    let query = args.get_str("query").ok_or("sheet.find needs a 'query'")?;
    if query.is_empty() {
        return Err("empty query".into());
    }
    let needle = query.to_lowercase();
    let only = match args.get("sheet") {
        Some(_) => Some(sheet_arg(v, args)?),
        None => None,
    };
    let mut matches = Vec::new();
    'outer: for (si, s) in v.pkg.workbook.sheets.iter().enumerate() {
        if only.is_some_and(|o| o != si) {
            continue;
        }
        for (&(r, c), cell) in &s.cells {
            let text_hit = value_text(&cell.value).to_lowercase().contains(&needle);
            let formula_hit = cell
                .formula
                .as_deref()
                .is_some_and(|f| f.to_lowercase().contains(&needle));
            if text_hit || formula_hit {
                if matches.len() >= FIND_CAP {
                    break 'outer;
                }
                let mut m = cell_json(r, c, cell);
                if let Json::Obj(pairs) = &mut m {
                    pairs.insert(0, ("sheet".to_string(), Json::Num(si as f64)));
                    pairs.insert(1, ("sheet_name".to_string(), Json::Str(s.name.clone())));
                }
                matches.push(m);
            }
        }
    }
    Ok(Json::obj(vec![
        ("query", Json::Str(query.to_string())),
        ("count", Json::Num(matches.len() as f64)),
        ("matches", Json::Arr(matches)),
    ]))
}

/// A formula evaluated against the live workbook at `ref` (A1 by
/// default), written nowhere.
fn formula_eval(v: &SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let formula = args
        .get_str("formula")
        .ok_or("formula.eval needs a 'formula'")?;
    let body = formula.strip_prefix('=').unwrap_or(formula);
    let (r, c) = match args.get_str("ref") {
        Some(rf) => parse_cell_name(rf.trim()).ok_or_else(|| format!("bad cell ref '{rf}'"))?,
        None => (0, 0),
    };
    let value = eval_formula_at(&v.pkg.workbook, si, r, c, body);
    Ok(Json::obj(vec![
        ("value", formula_value_json(&value)),
        ("text", Json::Str(formula_value_text(&value))),
    ]))
}

/// Sum, count, numeric count, average, min and max over `range`.
fn sheet_stats(v: &SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let rg = args.get_str("range").ok_or("sheet.stats needs a 'range'")?;
    let (r1, c1, r2, c2) = parse_range(rg)?;
    let s = &v.pkg.workbook.sheets[si];
    // The cells there are, not every address of the range: `range_stats`
    // skips the empty ones, and a whole-sheet range has 1.7e10 of them.
    let values: Vec<Value> = s
        .cells
        .range((r1, 0)..=(r2, u32::MAX))
        .filter(|((_, c), _)| (c1..=c2).contains(c))
        .map(|(_, cell)| cell_to_value(&cell.value))
        .collect();
    let st = range_stats(&values);
    Ok(Json::obj(vec![
        ("sum", Json::Num(st.sum)),
        ("count", Json::Num(st.count as f64)),
        ("countNums", Json::Num(st.count_nums as f64)),
        ("average", Json::Num(st.average)),
        ("min", Json::Num(st.min)),
        ("max", Json::Num(st.max)),
    ]))
}

/// Every comment of the workbook, by sheet, then row, then column.
fn comment_list(v: &SheetView) -> Json {
    let comments = v
        .pkg
        .comments()
        .iter()
        .map(|c| {
            Json::obj(vec![
                ("sheet", Json::Num(c.sheet as f64)),
                ("ref", Json::Str(cell_name(c.row, c.col))),
                ("author", Json::Str(c.author.clone())),
                ("text", Json::Str(c.text.clone())),
            ])
        })
        .collect();
    Json::obj(vec![("comments", Json::Arr(comments))])
}

// ---- writes ---------------------------------------------------------------

/// What a write did.
struct Written {
    json: Json,
    /// Something changed: the tab turns dirty (and, but for a sheet
    /// rename, an undo step was taken).
    changed: bool,
    /// The sheets were added to, removed or renumbered: the grid state
    /// the view kept beside them goes, as the sheet tabs' own commands
    /// drop it.
    sheets_moved: bool,
}

fn written(json: Json, changed: bool) -> Written {
    Written {
        json,
        changed,
        sheets_moved: false,
    }
}

/// The count `key` of a write's reply: nothing changed when it is 0.
fn counted(json: Json, key: &str) -> Written {
    let changed = json.get(key).and_then(Json::as_usize) != Some(0);
    written(json, changed)
}

fn write(v: &mut SheetView, verb: &str, args: &Json) -> Result<Written, String> {
    match verb {
        "cell.set" => cell_set(v, args).map(|j| written(j, true)),
        "range.set" => range_set(v, args).map(|j| counted(j, "set")),
        "range.clear" => range_clear(v, args).map(|j| counted(j, "cleared")),
        "sheet.add" => {
            let requested = args.get_str("name").unwrap_or("Sheet");
            if let Some(why) = gridcore::sheet::sheet_name_error(requested) {
                return Err(format!("sheet.add: {why}"));
            }
            let name = v.pkg.workbook.free_sheet_name(requested);
            // As the sheet tabs' +: one undo step, and the new sheet in view.
            let idx = v.add_sheet(&name);
            Ok(Written {
                json: Json::obj(vec![
                    ("sheet", Json::Num(idx as f64)),
                    ("name", Json::Str(name)),
                ]),
                changed: true,
                sheets_moved: true,
            })
        }
        "sheet.rename" => {
            let si = sheet_arg_required(v, args)?;
            let name = args.get_str("name").ok_or("sheet.rename needs a 'name'")?;
            if let Some(why) = gridcore::sheet::sheet_name_error(name.trim()) {
                return Err(format!("sheet.rename: {why}"));
            }
            // The same name (as the rename bar compares it) changes nothing.
            if v.pkg.workbook.sheets[si].name.trim() == name.trim() {
                let json = Json::obj(vec![("name", Json::Str(name.trim().into()))]);
                return Ok(written(json, false));
            }
            if !rename_sheet(v, si, name) {
                return Err(format!(
                    "sheet.rename: a sheet is already named '{}'",
                    name.trim()
                ));
            }
            Ok(written(
                Json::obj(vec![("name", Json::Str(name.trim().into()))]),
                true,
            ))
        }
        "sheet.remove" => {
            let si = sheet_arg_required(v, args)?;
            if !v.delete_sheet(si) {
                return Err("cannot remove the last sheet".into());
            }
            // Every delete renumbers the sheets after it, whichever is in
            // view, as the sheet tab's × does.
            Ok(Written {
                json: Json::obj(vec![
                    ("removed", Json::Num(si as f64)),
                    ("sheets", Json::Num(v.pkg.workbook.sheets.len() as f64)),
                    ("active", Json::Num(v.active as f64)),
                ]),
                changed: true,
                sheets_moved: true,
            })
        }
        "row.insert" | "row.delete" | "col.insert" | "col.delete" => {
            structural(v, verb, args).map(|j| written(j, true))
        }
        other => Err(format!("unknown verb '{other}'")),
    }
}

/// The entry context control's writes read text under: the workbook's and
/// the clock's, without typing's fixed decimal places (a `5` stays 5).
fn entry_ctx(v: &SheetView) -> gridcore::entry::EntryCtx {
    gridcore::entry::entry_ctx(&v.pkg.workbook, v.engine.clock)
}

/// `text` checked for `origin` as a typed entry is, data validation
/// included: the cell it writes, or why it is refused.
fn checked(v: &mut SheetView, origin: (usize, u32, u32), text: &str) -> Result<Cell, String> {
    let (_, r, c) = origin;
    let at = cell_name(r, c);
    let ctx = entry_ctx(v);
    let cell = v
        .checked_entry(origin, text, &ctx)
        .map_err(|e| format!("{at}: {e}"))?
        .ok_or_else(|| format!("{at}: this entry cannot be written"))?;
    if let Some(violation) = v.dv_refusal(origin, &cell) {
        let title = if violation.title.is_empty() {
            String::new()
        } else {
            format!("{}: ", violation.title)
        };
        return Err(format!("{at}: {title}{}", violation.message));
    }
    Ok(cell)
}

fn cell_set(v: &mut SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let (r, c) = ref_arg(args)?;
    let text = args.get_str("text").ok_or("cell.set needs 'text'")?;
    let cell = checked(v, (si, r, c), text).map_err(|e| format!("cell.set: {e}"))?;
    // The grid's commit: one undo step that selects the cell, then the
    // tables beside it may grow, a step of their own (#682).
    v.push_undo_at(si, (r, c, r, c), SheetStep::typing(text, (r, c)));
    v.engine.set_cell(&mut v.pkg.workbook, (si, r, c), cell);
    v.table_autocorrect(si, (r, c));
    Ok(match v.pkg.workbook.sheets[si].cell(r, c) {
        Some(cell) => cell_json(r, c, cell),
        None => Json::obj(vec![("ref", Json::Str(cell_name(r, c)))]),
    })
}

/// A block of entries from `start`, each checked as `cell.set` checks it
/// before any is written, then written as one undo step.
fn range_set(v: &mut SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let start = args.get_str("start").ok_or("range.set needs a 'start'")?;
    let (r0, c0) =
        parse_cell_name(start.trim()).ok_or_else(|| format!("bad cell ref '{start}'"))?;
    let rows = args
        .get("rows")
        .and_then(Json::as_array)
        .ok_or("range.set needs a 'rows' array")?;
    // A block that would run past the sheet's last row or column is
    // refused whole, as a paste that would is: Excel refuses a file with
    // a cell there.
    let widest = rows
        .iter()
        .map(|r| r.as_array().map_or(0, <[Json]>::len))
        .max()
        .unwrap_or(0);
    let past = |start: u32, n: usize, max: u32| u64::from(start) + n as u64 > u64::from(max);
    if past(r0, rows.len(), gridcore::sheet::MAX_ROWS)
        || past(c0, widest, gridcore::sheet::MAX_COLS)
    {
        return Err(RANGE_PAST_THE_EDGE.into());
    }
    let mut changes = Vec::new();
    let (mut r1, mut c1) = (r0, c0);
    for (i, row) in rows.iter().enumerate() {
        let row = row
            .as_array()
            .ok_or("range.set: each row must be an array of strings")?;
        for (j, value) in row.iter().enumerate() {
            let text = value
                .as_str()
                .ok_or("range.set: each cell must be a string")?;
            let (r, c) = (r0 + i as u32, c0 + j as u32);
            let cell = checked(v, (si, r, c), text).map_err(|e| format!("range.set: {e}"))?;
            changes.push((r, c, cell));
            (r1, c1) = (r1.max(r), c1.max(c));
        }
    }
    if changes.is_empty() {
        return Ok(Json::obj(vec![("set", Json::Num(0.))]));
    }
    // A block that changes part of an array is refused whole, as a paste is.
    if v.engine.refuses(&v.pkg.workbook, si, &changes) {
        return Err(format!("range.set: {}", gridcore::engine::PART_OF_ARRAY));
    }
    let n = changes.len();
    v.push_undo_at(si, (r0, c0, r1, c1), SheetStep::Named("Paste"));
    v.engine
        .set_cells_prechecked(&mut v.pkg.workbook, si, changes);
    Ok(Json::obj(vec![("set", Json::Num(n as f64))]))
}

/// Delete over `range`, as the grid's: every value and formula goes, each
/// cell's style stays; every cell must be unlocked on a protected sheet.
fn range_clear(v: &mut SheetView, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let rg = args.get_str("range").ok_or("range.clear needs a 'range'")?;
    let area = parse_range(rg)?;
    if v.areas_locked(si, &[area]) {
        return Err(format!(
            "range.clear: {}",
            crate::sheet_goto::SHEET_PROTECTED
        ));
    }
    let changes: Vec<_> = gridcore::edit::cells_in_areas(&v.pkg.workbook.sheets[si], &[area])
        .into_iter()
        .filter(|(_, cell)| !cell.is_blank())
        .map(|((r, c), cell)| (r, c, cell.blank_like()))
        .collect();
    if v.engine.refuses(&v.pkg.workbook, si, &changes) {
        return Err(format!("range.clear: {}", gridcore::engine::PART_OF_ARRAY));
    }
    let cleared = changes.len();
    if cleared > 0 {
        v.push_undo_at(si, area, SheetStep::Named("Clear"));
        v.engine
            .set_cells_prechecked(&mut v.pkg.workbook, si, changes);
    }
    Ok(Json::obj(vec![("cleared", Json::Num(cleared as f64))]))
}

/// `row.*` / `col.*`: the ribbon's Insert and Delete Sheet Rows or Columns
/// on `count` (1) of them from `at`, refused as they are (#1175).
fn structural(v: &mut SheetView, verb: &str, args: &Json) -> Result<Json, String> {
    let si = sheet_arg(v, args)?;
    let at = args
        .get_usize("at")
        .ok_or_else(|| format!("{verb} needs an 'at'"))?;
    let count = args.get_usize("count").unwrap_or(1);
    if count == 0 {
        return Err(format!("{verb}: 'count' must be at least 1"));
    }
    let rows = verb.starts_with("row.");
    let limit = if rows {
        gridcore::sheet::MAX_ROWS
    } else {
        gridcore::sheet::MAX_COLS
    } as usize;
    if at >= limit || at + count > limit {
        return Err(format!(
            "{verb}: past the sheet's last {}",
            if rows { "row" } else { "column" }
        ));
    }
    let (first, last) = (at as u32, (at + count - 1) as u32);
    let (range, op) = match verb {
        "row.insert" => ((first, 0, last, 0), StructOp::InsertRow),
        "row.delete" => ((first, 0, last, 0), StructOp::DeleteRow),
        "col.insert" => ((0, first, 0, last), StructOp::InsertCol),
        _ => ((0, first, 0, last), StructOp::DeleteCol),
    };
    v.entry_error = None;
    if !v.structural_edit_at(si, range, op) {
        let why = v.entry_error.take().unwrap_or_default();
        return Err(format!("{verb}: {why}"));
    }
    let key = if verb.ends_with("insert") {
        "inserted"
    } else {
        "deleted"
    };
    Ok(Json::obj(vec![(key, Json::Num(count as f64))]))
}

/// Rename sheet `si` as the sheet tab's rename does
/// ([`crate::close::commit_rename_buffer`]'s rename): formulas and charts
/// follow. False when another sheet has the name.
fn rename_sheet(v: &mut SheetView, si: usize, name: &str) -> bool {
    v.rename_sheet(si, name)
}

// ---- arguments and JSON -----------------------------------------------------

fn sheet_arg(v: &SheetView, args: &Json) -> Result<usize, String> {
    let wb = &v.pkg.workbook;
    match args.get("sheet") {
        None | Some(Json::Null) => Ok(v.active.min(wb.sheets.len().saturating_sub(1))),
        Some(Json::Num(_)) => {
            let i = args.get_usize("sheet").ok_or("bad sheet index")?;
            if i < wb.sheets.len() {
                Ok(i)
            } else {
                Err(format!(
                    "sheet {i} out of bounds ({} sheets)",
                    wb.sheets.len()
                ))
            }
        }
        Some(Json::Str(name)) => wb
            .sheets
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("no sheet named '{name}'")),
        Some(_) => Err("'sheet' must be an index or a name".into()),
    }
}

/// [`sheet_arg`] for the verbs that must not default to the active sheet.
fn sheet_arg_required(v: &SheetView, args: &Json) -> Result<usize, String> {
    if matches!(args.get("sheet"), None | Some(Json::Null)) {
        return Err("needs a 'sheet' (index or name)".into());
    }
    sheet_arg(v, args)
}

fn ref_arg(args: &Json) -> Result<(u32, u32), String> {
    let r = args
        .get_str("ref")
        .ok_or("needs a cell 'ref' like \"B4\"")?;
    parse_cell_name(r.trim()).ok_or_else(|| format!("bad cell ref '{r}'"))
}

/// `"A1:C10"` or `"B4"` as (r1, c1, r2, c2), normalized.
fn parse_range(s: &str) -> Result<(u32, u32, u32, u32), String> {
    let t = s.trim();
    if let Some((r1, c1, r2, c2)) = parse_range_name(t) {
        return Ok((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)));
    }
    if let Some((r, c)) = parse_cell_name(t) {
        return Ok((r, c, r, c));
    }
    Err(format!("bad range '{s}' (use A1 or A1:C10)"))
}

/// One cell: `ref`, coordinates, the typed `value`, the formula (with
/// `=`) and `text`, the general-format display.
fn cell_json(row: u32, col: u32, cell: &Cell) -> Json {
    let mut fields = vec![
        ("ref", Json::Str(cell_name(row, col))),
        ("row", Json::Num(row as f64)),
        ("col", Json::Num(col as f64)),
        ("value", value_json(&cell.value)),
        ("text", Json::Str(value_text(&cell.value))),
    ];
    if let Some(f) = &cell.formula {
        fields.push(("formula", Json::Str(format!("={f}"))));
    }
    Json::obj(fields)
}

fn value_json(v: &CellValue) -> Json {
    match v {
        CellValue::Empty => Json::Null,
        CellValue::Number(n) => Json::Num(*n),
        CellValue::Text(s) => Json::Str(s.clone()),
        CellValue::Bool(b) => Json::Bool(*b),
        CellValue::Error(e) => Json::Str(e.clone()),
    }
}

fn value_text(v: &CellValue) -> String {
    match v {
        CellValue::Empty => String::new(),
        CellValue::Number(n) => fmt_general(*n),
        CellValue::Text(s) => s.clone(),
        CellValue::Bool(true) => "TRUE".to_string(),
        CellValue::Bool(false) => "FALSE".to_string(),
        CellValue::Error(e) => e.clone(),
    }
}

fn formula_value_json(v: &Value) -> Json {
    match v {
        Value::Empty => Json::Null,
        Value::Num(n) => Json::Num(*n),
        Value::Str(s) => Json::Str(s.clone()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Err(e) => Json::Str(e.code().to_string()),
    }
}

fn formula_value_text(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Num(n) => fmt_general(*n),
        Value::Str(s) => s.clone(),
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Err(e) => e.code().to_string(),
    }
}

#[cfg(test)]
#[path = "control_sheet_tests.rs"]
mod tests;

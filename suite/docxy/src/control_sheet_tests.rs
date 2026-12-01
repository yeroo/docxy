//! Sheet control verbs on demo tabs (#2327), without a window.
use super::*;
use core::prelude::v1::test;

fn args(text: &str) -> Json {
    Json::parse(text).unwrap()
}

/// A workbook tab, clean, A1 = 5 and A2 = 7.
fn sheet() -> DocTab {
    let mut tab = blank_docx_tab("Book1.xlsx");
    tab.kind = Kind::Xlsx;
    tab.surface = new_sheet_surface();
    let mut tabs = vec![tab];
    call(
        &mut tabs,
        "range.set",
        r#"{"start":"A1","rows":[["5"],["7"]]}"#,
    )
    .unwrap();
    let mut tab = tabs.remove(0);
    tab.dirty = false;
    view_mut(&mut tab).undo.clear();
    tab
}

fn call(tabs: &mut [DocTab], verb: &str, a: &str) -> Result<(Json, Effect), String> {
    sheet_verb(tabs, 0, verb, &args(a)).expect("a Sheet verb")
}

fn text(tab: &DocTab, r: u32, c: u32) -> String {
    view(tab).cell_text(r, c)
}

/// The grid's Ctrl+Z on a workbook tab.
fn ui_undo(tab: &mut DocTab) {
    if view_mut(tab).undo_step() {
        tab.sheet_edited();
    }
}

#[test]
fn reads_answer_terminal_xlsxys_shapes() {
    let mut tabs = vec![sheet()];
    let (cell, effect) = call(&mut tabs, "cell.get", r#"{"ref":"A2"}"#).unwrap();
    assert_eq!(effect, Effect::default());
    assert_eq!(cell.get("value").and_then(Json::as_f64), Some(7.));
    let (read, _) = call(&mut tabs, "sheet.read", "{}").unwrap();
    assert_eq!(
        read.get("cells")
            .and_then(Json::as_array)
            .map(<[Json]>::len),
        Some(2)
    );
    let (stats, _) = call(&mut tabs, "sheet.stats", r#"{"range":"A1:A2"}"#).unwrap();
    assert_eq!(stats.get("sum").and_then(Json::as_f64), Some(12.));
    let (eval, _) = call(&mut tabs, "formula.eval", r#"{"formula":"=A1*A2"}"#).unwrap();
    assert_eq!(eval.get("value").and_then(Json::as_f64), Some(35.));
    let (found, _) = call(&mut tabs, "sheet.find", r#"{"query":"7"}"#).unwrap();
    assert_eq!(found.get("count").and_then(Json::as_usize), Some(1));
    let (list, _) = call(&mut tabs, "sheet.list", "{}").unwrap();
    assert_eq!(
        list.get("sheets")
            .and_then(Json::as_array)
            .map(<[Json]>::len),
        Some(1)
    );
    let (path, _) = call(&mut tabs, "wb.path", "{}").unwrap();
    assert_eq!(path.get("tab").and_then(Json::as_usize), Some(0));
    call(&mut tabs, "comment.list", "{}").unwrap();
    assert!(!tabs[0].dirty);
}

/// A write is one `push_undo*` step: it dirties the tab, bumps the edit
/// generation and repaints, and the grid's Undo gives the original back.
#[test]
fn every_write_is_one_undo_step_through_the_grids_undo() {
    let writes = [
        ("cell.set", r#"{"ref":"B1","text":"=A1+A2"}"#),
        (
            "range.set",
            r#"{"start":"C1","rows":[["a","b"],["c","d"]]}"#,
        ),
        ("range.clear", r#"{"range":"A1:A2"}"#),
        ("sheet.add", r#"{"name":"Data"}"#),
        ("sheet.remove", r#"{"sheet":0}"#),
        ("row.insert", r#"{"at":0,"count":2}"#),
        ("row.delete", r#"{"at":0}"#),
        ("col.insert", r#"{"at":0}"#),
        ("col.delete", r#"{"at":0}"#),
    ];
    for (verb, a) in writes {
        let mut tabs = vec![sheet()];
        if verb == "sheet.remove" {
            call(&mut tabs, "sheet.add", "{}").unwrap();
            view_mut(&mut tabs[0]).undo.clear();
            tabs[0].dirty = false;
        }
        let before = view(&tabs[0]).pkg.workbook.clone();
        let generation = crate::edit_generation();
        let (_, effect) = call(&mut tabs, verb, a).unwrap_or_else(|e| panic!("{verb}: {e}"));
        assert!(effect.repaint && effect.activity, "{verb}");
        assert!(tabs[0].dirty, "{verb} dirties the tab");
        assert!(
            crate::edit_generation() > generation,
            "{verb} bumps the generation"
        );
        assert_eq!(view(&tabs[0]).undo.len(), 1, "{verb} is one undo step");
        ui_undo(&mut tabs[0]);
        let after = &view(&tabs[0]).pkg.workbook;
        assert_eq!(after.sheets.len(), before.sheets.len(), "{verb}");
        for (a, b) in after.sheets.iter().zip(&before.sheets) {
            assert_eq!(a.name, b.name, "{verb}");
            assert_eq!(a.cells, b.cells, "{verb} undone");
        }
    }
}

#[test]
fn cell_set_types_as_the_grid_types_and_recalculates() {
    let mut tabs = vec![sheet()];
    let (reply, _) = call(&mut tabs, "cell.set", r#"{"ref":"B1","text":"=A1+A2"}"#).unwrap();
    assert_eq!(reply.get_str("formula"), Some("=A1+A2"));
    assert_eq!(text(&tabs[0], 0, 1), "12");
    call(&mut tabs, "cell.set", r#"{"ref":"A1","text":"10"}"#).unwrap();
    assert_eq!(text(&tabs[0], 0, 1), "17", "the dependent recalculated");
    let e = call(&mut tabs, "cell.set", r#"{"ref":"C1","text":"=SUM(A1"}"#).unwrap_err();
    assert!(e.starts_with("cell.set: C1: formula error"), "{e}");
}

#[test]
fn a_protected_sheet_refuses_locked_cells_and_takes_unlocked_ones() {
    let mut tabs = vec![sheet()];
    let v = view_mut(&mut tabs[0]);
    v.pkg.workbook.sheets[0].set_protected(true);
    let e = call(&mut tabs, "cell.set", r#"{"ref":"A1","text":"1"}"#).unwrap_err();
    assert!(e.contains(crate::sheet_goto::SHEET_PROTECTED), "{e}");
    let e = call(&mut tabs, "range.clear", r#"{"range":"A1:A2"}"#).unwrap_err();
    assert!(e.contains(crate::sheet_goto::SHEET_PROTECTED), "{e}");
    let e = call(&mut tabs, "row.insert", r#"{"at":0}"#).unwrap_err();
    assert!(e.contains("protected"), "{e}");
    assert_eq!(text(&tabs[0], 0, 0), "5");
    assert!(!tabs[0].dirty);
}

#[test]
fn protected_view_and_an_open_entry_refuse_every_write() {
    let mut tabs = vec![sheet()];
    tabs[0].access.protected = true;
    let e = call(&mut tabs, "cell.set", r#"{"ref":"A1","text":"1"}"#).unwrap_err();
    assert_eq!(e, open_mode::PROTECTED_STATUS);
    call(&mut tabs, "cell.get", r#"{"ref":"A1"}"#).unwrap();
    tabs[0].access.protected = false;
    let v = view_mut(&mut tabs[0]);
    v.editing = Some("half".into());
    v.edit_origin = Some((0, 2, 3));
    let e = call(&mut tabs, "range.set", r#"{"start":"A1","rows":[["1"]]}"#).unwrap_err();
    assert_eq!(
        e,
        "a cell entry is open on Sheet1!D3: finish or cancel it first"
    );
    assert_eq!(
        view(&tabs[0]).editing.as_deref(),
        Some("half"),
        "the typing is kept"
    );
}

#[test]
fn a_data_validation_rule_refuses_the_entry_with_its_message() {
    let mut tabs = vec![sheet()];
    let dv = gridcore::sheet::DataValidation {
        ranges: vec![(0, 2, 9, 2)],
        kind: "whole".into(),
        operator: "between".into(),
        formula1: "1".into(),
        formula2: "9".into(),
        show_error: true,
        error_title: "Digits".into(),
        error: "One digit only".into(),
        ..Default::default()
    };
    view_mut(&mut tabs[0]).pkg.workbook.sheets[0]
        .validations
        .push(dv);
    let e = call(&mut tabs, "cell.set", r#"{"ref":"C1","text":"42"}"#).unwrap_err();
    assert_eq!(e, "cell.set: C1: Digits: One digit only");
    call(&mut tabs, "cell.set", r#"{"ref":"C1","text":"4"}"#).unwrap();
}

#[test]
fn an_insert_that_pushes_data_off_the_sheet_is_refused() {
    let mut tabs = vec![sheet()];
    let last = gridcore::sheet::MAX_ROWS - 1;
    call(
        &mut tabs,
        "cell.set",
        &format!(r#"{{"ref":"A{}","text":"edge"}}"#, last + 1),
    )
    .unwrap();
    let e = call(&mut tabs, "row.insert", r#"{"at":0}"#).unwrap_err();
    assert_eq!(
        e,
        format!("row.insert: {}", gridcore::edit::SHIFT_OFF_SHEET)
    );
}

#[test]
fn a_verb_aimed_at_another_kind_of_tab_names_the_kind() {
    let mut tabs = vec![blank_docx_tab("Doc.docx"), sheet()];
    let e = call(&mut tabs, "cell.get", r#"{"ref":"A1"}"#).unwrap_err();
    assert_eq!(e, "the active tab is not a workbook");
    let (cell, _) = call(&mut tabs, "cell.get", r#"{"ref":"A1","tab":1}"#).unwrap();
    assert_eq!(cell.get("value").and_then(Json::as_f64), Some(5.));
}

/// Bare `find` is Project's: a workbook never answers it, so yppxy's
/// bridge and `project_find` never get cells back.
#[test]
fn bare_find_is_not_a_sheet_verb() {
    let mut tabs = vec![sheet()];
    assert!(sheet_verb(&mut tabs, 0, "find", &args(r#"{"query":"7"}"#)).is_none());
}

#[test]
fn a_block_past_the_last_row_or_column_is_refused_whole() {
    let mut tabs = vec![sheet()];
    let last_row = gridcore::sheet::MAX_ROWS;
    for a in [
        format!(r#"{{"start":"A{last_row}","rows":[["a"],["b"]]}}"#),
        r#"{"start":"XFD1","rows":[["a","b"]]}"#.to_string(),
        r#"{"start":"XFC1","rows":[["a"],["b","c","d"]]}"#.to_string(),
    ] {
        let e = call(&mut tabs, "range.set", &a).unwrap_err();
        assert_eq!(e, RANGE_PAST_THE_EDGE, "{a}");
    }
    assert!(!tabs[0].dirty);
    assert!(view(&tabs[0]).undo.is_empty(), "nothing was written");
    // Up to the edge is fine.
    call(
        &mut tabs,
        "range.set",
        &format!(r#"{{"start":"XFD{}","rows":[["x"],["y"]]}}"#, last_row - 1),
    )
    .unwrap();
    assert_eq!(
        text(&tabs[0], last_row - 1, gridcore::sheet::MAX_COLS - 1),
        "y"
    );
}

/// Every sheet.add and sheet.remove moves the sheets the grid state names,
/// and drops it only when the tab is the one in front.
#[test]
fn moving_sheets_drops_the_grid_state_of_the_tab_in_front_only() {
    let mut tabs = vec![blank_docx_tab("Doc.docx"), sheet()];
    let (_, effect) = sheet_verb(&mut tabs, 0, "sheet.add", &args(r#"{"tab":1}"#))
        .unwrap()
        .unwrap();
    assert!(effect.sheets_moved);
    assert_eq!(effect.edited_tab, Some(1));
    assert!(!effect.drops_grid_state(0), "a background workbook");
    assert!(effect.drops_grid_state(1));
    // Removing a sheet that is not in view renumbers the others all the same.
    let mut tabs = vec![sheet()];
    call(&mut tabs, "sheet.add", "{}").unwrap();
    view_mut(&mut tabs[0]).active = 1;
    let (_, effect) = call(&mut tabs, "sheet.remove", r#"{"sheet":0}"#).unwrap();
    assert!(effect.drops_grid_state(0));
    let (_, effect) = call(&mut tabs, "cell.set", r#"{"ref":"A1","text":"1"}"#).unwrap();
    assert!(!effect.drops_grid_state(0), "an entry moves no sheet");
}

#[test]
fn stats_over_the_whole_sheet_read_only_the_cells_there() {
    let mut tabs = vec![sheet()];
    let started = std::time::Instant::now();
    let (stats, _) = call(&mut tabs, "sheet.stats", r#"{"range":"A1:XFD1048576"}"#).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(stats.get("sum").and_then(Json::as_f64), Some(12.));
    assert_eq!(stats.get("count").and_then(Json::as_usize), Some(2));
}

#[test]
fn a_write_that_changes_nothing_leaves_the_tab_clean() {
    let mut tabs = vec![sheet()];
    for (verb, a) in [
        ("range.clear", r#"{"range":"D1:E9"}"#),
        ("range.set", r#"{"start":"D1","rows":[]}"#),
        ("sheet.rename", r#"{"sheet":0,"name":"Sheet1"}"#),
    ] {
        let (_, effect) = call(&mut tabs, verb, a).unwrap_or_else(|e| panic!("{verb}: {e}"));
        assert_eq!(effect, Effect::default(), "{verb}");
        assert!(!tabs[0].dirty, "{verb}");
        assert!(view(&tabs[0]).undo.is_empty(), "{verb}");
    }
}

#[test]
fn a_modal_dialog_on_the_tab_refuses_writes() {
    let mut tabs = vec![sheet()];
    let d = crate::reopen_dialog(std::path::Path::new("/tmp/Book1.xlsx"), OpenMode::Normal);
    let title = d.title.clone();
    tabs[0].dialogs.push(d);
    let e = call(&mut tabs, "cell.set", r#"{"ref":"A1","text":"1"}"#).unwrap_err();
    assert_eq!(e, format!("a dialog is open: {title}"));
    call(&mut tabs, "cell.get", r#"{"ref":"A1"}"#).unwrap();
}

use super::*;
use core::prelude::v1::test;
use projcore::LinkType;
use projcore::editor::ResourceRef;
use std::sync::atomic::{AtomicUsize, Ordering};

fn args(text: &str) -> Json {
    Json::parse(text).unwrap()
}
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../uiharness/fixtures/gantt-indent.xml")
}
fn tab() -> DocTab {
    project_tab_from_path(&fixture())
}
fn view(t: &DocTab) -> &ProjectView {
    let Surface::Project(v) = &t.surface else {
        panic!("Project expected")
    };
    v
}
fn vm(t: &mut DocTab) -> &mut ProjectView {
    let Surface::Project(v) = &mut t.surface else {
        panic!("Project expected")
    };
    v
}
fn word() -> DocTab {
    sample_doc().into_tab(Kind::Docx, "Word.docx".into(), None, false)
}

#[test]
fn cell_state_is_reported_and_only_successful_agent_changes_cancel_it() {
    let mut tabs = vec![tab()];
    vm(&mut tabs[0]).col = COL_NAME;
    vm(&mut tabs[0]).open_cell(Some("Pending")).unwrap();
    let (info, _) = call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
    assert_eq!(info.get_str("cell"), Some("Name"));
    assert_eq!(info.get_str("cell_edit"), Some("Pending"));
    assert!(call(&mut tabs, 0, "task.del", args(r#"{"uid":999}"#)).is_err());
    assert_eq!(view(&tabs[0]).cell.as_ref().unwrap().buf, "Pending");
    call(
        &mut tabs,
        0,
        "task.set",
        args(r#"{"uid":1,"name":"Agent"}"#),
    )
    .unwrap();
    assert!(view(&tabs[0]).cell.is_none());
    assert_eq!(view(&tabs[0]).ed.project().task(1).unwrap().name, "Agent");
    vm(&mut tabs[0]).open_cell(Some("Stale")).unwrap();
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    assert!(view(&tabs[0]).cell.is_none());
}

/// An agent's edit, reload or save dismisses an open dialog, as it does the
/// prompt: a delete confirmation must not outlive the plan it asked about.
#[test]
fn successful_agent_changes_dismiss_an_open_dialog() {
    let ask = |t: &mut DocTab| {
        let d = delete_summary_dialog(&view(t).ed, 1, 1);
        t.dialogs.push(d);
    };
    let mut tabs = vec![tab()];
    ask(&mut tabs[0]);
    call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
    assert!(call(&mut tabs, 0, "task.del", args(r#"{"uid":999}"#)).is_err());
    assert_eq!(tabs[0].dialogs.top_id(), "delete-summary");
    call(
        &mut tabs,
        0,
        "task.set",
        args(r#"{"uid":1,"name":"Agent"}"#),
    )
    .unwrap();
    assert!(!tabs[0].dialogs.is_open());

    ask(&mut tabs[0]);
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    assert!(!tabs[0].dialogs.is_open());

    let dir = scratch();
    ask(&mut tabs[0]);
    call(&mut tabs, 0, "proj.save", path_args(&dir.join("saved.xml"))).unwrap();
    assert!(!tabs[0].dialogs.is_open());
}

fn scratch() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/control-tests")
        .join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
fn copied(dir: &Path) -> PathBuf {
    let p = dir.join("schedule.xml");
    std::fs::copy(fixture(), &p).unwrap();
    p
}
fn path_args(path: &Path) -> Json {
    Json::obj(vec![(
        "path",
        Json::Str(path.to_string_lossy().into_owned()),
    )])
}
fn call(
    tabs: &mut Vec<DocTab>,
    active: usize,
    verb: &str,
    a: Json,
) -> Result<(Json, Effect), String> {
    project_verb(tabs, active, verb, &a).unwrap_or_else(|| Err(format!("unknown verb '{verb}'")))
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    project: projcore::Project,
    dirty: (bool, bool),
    history: (usize, usize),
    selected: usize,
    prompt: String,
    query: String,
    leveled: bool,
    scroll: Point<Pixels>,
    offsets: (f32, f32),
    reveal: Option<usize>,
    path: Option<PathBuf>,
    title: String,
    status: String,
}
fn snapshot(t: &DocTab) -> Snapshot {
    let v = view(t);
    Snapshot {
        project: v.ed.project().clone(),
        dirty: (t.dirty, v.ed.dirty()),
        history: (v.ed.undo_depth(), v.ed.redo_depth()),
        selected: v.ed.sel(),
        prompt: format!("{:?}", v.prompt),
        query: v.ed.find_query().into(),
        leveled: v.ed.leveled(),
        scroll: v.scroll.0.borrow().base_handle.offset(),
        offsets: (v.table_x.get(), v.gantt_x.get()),
        reveal: v
            .scroll
            .0
            .borrow()
            .deferred_scroll_to_item
            .map(|r| r.item_index),
        path: t.path.clone(),
        title: t.title.to_string(),
        status: t.status.to_string(),
    }
}

#[test]
fn selector_distinguishes_indices_paths_ambiguity_and_failed_projects() {
    let mut tabs = vec![word(), tab(), tab(), new_project_tab("Project1")];
    tabs[1].path = Some(PathBuf::from("alpha/first.xml"));
    tabs[1].title = "Same.xml".into();
    tabs[2].path = Some(PathBuf::from("beta/second.xml"));
    tabs[2].title = "Same.xml".into();
    tabs[3].surface = Surface::Placeholder;
    tabs[3].title = "Broken.xml".into();
    assert_eq!(resolve_project_tab(&tabs, 1, None), Ok(1));
    assert_eq!(
        resolve_project_tab(&tabs, 0, None).unwrap_err(),
        "the active tab is not a Project"
    );
    assert_eq!(resolve_project_tab(&tabs, 0, Some(&args("1"))), Ok(1));
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("\"ALPHA\""))),
        Ok(1)
    );
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("\"second\""))),
        Ok(2)
    );
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("\"same\""))).unwrap_err(),
        "several Project tabs match 'same' (1, 2)"
    );
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("\"absent\""))).unwrap_err(),
        "no Project tab matches 'absent'"
    );
    for a in [args("3"), args("\"broken\"")] {
        assert_eq!(
            resolve_project_tab(&tabs, 0, Some(&a)).unwrap_err(),
            "that tab could not be loaded"
        );
    }
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("0"))).unwrap_err(),
        "tab 0 is not a Project"
    );
    assert_eq!(
        resolve_project_tab(&tabs, 0, Some(&args("9"))).unwrap_err(),
        "no tab at index 9"
    );
    for text in [
        "-1",
        "1.5",
        "1e100",
        "18446744073709551616",
        "null",
        "true",
        "[]",
        "{}",
        "\"\"",
    ] {
        assert_eq!(
            resolve_project_tab(&tabs, 0, Some(&args(text))).unwrap_err(),
            "'tab' must be a tab index or a title/path substring",
            "{text}"
        );
    }
    assert!(resolve_project_tab(&[], 0, None).is_err());
}

/// `tab-select`'s rule: the same matcher over every tab, with its own noun,
/// and no "loaded" check — the Inbox and a failed load are clickable chips.
#[test]
fn tab_matcher_spans_every_kind_and_selects_placeholders() {
    let mut tabs = vec![word(), tab(), tab(), new_project_tab("Project1"), word()];
    tabs[1].path = Some(PathBuf::from("alpha/first.xml"));
    tabs[1].title = "Same.xml".into();
    tabs[2].path = Some(PathBuf::from("beta/second.xml"));
    tabs[2].title = "Same.xml".into();
    tabs[3].surface = Surface::Placeholder;
    tabs[3].title = "Broken.xml".into();
    tabs[4].kind = Kind::Look;
    tabs[4].surface = Surface::Placeholder;
    tabs[4].title = "Inbox".into();
    let m = |text: &str| match_tab(&tabs, &args(text), false);
    assert_eq!(m("0"), Ok(0));
    assert_eq!(m("\"word\""), Ok(0));
    assert_eq!(m("\"ALPHA\""), Ok(1));
    assert_eq!(m("\"second\""), Ok(2));
    assert_eq!(m("\"broken\""), Ok(3));
    assert_eq!(m("3"), Ok(3));
    assert_eq!(m("\"inbox\""), Ok(4));
    assert_eq!(
        m("\"same\"").unwrap_err(),
        "several tabs match 'same' (1, 2)"
    );
    assert_eq!(m("\"absent\"").unwrap_err(), "no tab matches 'absent'");
    assert_eq!(m("9").unwrap_err(), "no tab at index 9");
    for text in ["-1", "1.5", "null", "true", "[]", "{}", "\"\""] {
        assert_eq!(
            m(text).unwrap_err(),
            "'tab' must be a tab index or a title/path substring",
            "{text}"
        );
    }
}

/// `proj.new` takes no arguments and replies `proj.path` of a plan built
/// from the app's defaults (the Backstage › New › Project tab).
#[test]
fn new_project_reply_is_the_apps_blank_plan() {
    assert_eq!(check_new_project_args(&Json::Null), Ok(()));
    assert_eq!(check_new_project_args(&args("{}")), Ok(()));
    assert_eq!(
        check_new_project_args(&args(r#"{"tab":0}"#)).unwrap_err(),
        "proj.new does not take 'tab'"
    );
    assert_eq!(
        check_new_project_args(&args(r#"{"name":"Plan"}"#)).unwrap_err(),
        "proj.new does not take 'name'; name the plan with proj.save {\"path\"}"
    );
    let tabs = vec![word(), new_project_tab("Project1")];
    assert_eq!(tabs[1].title.as_ref(), "Project1");
    assert!(!tabs[1].dirty);
    let reply = new_project_reply(&tabs, 1);
    assert_eq!(reply.get("tab"), Some(&Json::Num(1.)));
    assert_eq!(reply.get("path"), Some(&Json::Null));
    assert_eq!(reply.get_str("name"), Some("Project1"));
    assert_eq!(reply.get("tasks"), Some(&Json::Num(0.)));
    assert_eq!(reply.get("modified"), Some(&Json::Bool(false)));
    assert_eq!(reply.get("imported"), Some(&Json::Bool(false)));
    let a = projcore::editor::default_anchor().parts();
    assert_eq!(
        reply.get_str("start"),
        Some(
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                a.year, a.month, a.day, a.hour, a.minute
            )
            .as_str()
        )
    );
}

#[test]
fn reads_and_rejected_edits_preserve_prompt_selection_history_and_scroll() {
    let mut tabs = vec![tab()];
    let (ed, name) = (&mut vm(&mut tabs[0]).ed, ResourceRef::Name("Ann"));
    let assigned = ed.add_assignment(1, name, None, None).unwrap();
    vm(&mut tabs[0]).ed.rename(1, "Change").unwrap();
    vm(&mut tabs[0]).ed.undo();
    vm(&mut tabs[0]).ed.mark_saved();
    vm(&mut tabs[0]).ed.select(1);
    vm(&mut tabs[0]).gantt_x.set(20.);
    vm(&mut tabs[0]).open_prompt(PromptKind::Move);
    let before = snapshot(&tabs[0]);
    for (verb, a) in [
        ("proj.path", Json::Null),
        ("task.list", Json::Null),
        ("task.get", args(r#"{"uid":1}"#)),
        ("find", args(r#"{"query":"Task"}"#)),
        ("assign.list", Json::Null),
        ("assign.get", args(&format!(r#"{{"uid":{assigned}}}"#))),
        ("assign.fields", Json::Null),
        ("resource.list", Json::Null),
        ("resource.get", args(r#"{"uid":1}"#)),
        ("level.overallocations", Json::Null),
        ("level.options", args("{}")),
        ("level.options", args(r#"{"tab":0}"#)),
        ("cal.list", Json::Null),
        ("cal.get", args(r#"{"calendar":"Standard"}"#)),
        (
            "cal.day",
            args(r#"{"calendar":"Standard","date":"2026-03-02"}"#),
        ),
    ] {
        let (_, effect) = call(&mut tabs, 0, verb, a).unwrap();
        assert_eq!(effect, Effect::default());
        assert_eq!(snapshot(&tabs[0]), before);
    }
    for (verb, a) in [
        (
            "task.set",
            args(r#"{"uid":1,"name":"bad","duration":"banana"}"#),
        ),
        ("task.del", args(r#"{"uid":999}"#)),
        ("link.add", args(r#"{"uid":1,"pred":999}"#)),
        ("assign.add", args(r#"{"task":1,"resource":999}"#)),
        ("assign.set", args(r#"{"uid":999,"units":1}"#)),
        ("assign.del", args(r#"{"uid":999}"#)),
        ("resource.add", args(r#"{"name":"Ann"}"#)),
        ("resource.set", args(r#"{"uid":999,"name":"X"}"#)),
        ("resource.del", args(r#"{"uid":999}"#)),
        ("cal.add", args(r#"{"name":"Standard"}"#)),
        ("cal.set", args(r#"{"calendar":"Moon","name":"X"}"#)),
        ("cal.del", args(r#"{"calendar":"Standard"}"#)),
    ] {
        assert!(call(&mut tabs, 0, verb, a).is_err());
        assert_eq!(snapshot(&tabs[0]), before);
    }
    let (info, _) = call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
    let Json::Obj(fields) = info else { panic!() };
    assert_eq!(
        fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        [
            "path",
            "modified",
            "name",
            "tasks",
            "start",
            "finish",
            "new_tasks",
            "leveled",
            "tab",
            "imported",
            "default_save_ext",
            "cell",
            "cell_row",
            "cell_edit",
            "selection",
            "cell_drag"
        ]
    );
}

/// Level All and Clear Leveling switch the target tab's overlay (#1589): a
/// repaint and agent activity, no undo step, the plan clean, the other tab
/// untouched; `level.options {}` reads the plan's Leveling Options (#1594).
#[test]
fn level_verbs_switch_the_overlay_of_their_target_tab_only() {
    let mut tabs = vec![tab(), tab()];
    let untouched = snapshot(&tabs[0]);
    let depth = view(&tabs[1]).ed.undo_depth();
    let (reply, effect) = call(&mut tabs, 0, "level.all", args(r#"{"tab":1}"#)).unwrap();
    assert_eq!(reply.get("leveled"), Some(&Json::Bool(true)));
    assert!(effect.repaint && effect.activity);
    assert!(view(&tabs[1]).ed.leveled());
    assert!(!view(&tabs[0]).ed.leveled());
    assert_eq!(view(&tabs[1]).ed.undo_depth(), depth);
    assert!(!tabs[1].dirty);
    assert_eq!(snapshot(&tabs[0]), untouched);
    let (reply, _) = call(&mut tabs, 0, "level.clear", args(r#"{"tab":1}"#)).unwrap();
    assert_eq!(reply.get("leveled"), Some(&Json::Bool(false)));
    assert!(!view(&tabs[1]).ed.leveled());
    let (info, _) = call(&mut tabs, 0, "proj.path", args(r#"{"tab":1}"#)).unwrap();
    assert_eq!(info.get("leveled"), Some(&Json::Bool(false)));
    let (options, effect) = call(&mut tabs, 0, "level.options", args(r#"{"tab":1}"#)).unwrap();
    assert_eq!(options.get("order"), Some(&Json::Str("Standard".into())));
    assert_eq!(view(&tabs[1]).ed.undo_depth(), depth, "a read is no step");
    assert_eq!(effect, Effect::default(), "a read is no edit (#1594 r6)");
}

#[test]
fn each_agent_edit_is_undoable_and_changes_only_its_inactive_target() {
    for (verb, text) in [
        ("task.add", r#"{"tab":1,"name":"Agent","duration":"3d"}"#),
        (
            "task.set",
            r#"{"tab":1,"uid":1,"name":"Changed","duration":"3d"}"#,
        ),
        ("task.del", r#"{"tab":1,"uid":1}"#),
        ("link.add", r#"{"tab":1,"uid":2,"pred":1}"#),
        ("link.del", r#"{"tab":1,"uid":2,"pred":1}"#),
        ("assign.add", r#"{"tab":1,"task":1,"resource":"Agent"}"#),
        ("assign.set", r#"{"tab":1,"uid":1,"units":0.5}"#),
        ("assign.del", r#"{"tab":1,"uid":1}"#),
        (
            "resource.add",
            r#"{"tab":1,"name":"Agent","max_units":"50%"}"#,
        ),
        ("resource.set", r#"{"tab":1,"uid":1,"group":"Crew"}"#),
        ("resource.del", r#"{"tab":1,"uid":1}"#),
        (
            "cal.add",
            r#"{"tab":1,"name":"Night Shift","base":"Standard"}"#,
        ),
        (
            "cal.set",
            r#"{"tab":1,"calendar":"Standard","name":"Office"}"#,
        ),
        (
            "cal.exception.set",
            r#"{"tab":1,"calendar":"Standard","from":"2026-03-03","to":"2026-03-03"}"#,
        ),
    ] {
        let mut tabs = vec![tab(), tab()];
        if verb == "link.del" {
            vm(&mut tabs[1])
                .ed
                .add_predecessor(2, 1, LinkType::FinishStart, 0)
                .unwrap();
        }
        if matches!(
            verb,
            "assign.set" | "assign.del" | "resource.set" | "resource.del"
        ) {
            let (ed, name) = (&mut vm(&mut tabs[1]).ed, ResourceRef::Name("Ann"));
            assert_eq!(ed.add_assignment(1, name, None, None), Ok(1));
            ed.mark_saved();
            tabs[1].dirty = false;
        }
        vm(&mut tabs[0]).open_prompt(PromptKind::Move);
        vm(&mut tabs[1]).open_prompt(PromptKind::Move);
        let untouched = snapshot(&tabs[0]);
        let before = view(&tabs[1]).ed.project().clone();
        let depth = view(&tabs[1]).ed.undo_depth();
        let (_, effect) = call(&mut tabs, 0, verb, args(text)).unwrap();
        assert_eq!(
            effect,
            Effect {
                repaint: true,
                activity: true,
                focus: None,
                sheet_switched: false,
            }
        );
        assert_eq!(snapshot(&tabs[0]), untouched);
        assert!(tabs[1].dirty && view(&tabs[1]).ed.dirty());
        assert!(view(&tabs[1]).prompt.is_none());
        assert_eq!(view(&tabs[1]).ed.undo_depth(), depth + 1);
        assert_ne!(view(&tabs[1]).ed.project(), &before);
        apply_project_act(&mut tabs[1], ProjectAct::Undo);
        assert_eq!(view(&tabs[1]).ed.project(), &before);
    }
}

#[test]
fn normal_surface_recognizes_no_harness_verbs_even_without_a_project() {
    let mut tabs = vec![word()];
    for verb in [
        "open",
        "key",
        "type",
        "quit",
        "selection",
        "rect",
        "proj.unknown",
    ] {
        assert!(project_verb(&mut tabs, 0, verb, &Json::Null).is_none());
        assert_eq!(
            call(&mut tabs, 0, verb, Json::Null).unwrap_err(),
            format!("unknown verb '{verb}'")
        );
    }
}

#[test]
fn agent_save_commits_pending_cell_before_destination_validation() {
    let dir = scratch();
    for save_args in [
        Json::Null,
        args(r#"{"path":""}"#),
        path_args(&dir.join("bad.mpp")),
    ] {
        let mut tabs = vec![word(), tab()];
        tabs[1].path = None;
        tabs[1].status = "Existing status".into();
        vm(&mut tabs[1]).col = COL_NAME;
        vm(&mut tabs[1]).open_cell(Some("Pending name")).unwrap();
        let before = snapshot(&tabs[1]);
        let mut fields = match save_args {
            Json::Obj(fields) => fields,
            _ => Vec::new(),
        };
        fields.push(("tab".into(), Json::Num(1.)));
        assert!(call(&mut tabs, 0, "proj.save", Json::Obj(fields)).is_err());
        assert!(view(&tabs[1]).cell.is_none());
        assert_eq!(
            view(&tabs[1]).ed.project().task(1).unwrap().name,
            "Pending name"
        );
        assert_eq!(view(&tabs[1]).ed.undo_depth(), before.history.0 + 1);
        assert!(tabs[1].dirty && view(&tabs[1]).ed.dirty());
        assert_eq!(tabs[1].status.as_ref(), before.status);
        assert_eq!(tabs[1].path, before.path);
        assert_eq!(tabs[1].title.as_ref(), before.title);
        assert!(matches!(tabs[0].surface, Surface::Doc(_)));
        // A second pending edit must also reach the bytes written on success.
        vm(&mut tabs[1]).open_cell(Some("Saved name")).unwrap();
        let target = dir.join("saved.yppx");
        call(&mut tabs, 1, "proj.save", path_args(&target)).unwrap();
        assert!(view(&tabs[1]).cell.is_none());
        assert!(!tabs[1].dirty && !view(&tabs[1]).ed.dirty());
        assert_eq!(
            view(&project_tab_from_path(&target))
                .ed
                .project()
                .task(1)
                .unwrap()
                .name,
            "Saved name"
        );
    }
}

#[test]
fn agent_save_reports_cell_error_before_missing_or_invalid_destination() {
    let dir = scratch();
    let target = dir.join("must-not-save.yppx");
    for save_args in [Json::Null, args(r#"{"path":123}"#), path_args(&target)] {
        let mut tabs = vec![tab()];
        tabs[0].path = None;
        tabs[0].status = "Existing status".into();
        vm(&mut tabs[0]).col = COL_DURATION;
        vm(&mut tabs[0]).open_cell(Some("bad duration")).unwrap();
        let before = snapshot(&tabs[0]);
        assert_eq!(
            call(&mut tabs, 0, "proj.save", save_args).unwrap_err(),
            "Invalid duration (try 3d, 4h, 2w, 1mo)"
        );
        assert_eq!(snapshot(&tabs[0]), before);
        assert_eq!(view(&tabs[0]).cell.as_ref().unwrap().buf, "bad duration");
        assert!(!target.exists());
    }
}

#[test]
fn save_policy_preserves_binding_history_and_source_on_refusal() {
    let dir = scratch();
    let source = copied(&dir);
    let bytes = std::fs::read(&source).unwrap();
    let mut tabs = vec![project_tab_from_path(&source)];
    apply_project_act(&mut tabs[0], ProjectAct::Baseline);
    vm(&mut tabs[0]).open_prompt(PromptKind::Move);
    let before = snapshot(&tabs[0]);
    for target in [dir.join("bad.mpp"), source.join("bad.xml")] {
        assert!(call(&mut tabs, 0, "proj.save", path_args(&target)).is_err());
        assert_eq!(snapshot(&tabs[0]), before);
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
    }
    let (_, effect) = call(&mut tabs, 0, "proj.save", Json::Null).unwrap();
    assert!(effect.repaint && !effect.activity && effect.focus.is_none());
    assert!(!tabs[0].dirty && !view(&tabs[0]).ed.dirty());
    // A refused save keeps history (above); a successful one clears undo and
    // redo, as in Project (#863).
    assert_eq!(before.history, (1, 0));
    let v = view(&tabs[0]);
    assert_eq!((v.ed.undo_depth(), v.ed.redo_depth()), (0, 0));
    assert!(view(&tabs[0]).prompt.is_none());
    assert!(!project_tab_from_path(&source).dirty);
    let target = dir.join("converted");
    call(&mut tabs, 0, "proj.save", path_args(&target)).unwrap();
    assert_eq!(tabs[0].path, Some(target.with_extension("yppx")));
    // A save writes each auto task's scheduled Start/Finish (#701), so the
    // reloaded plan carries dates the open one never stamped: compare the
    // plans without them (projcore's tests pin the dates themselves).
    let unstamped = |ed: &projcore::editor::Editor| {
        let mut project = ed.project().clone();
        for t in &mut project.tasks {
            (t.stored_start, t.stored_finish) = (None, None);
        }
        project
    };
    assert_eq!(
        unstamped(&view(&project_tab_from_path(tabs[0].path.as_ref().unwrap())).ed),
        unstamped(&view(&tabs[0]).ed)
    );
    for path in [None, Some(dir.join("original.mpp"))] {
        if let Some(p) = &path {
            std::fs::write(p, b"original imported bytes").unwrap();
        }
        tabs[0].path = path;
        apply_project_act(&mut tabs[0], ProjectAct::Baseline);
        let before = snapshot(&tabs[0]);
        assert_eq!(
            call(&mut tabs, 0, "proj.save", Json::Null).unwrap_err(),
            "pass \"path\" to save this project (.yppx or .xml)"
        );
        assert_eq!(snapshot(&tabs[0]), before);
        let (info, _) = call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
        assert_eq!(
            info.get("imported").and_then(Json::as_bool),
            Some(tabs[0].path.is_some())
        );
        if let Some(p) = &tabs[0].path {
            assert_eq!(std::fs::read(p).unwrap(), b"original imported bytes");
        }
    }
}

/// With a format plugin that writes `.mpp` (an in-process stand-in), a
/// plan opened from one is no import: `proj.path` says so, `proj.save`
/// writes it in place and takes the type as a path, and the refusal to save
/// a plan with no file names the type too.
#[test]
fn proj_save_takes_a_format_plugins_type() {
    let _plugins = crate::project_formats::tests::Override::new(vec![
        crate::project_formats::tests::mpp_writer(),
    ]);
    let dir = scratch();
    let source = dir.join("plan.mpp");
    std::fs::copy(fixture(), &source).unwrap();
    let mut tabs = vec![project_tab_from_path(&source)];
    let (info, _) = call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
    assert_eq!(info.get("imported").and_then(Json::as_bool), Some(false));
    vm(&mut tabs[0]).ed.rename(1, "In place").unwrap();
    call(&mut tabs, 0, "proj.save", Json::Null).unwrap();
    assert_eq!(tabs[0].path.as_ref(), Some(&source));
    let saved = std::fs::read_to_string(&source).unwrap();
    assert!(saved.contains("<Name>In place</Name>") && saved.contains("<!-- source "));
    let target = dir.join("copy.MPP");
    call(&mut tabs, 0, "proj.save", path_args(&target)).unwrap();
    assert_eq!(tabs[0].path.as_ref(), Some(&target));
    tabs[0].path = None;
    assert_eq!(
        call(&mut tabs, 0, "proj.save", Json::Null).unwrap_err(),
        "pass \"path\" to save this project (.yppx, .xml or .mpp)"
    );
}

/// #1618: `proj.save` to a type that drops Display on Timeline says so in
/// `note`; a `.yppx` save's reply has no `note`.
#[test]
fn proj_save_returns_the_note_of_what_the_type_drops() {
    let dir = scratch();
    let mut tabs = vec![tab()];
    vm(&mut tabs[0])
        .ed
        .set_display_on_timeline(1, true)
        .unwrap();
    let (info, _) = call(&mut tabs, 0, "proj.save", path_args(&dir.join("plan.xml"))).unwrap();
    assert_eq!(
        info.get("note").and_then(Json::as_str),
        Some("Display on Timeline is not saved in .xml files; save as .yppx to keep it")
    );
    let (info, _) = call(&mut tabs, 0, "proj.save", path_args(&dir.join("plan.yppx"))).unwrap();
    assert!(info.get("note").is_none());
    assert!(info.get("path").is_some());
}

#[test]
fn reload_commits_only_a_successful_load() {
    let dir = scratch();
    let source = copied(&dir);
    let original = std::fs::read(&source).unwrap();
    let mut tabs = vec![project_tab_from_path(&source)];
    vm(&mut tabs[0]).ed.rename(1, "unsaved").unwrap();
    vm(&mut tabs[0]).ed.toggle_level();
    vm(&mut tabs[0]).ed.find("unsaved");
    vm(&mut tabs[0]).layout(400.);
    vm(&mut tabs[0]).table_x.set(20.);
    vm(&mut tabs[0]).gantt_x.set(10.);
    let scroll = view(&tabs[0]).scroll.clone();
    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-24.)));
    tabs[0].dirty = true;
    vm(&mut tabs[0]).open_prompt(PromptKind::Move);
    let before = snapshot(&tabs[0]);
    std::fs::remove_file(&source).unwrap();
    assert!(call(&mut tabs, 0, "proj.reload", Json::Null).is_err());
    assert_eq!(snapshot(&tabs[0]), before);
    std::fs::write(&source, "bad XML").unwrap();
    assert!(call(&mut tabs, 0, "proj.reload", Json::Null).is_err());
    assert_eq!(snapshot(&tabs[0]), before);
    std::fs::write(&source, original).unwrap();
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    assert!(!tabs[0].dirty);
    assert_eq!(view(&tabs[0]).ed.undo_depth(), 0);
    assert!(view(&tabs[0]).prompt.is_none());
    assert_ne!(view(&tabs[0]).ed.project(), &before.project);
    let after = snapshot(&tabs[0]);
    assert!(after.leveled);
    assert_eq!(after.query, before.query);
    assert_eq!(after.scroll, before.scroll);
    assert_eq!(after.offsets, before.offsets);
    assert!(std::rc::Rc::ptr_eq(&scroll.0, &view(&tabs[0]).scroll.0));
    assert_eq!(
        after.status,
        project_tab_from_path(&source).status.to_string()
    );
    // A shorter schedule or narrower content clamps stale offsets without replacing the view.
    vm(&mut tabs[0]).table_x.set(f32::MAX);
    vm(&mut tabs[0]).gantt_x.set(f32::MAX);
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    let v = view(&tabs[0]);
    assert!(v.table_x.get() > 0. && v.table_x.get() < f32::MAX);
    assert_eq!(v.gantt_x.get(), (v.scale.width() - v.gantt_w).max(0.));
    let offsets = (v.table_x.get(), v.gantt_x.get());
    vm(&mut tabs[0]).col = COLUMN_COUNT - 1;
    vm(&mut tabs[0]).key("right", false);
    vm(&mut tabs[0]).pan_gantt(true);
    assert_eq!(
        (view(&tabs[0]).table_x.get(), view(&tabs[0]).gantt_x.get()),
        offsets
    );
    tabs[0].path = None;
    let before = snapshot(&tabs[0]);
    assert!(call(&mut tabs, 0, "proj.reload", Json::Null).is_err());
    assert_eq!(snapshot(&tabs[0]), before);
}

#[test]
fn request_bridge_stays_asleep_until_arrival_and_reports_disconnect() {
    use std::future::Future;
    use std::sync::{Arc, mpsc};
    use std::task::{Context as TaskContext, Poll, Wake, Waker};

    struct WakeSignal(mpsc::Sender<()>);
    impl Wake for WakeSignal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    let (tx, rx) = mpsc::channel();
    let pending = async_requests(rx);
    let (wake_tx, wakes) = mpsc::channel();
    let waker = Waker::from(Arc::new(WakeSignal(wake_tx)));
    let mut cx = TaskContext::from_waker(&waker);
    let mut receive = std::pin::pin!(pending.recv_async());
    assert!(receive.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        wakes.recv_timeout(Duration::from_secs(2)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    tx.send(42).unwrap();
    wakes.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(receive.as_mut().poll(&mut cx), Poll::Ready(Ok(42)));
    let mut receive = std::pin::pin!(pending.recv_async());
    assert!(receive.as_mut().poll(&mut cx).is_pending());
    drop(tx);
    wakes.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        receive.as_mut().poll(&mut cx),
        Poll::Ready(Err(flume::RecvError::Disconnected))
    );
}

#[test]
fn open_focuses_loaded_duplicates_recovers_placeholders_and_preserves_failed_state() {
    let dir = scratch();
    let source = copied(&dir);
    let bytes = std::fs::read(&source).unwrap();
    let mut tabs = vec![word()];
    let (_, effect) = call(&mut tabs, 0, "proj.open", path_args(&source)).unwrap();
    assert_eq!(effect.focus, Some(1));
    assert_eq!(tabs.len(), 2);
    vm(&mut tabs[1]).ed.rename(1, "unsaved").unwrap();
    tabs[1].dirty = true;
    vm(&mut tabs[1]).open_prompt(PromptKind::Move);
    let before = snapshot(&tabs[1]);
    let (_, effect) = call(
        &mut tabs,
        0,
        "proj.open",
        path_args(&dir.join("./schedule.xml")),
    )
    .unwrap();
    assert_eq!(effect.focus, Some(1));
    assert_eq!(tabs.len(), 2);
    assert_eq!(snapshot(&tabs[1]), before);
    assert!(
        call(
            &mut tabs,
            0,
            "proj.open",
            args(r#"{"path":"anything","tab":1}"#)
        )
        .unwrap_err()
        .contains("does not take")
    );
    for path in [
        dir.join("missing.xml"),
        dir.join("unsupported.txt"),
        dir.join("corrupt.xml"),
    ] {
        if path.file_name().unwrap() != "missing.xml" {
            std::fs::write(&path, "invalid").unwrap();
        }
        assert!(call(&mut tabs, 0, "proj.open", path_args(&path)).is_err());
        assert_eq!(tabs.len(), 2);
        assert_eq!(snapshot(&tabs[1]), before);
    }
    let broken = dir.join("broken.xml");
    std::fs::write(&broken, "invalid").unwrap();
    tabs.push(project_tab_from_path(&broken));
    let status = tabs[2].status.clone();
    assert!(call(&mut tabs, 0, "proj.open", path_args(&broken)).is_err());
    assert_eq!(tabs.len(), 3);
    assert_eq!(tabs[2].status, status);
    assert!(matches!(tabs[2].surface, Surface::Placeholder));
    std::fs::write(&broken, bytes).unwrap();
    let (_, effect) = call(&mut tabs, 0, "proj.open", path_args(&broken)).unwrap();
    assert_eq!(effect.focus, Some(2));
    assert_eq!(tabs.len(), 3);
    assert!(matches!(tabs[2].surface, Surface::Project(_)));
}

#[test]
fn agent_find_and_task_add_leave_the_entry_row_cursor_alone() {
    // `find` only reads the plan (it never moves the selection), and a task an
    // agent appends goes above the entry row the cursor is on.
    let mut tabs = vec![tab()];
    vm(&mut tabs[0]).enter_entry_row();
    let count = view(&tabs[0]).ed.project().tasks.len();
    let sel = view(&tabs[0]).ed.sel();
    let (found, _) = call(&mut tabs, 0, "find", args(r#"{"query":"Task"}"#)).unwrap();
    assert_eq!(found.get("count").and_then(Json::as_i64), Some(2));
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).ed.sel(), sel);
    let (info, _) = call(&mut tabs, 0, "proj.path", Json::Null).unwrap();
    assert_eq!(
        info.get("cell_row").and_then(Json::as_i64),
        Some(count as i64)
    );
    call(&mut tabs, 0, "task.add", args(r#"{"name":"Agent"}"#)).unwrap();
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).cursor_row(), count + 1);
    // A reload keeps the cursor on the entry row, below the reloaded tasks.
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).cursor_row(), count);
}

/// Type `text` into the Project cell cursor and commit it with Enter.
fn type_enter(t: &mut DocTab, text: &str) {
    project_input(t, "x", Some(text), Modifiers::default());
    project_input(t, "enter", None, Modifiers::default());
}

#[test]
fn an_empty_plans_entry_row_survives_an_agent_task_add() {
    let mut tabs = vec![new_project_tab("Project1")];
    call(&mut tabs, 0, "task.add", args(r#"{"name":"Agent"}"#)).unwrap();
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).cursor_row(), 1);
    // Typing appends a second task; it does not rename the agent's.
    type_enter(&mut tabs[0], "Typed");
    let names: Vec<_> = view(&tabs[0])
        .ed
        .project()
        .tasks
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["Agent", "Typed"]);
}

#[test]
fn an_agent_emptying_the_plan_latches_the_entry_row() {
    let mut tabs = vec![tab()];
    vm(&mut tabs[0]).select_row(0);
    for uid in [1, 2] {
        call(
            &mut tabs,
            0,
            "task.del",
            Json::obj(vec![("uid", Json::Num(uid as f64))]),
        )
        .unwrap();
    }
    call(&mut tabs, 0, "task.add", args(r#"{"name":"Agent"}"#)).unwrap();
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).cursor_row(), 1);
}

#[test]
fn reloading_an_empty_plan_that_gained_tasks_keeps_the_entry_row() {
    let dir = scratch();
    let path = dir.join("plan.xml");
    let empty =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../uiharness/fixtures/gantt-empty.xml");
    std::fs::copy(empty, &path).unwrap();
    let mut tabs = vec![project_tab_from_path(&path)];
    assert!(view(&tabs[0]).on_entry_row());
    std::fs::copy(fixture(), &path).unwrap();
    call(&mut tabs, 0, "proj.reload", Json::Null).unwrap();
    assert_eq!(view(&tabs[0]).ed.project().tasks.len(), 2);
    assert!(view(&tabs[0]).on_entry_row());
    assert_eq!(view(&tabs[0]).cursor_row(), 2);
    type_enter(&mut tabs[0], "Typed");
    assert_eq!(view(&tabs[0]).ed.project().tasks.len(), 3);
    assert_eq!(view(&tabs[0]).ed.project().tasks[0].name, "Task 1");
}

#[test]
fn entry_cells_and_task_get_fields_never_disagree() {
    assert_eq!(
        projcore::editor::ENTRY_FIELDS.map(projcore::editor::Field::name),
        COLUMNS.map(String::from)
    );
    let names = Json::Arr(COLUMNS.iter().map(|c| Json::Str(c.to_string())).collect());
    for file in [
        "06-lag.xml",
        "08-milestone.xml",
        "10-summary.xml",
        "11-resource-assignment.xml",
        "19-manual-tasks.xml",
        "22-progress.xml",
        "27-manual-summary.xml",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/mspdi")
            .join(file);
        let mut tabs = vec![project_tab_from_path(&path)];
        let tasks = view(&tabs[0]).ed.project().tasks.clone();
        for task in &tasks {
            // The harness `cell` verb shows `project_row`'s text.
            let row = project_row(&view(&tabs[0]).ed, task);
            let get = Json::obj(vec![
                ("uid", Json::Num(task.uid as f64)),
                ("fields", names.clone()),
            ]);
            let (r, _) = call(&mut tabs, 0, "task.get", get).unwrap();
            for (col, name) in COLUMNS.iter().enumerate() {
                let text = r.get("fields").unwrap().get(name).unwrap().get_str("text");
                assert_eq!(
                    text,
                    Some(row[col].as_str()),
                    "{file} uid {} {name}",
                    task.uid
                );
            }
        }
    }
}

#[test]
fn set_baseline_then_a_duration_edit_shows_in_finish_variance() {
    let mut tabs = vec![tab()];
    call(&mut tabs, 0, "link.add", args(r#"{"uid":2,"pred":1}"#)).unwrap();
    apply_project_act(&mut tabs[0], ProjectAct::Baseline);
    let read = |tabs: &mut Vec<DocTab>| {
        let (r, _) = call(
            tabs,
            0,
            "task.get",
            args(r#"{"uid":2,"fields":["Baseline Finish","Finish Variance"]}"#),
        )
        .unwrap();
        let f = r.get("fields").unwrap().clone();
        let pick = |name: &str| {
            let v = f.get(name).unwrap();
            (
                v.get_str("text").unwrap().to_string(),
                v.get("value").unwrap().clone(),
            )
        };
        (pick("Baseline Finish"), pick("Finish Variance"))
    };
    let (baseline, variance) = read(&mut tabs);
    assert_eq!(variance, ("0 days".to_string(), Json::Num(0.0)));
    call(
        &mut tabs,
        0,
        "task.set",
        args(r#"{"uid":1,"duration":"3d"}"#),
    )
    .unwrap();
    let (after, variance) = read(&mut tabs);
    assert_eq!(after, baseline);
    assert_eq!(variance, ("2 days".to_string(), Json::Num(960.0)));
    let (fields, _) = call(&mut tabs, 0, "task.fields", Json::Null).unwrap();
    assert!(fields.get("count").and_then(Json::as_usize).unwrap() > 100);
}

#[test]
fn an_agent_assignment_routes_to_its_project_tab_and_reads_back() {
    let mut tabs = vec![word(), tab()];
    let (added, effect) = call(
        &mut tabs,
        0,
        "assign.add",
        args(r#"{"tab":1,"task":1,"resource":"Ann","units":"50%"}"#),
    )
    .unwrap();
    assert!(effect.repaint && effect.activity);
    assert!(tabs[1].dirty);
    let uid = added.get("uid").unwrap().as_f64().unwrap();
    let get = format!(r#"{{"tab":1,"uid":{uid},"fields":["Units"]}}"#);
    let (read, effect) = call(&mut tabs, 0, "assign.get", args(&get)).unwrap();
    assert_eq!(effect, Effect::default());
    assert_eq!(read.get_str("resource_name"), Some("Ann"));
    let units = read.get("fields").unwrap().get("Units").unwrap();
    assert_eq!(units.get_str("text"), Some("50%"));
}

/// #697: a harness instance never signals agwinterm activity, even for an
/// edit that would in a normal instance.
#[test]
fn a_harness_instance_never_signals_activity() {
    let edit = Effect {
        activity: true,
        ..Effect::default()
    };
    assert!(edit.signals_activity(false));
    assert!(!edit.signals_activity(true));
    assert!(!Effect::default().signals_activity(false));
}

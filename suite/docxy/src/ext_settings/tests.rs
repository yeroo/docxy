//! #2328: the sections' order, the switch's rule and persistence, the held
//! session rows, and a format plugin's values.

use super::*;
use crate::{
    DocTab, Session, SessionWrite, ext_fixture, ext_kinds, restore_session_noting, session_path_in,
    trusted, write_session_with,
};
use projcore::formats::plugin::PluginInfo;
use std::cell::Cell;
use std::rc::Rc;

fn fresh_root(name: &str) -> std::path::PathBuf {
    let root =
        std::env::temp_dir().join(format!("docxy-ext-settings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn prefs(ext: Saved, held: Vec<PersistTab>) -> crate::Prefs {
    crate::Prefs {
        theme: crate::ThemePref::Auto,
        ask_on_close: false,
        autorecover_minutes: 10,
        keep_drafts: true,
        agent_control: true,
        edit_opts: Default::default(),
        custom_lists: vec![],
        autocorrect: String::new(),
        user_name: "Tester".into(),
        user_initials: "T".into(),
        ext,
        held,
    }
}

fn row(json: &str) -> PersistTab {
    serde_json::from_str(json).unwrap()
}

fn plugin(key: &str, schema: Option<&str>, enabled: bool) -> PluginInfo {
    PluginInfo {
        file: format!("{key}.so"),
        path: format!("/p/{key}.so").into(),
        formats: vec!["fakeproj".into()],
        target: None,
        ui: false,
        key: key.into(),
        settings: schema.map(|s| SettingsSchema::parse(s).unwrap()),
        enabled,
    }
}

const SCHEMA: &str = r#"{"label":"Fixture Plugin","sections":[{"title":"General","fields":[
    {"id":"verbose","label":"Verbose","kind":"checkbox"},
    {"id":"mode","label":"Mode","kind":"choice","default":"fast",
     "choices":[{"id":"fast","label":"Fast"},{"id":"thorough","label":"Thorough"}]},
    {"id":"prefix","label":"Prefix","kind":"text"},
    {"id":"level","label":"Level","kind":"number","default":3,"min":0,"max":10,"step":2}]}]}"#;

/// A kind whose factory counts its calls, with a settings section or not.
fn counted_kind(id: &str, calls: &Rc<Cell<usize>>, section: bool) -> ext::ExtKind {
    let c = calls.clone();
    let factory: ext::Factory = Rc::new(move |_| {
        c.set(c.get() + 1);
        Err("counted".into())
    });
    let kind = ext::ExtKind::new(id, "Notes", "Sub", "Title", factory);
    if section {
        kind.settings(ext::SettingsSection::new("Notes Options", |_, _| {
            unreachable!("a unit test makes no view")
        }))
    } else {
        kind
    }
}

#[test]
fn sections_come_mail_then_each_kind_then_each_plugin() {
    let calls = Rc::new(Cell::new(0));
    let (kinds, errors) = ext_kinds::validate(vec![
        counted_kind("notes", &calls, true),
        ext_fixture::kind(false),
        counted_kind("bare", &calls, false),
    ]);
    assert!(errors.is_empty());
    let plugins = [
        plugin("yppx_fixture", Some(SCHEMA), true),
        plugin("yppx_plain", None, false),
    ];
    let mail = Section::from_ext(ext::SettingsSection::new(
        "Mail Options",
        |_, _| unreachable!(),
    ));
    let rows = rows_of(Some(Some(&mail)), &kinds, &plugins);
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "mail",
            "notes",
            "fixture",
            "bare",
            "plugin:yppx_fixture",
            "plugin:yppx_plain"
        ]
    );
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    // A section's label; without one, the kind's name, Mail, the schema's
    // label, the plugin's key.
    assert_eq!(
        labels,
        [
            "Mail Options",
            "Notes Options",
            "Fixture Options",
            "Notes",
            "Fixture Plugin",
            "yppx_plain"
        ]
    );
    assert!(matches!(rows[0].body, Body::View(Some(_))));
    assert!(matches!(rows[3].body, Body::View(None)), "the switch alone");
    // The fixture kind's icon stands for its section's, which has none.
    assert!(rows[2].icon.is_some_and(|i| i.starts_with("ext/")));
    assert!(rows[3].icon.is_none());
    match &rows[5].body {
        Body::Plugin {
            key,
            schema,
            loaded_on,
        } => {
            assert_eq!(key, "yppx_plain");
            assert!(
                schema.is_none(),
                "a plugin without settings: the switch alone"
            );
            assert!(!loaded_on);
        }
        Body::View(_) => panic!("a plugin's row"),
    }
    // Mail without a section of its own is "Mail", the switch alone.
    let rows = rows_of(Some(None), &[], &[]);
    assert_eq!(rows[0].label, "Mail");
    assert!(matches!(rows[0].body, Body::View(None)));
    // No section is ever made here, so no factory ran.
    assert_eq!(calls.get(), 0);
}

#[test]
fn the_public_builds_extensions_give_no_section() {
    let (kinds, _) = ext_kinds::validate(ext::Extensions::default().kinds);
    assert!(rows_of(None, &kinds, &[]).is_empty());
}

#[test]
fn an_extension_is_on_only_registered_and_not_switched_off() {
    assert!(enabled_in(true, false));
    assert!(!enabled_in(true, true));
    assert!(!enabled_in(false, false), "unregistered is never on");
    assert!(!enabled_in(false, true));
    let mut saved = Saved::default();
    saved.set_on("fixture", false);
    saved.set_on("fixture", false);
    saved.set_on("plugin:yppx_a", false);
    assert_eq!(saved.off, ["fixture", "plugin:yppx_a"]);
    assert!(saved.is_off("fixture") && !saved.is_off("mail"));
    saved.set_on("fixture", true);
    assert_eq!(saved.off, ["plugin:yppx_a"]);
}

#[test]
fn a_rows_extension_is_its_kind_first_then_mail() {
    assert_eq!(
        row_ext_id(&row(r#"{"kind":"Look","title":"Inbox","path":null}"#)),
        Some("mail")
    );
    assert_eq!(
        row_ext_id(&row(
            r#"{"kind":"Look","title":"F","path":null,"ext_kind":"fixture"}"#
        )),
        Some("fixture")
    );
    // `ext_kind` on a document row is a hand edit: the suite's own.
    assert_eq!(
        row_ext_id(&row(
            r#"{"kind":"Docx","title":"D","path":null,"ext_kind":"fixture"}"#
        )),
        None
    );
    assert_eq!(tab_ext_id(Kind::Look), Some("mail"));
    assert_eq!(
        tab_ext_id(Kind::Ext(ext_kinds::ExtId::intern("fixture"))),
        Some("fixture")
    );
    assert_eq!(tab_ext_id(Kind::Docx), None);
}

/// Rows of an extension that is off or not registered are held in order,
/// the rest kept, and the active index follows the kept rows.
#[test]
fn rows_of_an_off_or_unregistered_extension_are_held() {
    let rows = || {
        vec![
            row(r#"{"kind":"Docx","title":"A","path":null}"#),
            row(r#"{"kind":"Look","title":"F1","path":null,"ext_kind":"fixture"}"#),
            row(r#"{"kind":"Look","title":"Inbox","path":null}"#),
            row(r#"{"kind":"Docx","title":"B","path":null}"#),
            row(r#"{"kind":"Look","title":"G","path":null,"ext_kind":"gone"}"#),
            row(r#"{"kind":"Look","title":"F2","path":null,"ext_kind":"fixture"}"#),
        ]
    };
    let titles = |t: &[PersistTab]| t.iter().map(|t| t.title.clone()).collect::<Vec<_>>();
    // Mail on, `fixture` off, `gone` not registered.
    let on = |id: &str| id == "mail";
    let (kept, active, held) = split_held(rows(), 3, on);
    assert_eq!(titles(&kept), ["A", "Inbox", "B"]);
    assert_eq!(titles(&held), ["F1", "G", "F2"]);
    assert_eq!(active, 2, "B, after a held row");
    // A held active row gives the kept row before it.
    assert_eq!(split_held(rows(), 1, on).1, 0);
    assert_eq!(split_held(rows(), 5, on).1, 2);
    // All on: nothing held, the index as it was.
    let (kept, active, held) = split_held(rows(), 4, |_| true);
    assert_eq!((kept.len(), active, held.len()), (6, 4, 0));
    // Every row held: no tab, index 0.
    let (kept, active, held) = split_held(rows()[1..3].to_vec(), 1, |_| false);
    assert_eq!((kept.len(), active, held.len()), (0, 0, 2));
}

/// A held row before a recovered dirty tab and before the active one: the
/// restore, made from the kept rows, offers Document Recovery that tab's
/// own index and makes the active tab the one that was.
#[test]
fn holding_rows_keeps_recovery_and_the_active_tab_right() {
    let root = fresh_root("recovery");
    let tabs: Vec<DocTab> = vec![
        crate::sample_doc().into_tab(Kind::Docx, "clean".into(), None, false),
        crate::sample_doc().into_tab(Kind::Docx, "dirty".into(), None, true),
    ];
    write_session_with(
        &root,
        &tabs,
        1,
        prefs(Saved::default(), Vec::new()),
        SessionWrite::All,
        &[],
        0,
    );
    let mut session: Session =
        serde_json::from_slice(&std::fs::read(session_path_in(&root)).unwrap()).unwrap();
    assert!(session.tabs[1].hot.is_some(), "the dirty tab has a sidecar");
    // A Fixture row first, then the two: the dirty one, index 2, active.
    session.tabs.insert(
        0,
        row(r#"{"kind":"Look","title":"F","path":null,"ext_kind":"fixture"}"#),
    );
    session.active = 2;
    let (kept, active, held) = split_held(std::mem::take(&mut session.tabs), 2, |_| false);
    session.tabs = kept;
    session.active = active;
    assert_eq!(held.len(), 1);
    let (tabs, recovered) = restore_session_noting(
        &session,
        true,
        std::time::SystemTime::now(),
        &trusted::TrustStore::default(),
    );
    assert_eq!(recovered.len(), 1);
    assert_eq!(tabs[recovered[0].index].title.as_ref(), "dirty");
    assert_eq!(tabs[session.active].title.as_ref(), "dirty");
    let _ = std::fs::remove_dir_all(&root);
}

/// The switch and the plugin values survive a write and a read; a session
/// written before #2328 has every extension on; held rows are written back
/// once, after the other windows' tabs.
#[test]
fn the_switch_the_values_and_held_rows_round_trip() {
    let root = fresh_root("round-trip");
    let mut saved = Saved::default();
    saved.set_on("fixture", false);
    saved.set_on("gone.kind", false);
    store_value(&mut saved, "yppx_fixture", "mode", &PJson::str("thorough"));
    let held = vec![row(
        r#"{"kind":"Look","title":"F","path":null,"ext_kind":"fixture"}"#,
    )];
    let other_window = vec![row(r#"{"kind":"Look","title":"Inbox","path":null}"#)];
    let tabs = vec![crate::sample_doc().into_tab(Kind::Docx, "doc".into(), None, false)];
    write_session_with(
        &root,
        &tabs,
        0,
        prefs(saved.clone(), held),
        SessionWrite::All,
        &other_window,
        0,
    );
    assert_eq!(saved_in(&root), saved);
    let session: Session =
        serde_json::from_slice(&std::fs::read(session_path_in(&root)).unwrap()).unwrap();
    let titles: Vec<&str> = session.tabs.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["doc", "Inbox", "F"]);
    assert_eq!(session.tabs[2].ext_kind.as_deref(), Some("fixture"));
    let text: serde_json::Value =
        serde_json::from_slice(&std::fs::read(session_path_in(&root)).unwrap()).unwrap();
    assert_eq!(
        text["extensions_off"],
        serde_json::json!(["fixture", "gone.kind"])
    );
    assert_eq!(
        text["plugin_settings"],
        serde_json::json!({"yppx_fixture": {"mode": "thorough"}})
    );
    // A session from before: every extension on, no values; neither key
    // written while empty.
    std::fs::write(session_path_in(&root), r#"{"tabs":[],"active":0}"#).unwrap();
    assert_eq!(saved_in(&root), Saved::default());
    write_session_with(
        &root,
        &[],
        0,
        prefs(Saved::default(), Vec::new()),
        SessionWrite::All,
        &[],
        0,
    );
    let text = std::fs::read_to_string(session_path_in(&root)).unwrap();
    assert!(
        !text.contains("extensions_off") && !text.contains("plugin_settings"),
        "{text}"
    );
    // No session file: every extension on.
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(saved_in(&root), Saved::default());
}

/// A kind that is off: its rows are held at restore, so no tab of it is
/// made; attaching never asks its factory, and it gets no File > New card.
/// Its factory is never called on any of these paths.
#[test]
fn an_off_kinds_factory_is_never_called() {
    let calls = Rc::new(Cell::new(0));
    let (kinds, _) = ext_kinds::validate(vec![counted_kind("notes", &calls, false)]);
    let mut saved = Saved::default();
    saved.set_on("notes", false);
    let on = |id: &str| enabled_in(kinds.iter().any(|k| k.id.as_str() == id), saved.is_off(id));
    // Restore: held.
    let rows = vec![
        row(r#"{"kind":"Look","title":"N","path":null,"ext_kind":"notes"}"#),
        row(r#"{"kind":"Docx","title":"D","path":null}"#),
    ];
    let (kept, _, held) = split_held(rows, 0, on);
    assert_eq!(held.len(), 1);
    assert!(kept.iter().all(|t| row_ext_id(t).is_none()));
    // A tab of it anyway (a placeholder), and attaching: never asked.
    let id = ext_kinds::ExtId::intern("notes");
    let mut tab = crate::sample_doc().into_tab(Kind::Ext(id), "N".into(), None, false);
    tab.surface = crate::Surface::Placeholder;
    tab.status = "".into();
    let name_of = |i: ext_kinds::ExtId| {
        kinds
            .iter()
            .find(|k| k.id == i)
            .filter(|_| on(i.as_str()))
            .map(|k| k.name.as_str())
    };
    assert_eq!(crate::attach_step(&tab, name_of), None);
    // On again, the same tab would be asked.
    saved.set_on("notes", true);
    let on = |id: &str| enabled_in(kinds.iter().any(|k| k.id.as_str() == id), saved.is_off(id));
    let name_of = |i: ext_kinds::ExtId| {
        kinds
            .iter()
            .find(|k| k.id == i)
            .filter(|_| on(i.as_str()))
            .map(|k| k.name.as_str())
    };
    assert_eq!(
        crate::attach_step(&tab, name_of),
        Some(crate::AttachStep::Kind(id))
    );
    // Off: no card.
    let kinds_on: Vec<&ext_kinds::Registered> = kinds.iter().filter(|_| false).collect();
    assert_eq!(crate::new_cards_of(false, &kinds_on).len(), 3);
    assert_eq!(calls.get(), 0);
}

#[test]
fn a_plugins_saved_values_overlay_its_defaults() {
    let schema = SettingsSchema::parse(SCHEMA).unwrap();
    let mut saved = Saved::default();
    assert_eq!(
        plugin_values(&saved, "k", &schema).to_string(),
        r#"{"verbose":false,"mode":"fast","prefix":"","level":3}"#
    );
    store_value(&mut saved, "k", "mode", &PJson::str("thorough"));
    store_value(&mut saved, "k", "level", &PJson::Num(7.0));
    // A wrong type or an unknown choice falls back to the default.
    store_value(&mut saved, "k", "verbose", &PJson::str("yes"));
    saved
        .plugin_values
        .insert("other".into(), serde_json::json!("not an object"));
    assert_eq!(
        plugin_values(&saved, "k", &schema).to_string(),
        r#"{"verbose":false,"mode":"thorough","prefix":"","level":7}"#
    );
    assert_eq!(
        plugin_values(&saved, "other", &schema).to_string(),
        r#"{"verbose":false,"mode":"fast","prefix":"","level":3}"#
    );
    store_value(&mut saved, "other", "prefix", &PJson::str("P-"));
    assert_eq!(
        saved.plugin_values["other"],
        serde_json::json!({"prefix": "P-"})
    );
}

#[test]
fn a_click_steps_a_fields_value() {
    let schema = SettingsSchema::parse(SCHEMA).unwrap();
    let f = |id: &str| schema.field(id).unwrap();
    assert_eq!(
        next_value(f("verbose"), &PJson::Bool(false), 0),
        Some(PJson::Bool(true))
    );
    assert_eq!(
        next_value(f("mode"), &PJson::str("fast"), 0),
        Some(PJson::str("thorough"))
    );
    assert_eq!(
        next_value(f("mode"), &PJson::str("thorough"), 0),
        Some(PJson::str("fast"))
    );
    // In steps of 2 from 0, within 0 to 10: the default 3 is off the grid,
    // so + gives 4 and − gives 2.
    assert_eq!(
        next_value(f("level"), &PJson::Num(3.0), -1),
        Some(PJson::Num(2.0))
    );
    assert_eq!(
        next_value(f("level"), &PJson::Num(3.0), 1),
        Some(PJson::Num(4.0))
    );
    assert_eq!(
        next_value(f("level"), &PJson::Num(9.0), 1),
        Some(PJson::Num(10.0))
    );
    assert_eq!(
        next_value(f("level"), &PJson::Num(1.0), -1),
        Some(PJson::Num(0.0))
    );
    assert_eq!(
        next_value(f("prefix"), &PJson::str(""), 0),
        None,
        "its dialog edits it"
    );
    // On the grid from min, without float drift, the limits reachable.
    let tenths = SettingsSchema::parse(
        r#"{"sections":[{"fields":[{"id":"t","label":"T","kind":"number",
        "default":0.2,"min":0,"max":1,"step":0.1},
        {"id":"o","label":"O","kind":"number","default":4,"min":1,"max":10,"step":3}]}]}"#,
    )
    .unwrap();
    let t = tenths.field("t").unwrap();
    assert_eq!(next_value(t, &PJson::Num(0.2), 1), Some(PJson::Num(0.3)));
    assert_eq!(next_value(t, &PJson::Num(0.9), 1), Some(PJson::Num(1.0)));
    assert_eq!(next_value(t, &PJson::Num(1.0), 1), Some(PJson::Num(1.0)));
    let mut v = PJson::Num(0.0);
    for _ in 0..7 {
        v = next_value(t, &v, 1).unwrap();
    }
    assert_eq!(v, PJson::Num(0.7));
    // A grid from min 1 in 3s: 1, 4, 7, 10; an off-grid value snaps first.
    let o = tenths.field("o").unwrap();
    assert_eq!(next_value(o, &PJson::Num(2.0), 1), Some(PJson::Num(4.0)));
    assert_eq!(next_value(o, &PJson::Num(7.0), 1), Some(PJson::Num(10.0)));
    assert_eq!(next_value(o, &PJson::Num(10.0), 1), Some(PJson::Num(10.0)));
    assert_eq!(next_value(o, &PJson::Num(4.0), -1), Some(PJson::Num(1.0)));
    // A step far below 1e-9 still moves: rounding follows the step's
    // own decimals.
    let tiny = SettingsSchema::parse(
        r#"{"sections":[{"fields":[{"id":"e","label":"E","kind":"number",
        "default":0,"min":0,"max":1,"step":0.000000000001}]}]}"#,
    )
    .unwrap();
    let e = tiny.field("e").unwrap();
    assert_eq!(next_value(e, &PJson::Num(0.0), 1), Some(PJson::Num(1e-12)));
    assert_eq!(
        next_value(e, &PJson::Num(2e-12), 1),
        Some(PJson::Num(3e-12))
    );
    assert_eq!(shown(f("mode"), &PJson::str("thorough")), "Thorough");
    assert_eq!(shown(f("level"), &PJson::Num(7.0)), "7");
    assert_eq!(shown(f("prefix"), &PJson::str("")), "(none)");
    assert_eq!(shown(f("prefix"), &PJson::str("P-")), "P-");
}

/// A plugin's switch waits for the next start: the note shows while the
/// saved switch differs from how it loaded.
#[test]
fn a_plugins_switch_needs_a_restart_until_it_matches_its_load() {
    let rows = rows_of(
        None,
        &[],
        &[
            plugin("yppx_on", None, true),
            plugin("yppx_off", None, false),
        ],
    );
    let mut saved = Saved::default();
    assert!(!restart_needed(&rows[0], &saved));
    assert!(restart_needed(&rows[1], &saved), "loaded off, now on");
    saved.set_on("plugin:yppx_on", false);
    saved.set_on("plugin:yppx_off", false);
    assert!(restart_needed(&rows[0], &saved));
    assert!(!restart_needed(&rows[1], &saved));
    // A Rust extension's switch applies at once.
    let rows = rows_of(Some(None), &[], &[]);
    saved.set_on("mail", false);
    assert!(!restart_needed(&rows[0], &saved));
}

#[test]
fn the_turn_off_question_names_the_extension_and_its_tabs() {
    let d = off_dialog("fixture", "Fixture Options", 2);
    assert_eq!(
        d.text.as_deref(),
        Some("Turn off Fixture Options? Its 2 open tabs will close.")
    );
    assert_eq!(d.owner, DialogOwner::ExtOff { id: "fixture" });
    let d = off_dialog("mail", "Mail", 1);
    assert_eq!(
        d.text.as_deref(),
        Some("Turn off Mail? Its open tab will close.")
    );
}

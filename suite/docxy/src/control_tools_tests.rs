//! The MCP tool table and the mount rules (#2327).
use super::*;
use core::prelude::v1::test;

fn empty_schema() -> Json {
    Json::obj(vec![("type", Json::Str("object".into()))])
}

fn ns(name: &str, verbs: &[&str]) -> ControlNamespace {
    ControlNamespace::new(
        name,
        verbs
            .iter()
            .map(|v| ControlTool::new(*v, "A verb.", empty_schema()))
            .collect(),
    )
}

fn hint(def: &Json, key: &str) -> Option<bool> {
    def.get("annotations")?.get(key)?.as_bool()
}

#[test]
fn every_tool_is_annotated_named_once_and_never_both_read_only_and_destructive() {
    let tools = all_tools(&[crate::ext_fixture::control_namespace()]);
    let mut names = std::collections::HashSet::new();
    for t in &tools {
        assert!(names.insert(t.name.clone()), "{} twice", t.name);
        assert!(
            !t.name.is_empty()
                && t.name.len() <= 64
                && t.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{}",
            t.name
        );
        assert_eq!(t.def.get_str("name"), Some(t.name.as_str()));
        let read_only = hint(&t.def, "readOnlyHint").expect("readOnlyHint");
        let destructive = hint(&t.def, "destructiveHint").expect("destructiveHint");
        assert!(!(read_only && destructive), "{}", t.name);
    }
}

#[test]
fn every_served_verb_has_its_tool_with_the_right_hints() {
    let tools = built_in_tools();
    let by_verb = |verb: &str| {
        tools
            .iter()
            .find(|t| t.verb.as_deref() == Some(verb))
            .unwrap_or_else(|| panic!("no tool for {verb}"))
    };
    let groups: [(&str, &[(&str, bool)]); 3] = [
        ("suite", SUITE_VERBS),
        ("word", crate::control_doc::DOC_VERBS),
        ("sheet", crate::control_sheet::SHEET_VERBS),
    ];
    for (namespace, verbs) in groups {
        for &(verb, read) in verbs {
            let t = by_verb(verb);
            assert_eq!(t.name, tool_name(namespace, verb));
            assert_eq!(hint(&t.def, "readOnlyHint"), Some(read), "{verb}");
        }
    }
    for verb in [
        "close",
        "save",
        "save-as",
        "doc.save",
        "wb.save",
        "range.clear",
        "sheet.remove",
        "row.delete",
        "col.delete",
        "task.del",
        "level.clear",
    ] {
        assert_eq!(
            hint(&by_verb(verb).def, "destructiveHint"),
            Some(true),
            "{verb}"
        );
    }
    assert_eq!(by_verb("doc.read").name, "word_doc_read");
    assert_eq!(by_verb("cell.set").name, "sheet_cell_set");
    assert_eq!(by_verb("tabs.list").name, "suite_tabs_list");
    // Bare `find` is Project's; Sheet's is `sheet.find`.
    assert_eq!(by_verb("find").name, "project_find");
    assert_eq!(by_verb("sheet.find").name, "sheet_sheet_find");
    // Project's keep yppxy's names under `project_`.
    assert_eq!(by_verb("task.list").name, "project_tasks");
    assert_eq!(hint(&by_verb("task.list").def, "readOnlyHint"), Some(true));
    assert!(
        tools
            .iter()
            .any(|t| t.name == "suite_list" && t.verb.is_none())
    );
    assert!(!tools.iter().any(|t| t.name == "project_list"));
}

#[test]
fn the_built_in_verb_prefixes_are_reserved() {
    let reserved = reserved_namespaces();
    for name in [
        "suite", "word", "sheet", "project", "doc", "wb", "cell", "range", "row", "col", "find",
        "formula", "comment", "tabs", "tab", "window", "open", "new", "save", "close", "proj",
        "task", "link", "assign", "resource", "level", "cal",
    ] {
        assert!(reserved.iter().any(|r| r == name), "{name} is not reserved");
    }
    // Every built-in verb's first segment, from the one table.
    for verb in built_in_verbs() {
        let first = verb.split('.').next().unwrap();
        assert!(reserved.iter().any(|r| r == first), "{verb}");
    }
}

#[test]
fn namespaces_that_would_clash_or_are_malformed_are_left_out() {
    let (kept, errors) = validate_namespaces(vec![
        ns("doc", &["read"]),
        ns("cell", &["x"]),
        ns("Mail", &["x"]),
        ns("9lives", &["x"]),
        ns("mail", &["messages.list", "messages-list"]),
        ns("chat", &["post", "Bad Verb"]),
        ns("long", &[&"x".repeat(70)]),
        ns("ok", &["status", "send.now"]),
        ns("ok", &["again"]),
    ]);
    let names: Vec<&str> = kept.iter().map(|n| n.namespace.as_str()).collect();
    assert_eq!(names, ["ok"]);
    assert_eq!(errors.len(), 8, "{errors:?}");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("'doc'") && e.contains("suite's own"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("'mail'") && e.contains("repeats"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("'long'") && e.contains("64"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("'ok'") && e.contains("earlier"))
    );
    let tools = all_tools(&kept);
    let send = tools.iter().find(|t| t.name == "ok_send_now").unwrap();
    assert_eq!(send.verb.as_deref(), Some("ok.send.now"));
    let schema = send.def.get("inputSchema").unwrap();
    let props = schema.get("properties").unwrap();
    assert!(props.get("target").is_some());
    assert!(
        props.get("tab").is_none(),
        "a namespace with no kinds takes no tab"
    );
}

/// #2330: a plugin's namespace that repeats one is left out, the line
/// naming the plugin's file.
#[test]
fn a_plugins_repeated_namespace_is_left_out_naming_its_file() {
    let fixture = crate::ext_fixture::control_namespace;
    let (kept, errors) = validate_namespaces_from(vec![
        (None, fixture()),
        (Some("docxy_ext_b.so".into()), fixture()),
    ]);
    assert_eq!(kept.len(), 1);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0.as_deref(), Some("docxy_ext_b.so"));
    assert!(
        errors[0]
            .1
            .contains("'fixture' from plugin docxy_ext_b.so left out"),
        "{}",
        errors[0].1
    );
}

#[test]
fn a_mounted_tool_keeps_its_hints_and_gains_tab_and_target() {
    let fixture = crate::ext_fixture::control_namespace();
    let (kept, errors) = validate_namespaces(vec![fixture]);
    assert!(errors.is_empty(), "{errors:?}");
    let tools = all_tools(&kept);
    let status = tools.iter().find(|t| t.name == "fixture_status").unwrap();
    assert_eq!(status.verb.as_deref(), Some("fixture.status"));
    assert_eq!(hint(&status.def, "readOnlyHint"), Some(true));
    let mark = tools.iter().find(|t| t.name == "fixture_mark").unwrap();
    assert_eq!(hint(&mark.def, "readOnlyHint"), Some(false));
    let props = mark
        .def
        .get("inputSchema")
        .unwrap()
        .get("properties")
        .unwrap();
    assert!(props.get("tab").is_some() && props.get("target").is_some());
}

#[test]
fn the_skill_names_every_tool() {
    let tools = all_tools(&[]);
    let text = skill_text(&tools);
    assert!(text.starts_with("---\nname: suite\n"), "front matter first");
    for t in &tools {
        assert!(
            text.contains(&format!("`{}`", t.name)),
            "{} missing",
            t.name
        );
    }
    assert!(text.contains("claude mcp add suite -- "));
}

#[test]
fn a_call_with_no_suite_running_says_so() {
    let dir = std::env::temp_dir().join(format!("suite-mcp-none-{}", std::process::id()));
    let tools = all_tools(&[]);
    let e = call_tool(&tools, &dir, "word_doc_read", &Json::obj(vec![])).unwrap_err();
    assert_eq!(e, NOT_RUNNING);
    let e = call_tool(&tools, &dir, "nope", &Json::obj(vec![])).unwrap_err();
    assert_eq!(e, "unknown tool: nope");
    let list = call_tool(&tools, &dir, "suite_list", &Json::obj(vec![])).unwrap();
    assert_eq!(list, r#"{"running":[]}"#);
}

#[test]
fn only_mcp_and_install_skill_are_agent_modes() {
    let args = |a: &[&str]| -> Vec<std::ffi::OsString> { a.iter().map(Into::into).collect() };
    let root = Path::new("unused");
    assert_eq!(agent_mode(&args(&[]), root, vec![]), None);
    assert_eq!(agent_mode(&args(&["install"]), root, vec![]), None);
    assert_eq!(agent_mode(&args(&["file.docx"]), root, vec![]), None);
    assert_eq!(agent_mode(&args(&["--mcp", "x"]), root, vec![]), None);
}

/// `docs/suite-control.md` lists every built-in tool, with its verb.
#[test]
fn the_docs_list_every_tool() {
    let docs = include_str!("../../../docs/suite-control.md");
    for t in built_in_tools() {
        let verb = t
            .verb
            .as_deref()
            .map_or("—".to_string(), |v| format!("`{v}`"));
        let row = format!("| `{}` | {verb} |", t.name);
        assert!(docs.contains(&row), "docs/suite-control.md lacks {row}");
    }
}

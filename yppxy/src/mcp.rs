//! yppxy's [MCP](https://modelcontextprotocol.io) stdio server: exposes the
//! control verbs as native tools for an MCP client such as Claude Code
//! (`claude mcp add yppxy -- yppxy --mcp`).
//!
//! A thin adapter over running yppxy and suite Project control surfaces (via
//! [`ctlcore::client`]); the protocol scaffolding lives in [`ctlcore::mcp`].
//! The MCP process opens no project of its own — it finds the editor the user
//! already has open and forwards tool calls to it, so edits land on that
//! editor's live schedule and undo stack.

use ctlcore::client::{self, Source};
use ctlcore::json::Json;
use ctlcore::mcp::McpServer;
use projctl::mcp::{tool_defs, tool_verb};
use std::path::PathBuf;

/// Serve MCP over stdio until stdin closes.
pub fn run() -> std::io::Result<()> {
    McpServer {
        name: "yppxy",
        version: buildinfo::long_version(env!("CARGO_PKG_VERSION")),
        tools: tool_defs(),
        handler: &do_tool,
    }
    .run()
}

/// Execute a tool by forwarding to the control surface.
fn do_tool(name: &str, args: &Json) -> Result<String, String> {
    let yppxy = ctlcore::config_ctl_dir("yppxy");
    let suite = suite_ctl_dir_from(std::env::var_os("DOCXY_CONFIG_DIR"), dirs::config_dir());
    let mut sources = vec![Source {
        dir: &suite,
        app: "suite",
    }];
    if let Some(dir) = &yppxy {
        sources.push(Source { dir, app: "yppxy" });
    }
    do_tool_in(&sources, name, args)
}

fn suite_ctl_dir_from(over: Option<std::ffi::OsString>, os_config: Option<PathBuf>) -> PathBuf {
    let root = match over {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => os_config.unwrap_or_else(|| PathBuf::from(".")),
    };
    root.join("suite").join("ctl")
}

fn do_tool_in(sources: &[Source<'_>], name: &str, args: &Json) -> Result<String, String> {
    if name == "yppxy_list" {
        return Ok(client::list_running_in(sources).to_string());
    }
    let verb = tool_verb(name).ok_or_else(|| format!("unknown tool: {name}"))?;
    let (client, app) = client::resolve_target_in(sources, args.get_str("target"))?;
    if app == "yppxy" && args.get("tab").is_some() {
        return Err("'tab' is only supported by suite instances; yppxy has one project".into());
    }
    let result = client.call(verb, args.clone())?;
    Ok(result.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suite_control_directory_matches_suite_config_policy() {
        let os = PathBuf::from("os-config");
        let suffix = PathBuf::from("suite").join("ctl");
        assert_eq!(suite_ctl_dir_from(None, Some(os.clone())), os.join(&suffix));
        assert_eq!(
            suite_ctl_dir_from(Some("".into()), Some(os.clone())),
            os.join(&suffix)
        );
        assert_eq!(
            suite_ctl_dir_from(Some("override".into()), Some(os)),
            PathBuf::from("override").join(&suffix)
        );
        assert_eq!(
            suite_ctl_dir_from(None, None),
            PathBuf::from(".").join(suffix)
        );
    }

    #[test]
    fn tab_is_optional_on_every_instance_tool_and_has_both_types() {
        for tool in tool_defs().as_array().unwrap() {
            let schema = tool.get("inputSchema").unwrap();
            let tab = schema.get("properties").unwrap().get("tab");
            if tool.get_str("name") == Some("yppxy_list") {
                assert!(tab.is_none());
            } else {
                assert_eq!(
                    tab.unwrap().get("type").unwrap().as_array().unwrap(),
                    &[Json::Str("integer".into()), Json::Str("string".into())]
                );
                assert!(
                    !schema
                        .get("required")
                        .unwrap()
                        .as_array()
                        .unwrap()
                        .contains(&Json::Str("tab".into()))
                );
            }
        }
    }

    #[test]
    fn bridge_forwards_tab_to_suite_and_rejects_it_for_yppxy() {
        let root = std::env::temp_dir().join(format!("yppxy-mcp-suite-{}", std::process::id()));
        let yppxy_dir = root.join("yppxy");
        let suite_dir = root.join("suite");
        let sources = [
            Source {
                dir: &yppxy_dir,
                app: "yppxy",
            },
            Source {
                dir: &suite_dir,
                app: "suite",
            },
        ];
        let (suite, requests) = ctlcore::serve(&suite_dir, "suite-left").unwrap();
        let worker = std::thread::spawn(move || {
            for _ in 0..2 {
                let req = requests
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                assert_eq!(req.verb, "task.list");
                let args = req.args.clone();
                req.reply_ok(args);
            }
        });
        for tab in [Json::Num(2.0), Json::Str("plan.xml".into())] {
            let args = Json::obj(vec![("tab", tab.clone())]);
            let result = do_tool_in(&sources, "yppxy_tasks", &args).unwrap();
            assert_eq!(Json::parse(&result).unwrap().get("tab"), Some(&tab));
        }
        worker.join().unwrap();
        let (yppxy, requests) = ctlcore::serve(&yppxy_dir, "yppxy-right").unwrap();
        let listing =
            Json::parse(&do_tool_in(&sources, "yppxy_list", &Json::Null).unwrap()).unwrap();
        assert_eq!(listing.get("running").unwrap().as_array().unwrap().len(), 2);
        let ambiguous = do_tool_in(&sources, "yppxy_tasks", &Json::Null).unwrap_err();
        assert!(ambiguous.contains("suite-left") && ambiguous.contains("yppxy-right"));
        let args = Json::obj(vec![
            ("target", Json::Str("right".into())),
            ("tab", Json::Num(0.0)),
        ]);
        assert!(
            do_tool_in(&sources, "yppxy_tasks", &args)
                .unwrap_err()
                .contains("only supported by suite")
        );
        assert!(matches!(
            requests.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        // Omitting tab preserves the standalone tool protocol.
        let worker = std::thread::spawn(move || {
            let req = requests
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert!(req.args.get("tab").is_none());
            req.reply_ok(Json::Bool(true));
        });
        assert_eq!(
            do_tool_in(
                &sources,
                "yppxy_tasks",
                &Json::obj(vec![("target", Json::Str("right".into()))])
            )
            .unwrap(),
            "true"
        );
        worker.join().unwrap();
        drop((suite, yppxy));
        std::fs::remove_dir(yppxy_dir).unwrap();
        std::fs::remove_dir(suite_dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn tools_list_includes_the_schedule_verbs() {
        let defs = tool_defs();
        let tools = defs.as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t.get_str("name")).collect();
        for expected in [
            "yppxy_list",
            "yppxy_tasks",
            "yppxy_set",
            "yppxy_add",
            "yppxy_link",
            "yppxy_save",
            "yppxy_assign_list",
            "yppxy_assign_get",
            "yppxy_assign_fields",
            "yppxy_assign_add",
            "yppxy_assign_set",
            "yppxy_assign_del",
            "yppxy_resource_list",
            "yppxy_resource_get",
            "yppxy_resource_add",
            "yppxy_resource_set",
            "yppxy_resource_del",
            "yppxy_level_all",
            "yppxy_level_clear",
            "yppxy_level_overallocations",
            "yppxy_cal_list",
            "yppxy_cal_get",
            "yppxy_cal_day",
            "yppxy_cal_add",
            "yppxy_cal_set",
            "yppxy_cal_exception_set",
            "yppxy_cal_exception_del",
            "yppxy_cal_workweek_set",
            "yppxy_cal_workweek_del",
            "yppxy_cal_del",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        for t in tools {
            assert_eq!(
                t.get("inputSchema").unwrap().get_str("type"),
                Some("object")
            );
        }
    }

    #[test]
    fn task_tools_take_fields_and_yppxy_fields_lists_them() {
        assert_eq!(tool_verb("yppxy_fields"), Some("task.fields"));
        assert_eq!(tool_verb("yppxy_nope"), None);
        for (name, verb) in [
            ("yppxy_assign_list", "assign.list"),
            ("yppxy_assign_get", "assign.get"),
            ("yppxy_assign_fields", "assign.fields"),
            ("yppxy_assign_add", "assign.add"),
            ("yppxy_assign_set", "assign.set"),
            ("yppxy_assign_del", "assign.del"),
            ("yppxy_resource_list", "resource.list"),
            ("yppxy_resource_get", "resource.get"),
            ("yppxy_resource_add", "resource.add"),
            ("yppxy_resource_set", "resource.set"),
            ("yppxy_resource_del", "resource.del"),
            ("yppxy_level_all", "level.all"),
            ("yppxy_level_clear", "level.clear"),
            ("yppxy_level_overallocations", "level.overallocations"),
            ("yppxy_cal_list", "cal.list"),
            ("yppxy_cal_get", "cal.get"),
            ("yppxy_cal_day", "cal.day"),
            ("yppxy_cal_add", "cal.add"),
            ("yppxy_cal_set", "cal.set"),
            ("yppxy_cal_exception_set", "cal.exception.set"),
            ("yppxy_cal_exception_del", "cal.exception.del"),
            ("yppxy_cal_workweek_set", "cal.workweek.set"),
            ("yppxy_cal_workweek_del", "cal.workweek.del"),
            ("yppxy_cal_del", "cal.del"),
        ] {
            assert_eq!(tool_verb(name), Some(verb));
        }
        let defs = tool_defs();
        for tool in defs.as_array().unwrap() {
            let name = tool.get_str("name").unwrap();
            if name != "yppxy_list" {
                assert!(tool_verb(name).is_some(), "{name} forwards nowhere");
            }
            let props = tool.get("inputSchema").unwrap().get("properties").unwrap();
            let verb = tool_verb(name);
            let assign = matches!(
                verb,
                Some("assign.list" | "assign.get" | "assign.add" | "assign.set")
            );
            let takes = assign
                || matches!(
                    verb,
                    Some(
                        "task.list"
                            | "task.get"
                            | "task.set"
                            | "task.add"
                            | "link.add"
                            | "link.del"
                            | "find"
                    )
                );
            match props.get("fields") {
                Some(f) if takes => {
                    assert_eq!(f.get_str("type"), Some("array"), "{name}");
                    assert_eq!(f.get("items").unwrap().get_str("type"), Some("string"));
                    // Each points to the tool that lists its own field names.
                    let desc = f.get_str("description").unwrap();
                    let lister = if assign {
                        "yppxy_assign_fields"
                    } else {
                        "yppxy_fields"
                    };
                    assert!(desc.contains(lister), "{name}: {desc}");
                    assert_eq!(desc.contains("yppxy_assign_fields"), assign, "{name}");
                    // A field's work is minutes; the assign arguments are hours.
                    assert!(
                        desc.contains("work and delay in minutes") || !assign,
                        "{name}"
                    );
                }
                None if !takes => {}
                other => panic!("{name}: fields {other:?}"),
            }
        }
    }

    /// The input schema of tool `name`.
    fn schema_of(name: &str) -> Json {
        tool_defs()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t.get_str("name") == Some(name))
            .unwrap_or_else(|| panic!("no tool {name}"))
            .get("inputSchema")
            .unwrap()
            .clone()
    }

    fn prop_of<'a>(schema: &'a Json, prop: &str) -> &'a Json {
        schema.get("properties").unwrap().get(prop).unwrap()
    }

    fn types_of(schema: &Json, prop: &str) -> Vec<String> {
        match prop_of(schema, prop).get("type").unwrap() {
            Json::Str(ty) => vec![ty.clone()],
            Json::Arr(tys) => tys.iter().map(|t| t.as_str().unwrap().into()).collect(),
            other => panic!("{prop}: type {other:?}"),
        }
    }

    fn required_of(schema: &Json) -> Vec<String> {
        let required = schema.get("required").unwrap().as_array().unwrap();
        required
            .iter()
            .map(|r| r.as_str().unwrap().into())
            .collect()
    }

    #[test]
    fn every_required_field_is_a_declared_property() {
        let defs = tool_defs();
        let tools = defs.as_array().unwrap();
        for t in tools {
            let schema = t.get("inputSchema").unwrap();
            let props: Vec<&str> = match schema.get("properties") {
                Some(Json::Obj(pairs)) => pairs.iter().map(|(k, _)| k.as_str()).collect(),
                _ => Vec::new(),
            };
            for r in required_of(schema) {
                assert!(
                    props.contains(&r.as_str()),
                    "{}: required '{r}' is not a property",
                    t.get_str("name").unwrap_or("?")
                );
            }
        }
        let by = |name: &str| {
            tools
                .iter()
                .find(|t| t.get_str("name") == Some(name))
                .map(|t| required_of(t.get("inputSchema").unwrap()))
                .unwrap()
        };
        assert_eq!(by("yppxy_cal_exception_set"), ["calendar", "from", "to"]);
        assert_eq!(
            by("yppxy_cal_workweek_set"),
            ["calendar", "from", "to", "week"]
        );
    }

    #[test]
    fn assign_tools_take_the_types_the_verbs_accept() {
        let list = schema_of("yppxy_assign_list");
        assert_eq!(types_of(&list, "uid"), ["integer"]);
        // `uid` here filters by task, unlike the other assign tools.
        let task_uid = prop_of(&list, "uid").get_str("description").unwrap();
        assert!(task_uid.contains("yppxy_tasks"), "{task_uid}");
        assert_eq!(types_of(&list, "resource"), ["integer", "string"]);
        assert!(required_of(&list).is_empty());
        assert!(required_of(&schema_of("yppxy_assign_fields")).is_empty());
        for name in ["yppxy_assign_get", "yppxy_assign_set", "yppxy_assign_del"] {
            let schema = schema_of(name);
            assert_eq!(types_of(&schema, "uid"), ["integer"], "{name}");
            let own = prop_of(&schema, "uid").get_str("description").unwrap();
            assert!(own.contains("yppxy_assign_list"), "{name}: {own}");
            assert_eq!(required_of(&schema), ["uid"], "{name}");
        }
        let add = schema_of("yppxy_assign_add");
        assert_eq!(types_of(&add, "task"), ["integer"]);
        assert_eq!(types_of(&add, "resource"), ["integer", "string"]);
        assert_eq!(required_of(&add), ["task", "resource"]);
        let set = schema_of("yppxy_assign_set");
        for schema in [&add, &set] {
            assert_eq!(types_of(schema, "units"), ["number", "string"]);
            assert_eq!(types_of(schema, "work"), ["number", "string"]);
        }
        assert_eq!(types_of(&set, "delay"), ["number", "string"]);
        for hours in ["overtime_work", "actual_work"] {
            assert_eq!(types_of(&set, hours), ["number", "string"], "{hours}");
        }
        assert_eq!(types_of(&set, "contour"), ["string", "integer"]);
        assert!(prop_of(&set, "contour").get("enum").is_none());
        assert_eq!(
            types_of(&set, "percent_work_complete"),
            ["integer", "string"]
        );
        // The verb reads the letter in either case, so no enum narrows it.
        assert_eq!(types_of(&set, "rate_table"), ["string"]);
        assert!(prop_of(&set, "rate_table").get("enum").is_none());
    }

    #[test]
    fn assign_tool_forwards_to_its_verb() {
        let root = std::env::temp_dir().join(format!("yppxy-mcp-assign-{}", std::process::id()));
        let suite_dir = root.join("suite");
        let sources = [Source {
            dir: &suite_dir,
            app: "suite",
        }];
        let (suite, requests) = ctlcore::serve(&suite_dir, "suite-assign").unwrap();
        let args = Json::obj(vec![
            ("uid", Json::Num(7.0)),
            ("units", Json::Str("50%".into())),
            ("fields", Json::Arr(vec![Json::Str("Actual Work".into())])),
            ("tab", Json::Num(1.0)),
        ]);
        let sent = args.clone();
        let reply = Json::obj(vec![("uid", Json::Num(7.0)), ("units", Json::Num(0.5))]);
        let answer = reply.clone();
        let worker = std::thread::spawn(move || {
            let req = requests
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert_eq!(req.verb, "assign.set");
            assert_eq!(req.args, sent);
            req.reply_ok(answer);
        });
        let result = do_tool_in(&sources, "yppxy_assign_set", &args).unwrap();
        worker.join().unwrap();
        assert_eq!(Json::parse(&result).unwrap(), reply);
        drop(suite);
        std::fs::remove_dir(suite_dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn descriptions_carry_no_source_indentation() {
        // A string broken across lines without a trailing `\` keeps the next
        // line's indentation, which tools/list would send as it is.
        let defs = tool_defs().to_string();
        assert!(!defs.contains("  "), "{defs}");
    }

    #[test]
    fn set_takes_the_task_mode_as_a_boolean() {
        let defs = tool_defs();
        let set = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t.get_str("name") == Some("yppxy_set"))
            .unwrap();
        let props = set.get("inputSchema").unwrap().get("properties").unwrap();
        assert_eq!(
            props.get("manual").unwrap().get_str("type"),
            Some("boolean")
        );
    }

    #[test]
    fn unknown_tool_is_reported() {
        let err = do_tool("yppxy_nonesuch", &Json::obj(vec![])).unwrap_err();
        assert!(err.contains("unknown tool"));
    }
}

//! `suite --mcp` over stdio (#2327): the real binary, a stand-in suite (a
//! ctlcore server in a scratch config root) answering its calls, and the
//! error a call gets with no suite running. Also `suite install skill`
//! into a scratch home. Nothing here reaches a display or the real config.

use ctlcore::json::Json;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("suite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn suite() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_suite"));
    cmd.env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("AGWINTERM_SESSION_ID");
    cmd
}

/// `suite --mcp` under config root `root`, spoken to a line at a time.
struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: i64,
}

impl Mcp {
    fn start(root: &Path) -> Self {
        let mut child = suite()
            .arg("--mcp")
            .env("DOCXY_CONFIG_DIR", root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("run suite --mcp");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            input,
            output,
            next: 1,
        }
    }

    fn request(&mut self, method: &str, params: Option<Json>) -> Json {
        let id = self.next;
        self.next += 1;
        let mut fields = vec![
            ("jsonrpc", Json::Str("2.0".into())),
            ("id", Json::Num(id as f64)),
            ("method", Json::Str(method.into())),
        ];
        if let Some(p) = params {
            fields.push(("params", p));
        }
        writeln!(self.input, "{}", Json::obj(fields)).unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let reply = Json::parse(line.trim()).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(reply.get("id").and_then(Json::as_i64), Some(id), "{line}");
        reply
            .get("result")
            .cloned()
            .unwrap_or_else(|| panic!("{line}"))
    }

    /// `tools/call`: the result's text, and whether it is an error.
    fn call(&mut self, tool: &str, args: Json) -> (String, bool) {
        let result = self.request(
            "tools/call",
            Some(Json::obj(vec![
                ("name", Json::Str(tool.into())),
                ("arguments", args),
            ])),
        );
        let text = result
            .get("content")
            .and_then(Json::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get_str("text"))
            .unwrap_or_default()
            .to_string();
        let error = result
            .get("isError")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        (text, error)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_lists_the_tools_and_forwards_calls_to_the_running_suite() {
    let root = Scratch::new("mcp");
    // A stand-in suite: the discovery file where the suite writes its own,
    // and a thread answering each verb with what it was asked.
    let (server, requests) =
        ctlcore::serve(&root.0.join("suite").join("ctl"), "suite-test").unwrap();
    let answering = std::thread::spawn(move || {
        let mut seen = Vec::new();
        while let Ok(req) = requests.recv() {
            let (verb, args) = (req.verb.clone(), req.args.clone());
            seen.push((verb.clone(), args.clone()));
            req.reply_ok(Json::obj(vec![("verb", Json::Str(verb)), ("args", args)]));
        }
        seen
    });

    let mut mcp = Mcp::start(&root.0);
    let init = mcp.request("initialize", None);
    assert_eq!(
        init.get("serverInfo").and_then(|s| s.get_str("name")),
        Some("suite")
    );

    let tools = mcp.request("tools/list", None);
    let tools = tools
        .get("tools")
        .and_then(Json::as_array)
        .unwrap()
        .to_vec();
    let find = |name: &str| {
        tools
            .iter()
            .find(|t| t.get_str("name") == Some(name))
            .unwrap_or_else(|| panic!("no {name}"))
            .clone()
    };
    for t in &tools {
        assert!(t.get("annotations").is_some(), "{t}");
    }
    let read = find("word_doc_read");
    assert_eq!(
        read.get("annotations")
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(Json::as_bool),
        Some(true)
    );
    find("sheet_cell_set");
    find("suite_tabs_list");
    find("project_tasks");
    let close = find("suite_close");
    assert_eq!(
        close
            .get("annotations")
            .and_then(|a| a.get("destructiveHint"))
            .and_then(Json::as_bool),
        Some(true)
    );

    // A read and a write reach the suite as their verbs, `target` taken
    // out of the arguments.
    let (text, error) = mcp.call(
        "word_doc_read",
        Json::obj(vec![
            ("range", Json::Str("0..2".into())),
            ("target", Json::Str("test".into())),
        ]),
    );
    assert!(!error, "{text}");
    let answer = Json::parse(&text).unwrap();
    assert_eq!(answer.get_str("verb"), Some("doc.read"));
    assert_eq!(
        answer.get("args").and_then(|a| a.get_str("range")),
        Some("0..2")
    );
    assert!(answer.get("args").unwrap().get("target").is_none());
    let (text, error) = mcp.call(
        "word_doc_insert",
        Json::obj(vec![
            ("at", Json::Num(0.)),
            ("text", Json::Str("Hello".into())),
        ]),
    );
    assert!(!error, "{text}");
    assert_eq!(
        Json::parse(&text).unwrap().get_str("verb"),
        Some("doc.insert")
    );

    // The suite goes: a call says so, and nothing is started.
    drop(server);
    let (text, error) = mcp.call("suite_tabs_list", Json::obj(vec![]));
    assert!(error);
    assert_eq!(text, "the suite is not running: start it, then try again");
    drop(mcp);
    let seen = answering.join().unwrap();
    let verbs: Vec<&str> = seen.iter().map(|(v, _)| v.as_str()).collect();
    assert_eq!(verbs, ["doc.read", "doc.insert"]);
}

#[test]
fn install_skill_writes_the_skill_without_a_window() {
    let home = Scratch::new("skill-home");
    let out = suite()
        .args(["install", "skill"])
        .env("HOME", &home.0)
        .env_remove("USERPROFILE")
        .output()
        .expect("run suite install skill");
    assert!(out.status.success(), "{out:?}");
    let skill = home
        .0
        .join(".claude")
        .join("skills")
        .join("suite")
        .join("SKILL.md");
    let text = std::fs::read_to_string(&skill).unwrap();
    assert!(text.starts_with("---\nname: suite\n"), "{text}");
    for tool in [
        "suite_tabs_list",
        "word_doc_read",
        "sheet_cell_set",
        "project_tasks",
    ] {
        assert!(text.contains(&format!("`{tool}`")), "{tool} missing");
    }
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("installed suite agent skill"), "{said}");
}

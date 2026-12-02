//! The format a UI test is written in, and its parser.
//!
//! A script is a plain text file of cases. Each case names itself, drives the
//! app with the verbs of `suite/docxy/src/harness.rs`, and states what it
//! expects — of the picture, in the vocabulary of [`crate::expect`], and of the
//! app's own reported state.
//!
//! ```text
//! # sales.uit — the drag-to-select regressions
//!
//! test drag-to-select does not fill
//!   open fixtures/basic.xlsx
//!   drag A1 -> C5
//!   assert range is A1:C5
//!   assert no fill preview
//!   shot cell:A1:C5
//!   assert border A1:C5 solid teal
//! ```
//!
//! [`parse_script`] is a **pure function over the text**: no app, no window, no
//! files. That is deliberate and is what the plan's "keep the decisions in pure
//! free functions" means here — every accepted and rejected form is a unit
//! test, and a script with a typo in it fails in milliseconds rather than after
//! a cold `suite.exe` has drawn its first frame.
//!
//! ## What the parser refuses, and why it refuses it here
//!
//! Region names are checked at parse time ([`validate_region`]), unlike the
//! single-shot `uiharness assert` path, which deliberately lets the app answer
//! for a typo'd region. The difference is what the reader is doing: a person
//! typing one assertion at a prompt gets the app's answer immediately, while a
//! script is a batch — finding out on step 9 of case 3 that step 1 named
//! `grd` costs a whole launch. So a script is checked whole, before anything
//! starts.
//!
//! ## Steps
//!
//! | Step | Drives |
//! |---|---|
//! | `open <path>` | the file, resolved against the script's own directory |
//! | `open copy:<path>` | a private copy of that file in the run directory |
//! | `open copy:"<path>" as <name>` | a distinct named copy of a fixture; the quoted source may contain ` as ` |
//! | `call <verb> <json-object>` | a verb with its verbatim JSON payload, parsed before launch |
//! | `click <cell> [shift] [double] [ctrl]` | the cell's click handler (`ctrl` adds an area) |
//! | `drag <from> -> <to> [ctrl]` | press, one move per cell crossed, release (`ctrl` adds an area) |
//! | `type <text>` | one key event per character |
//! | `key <k> [k…]` | those keys, in order |
//! | `select chart <n>` | the press on a chart card |
//! | `focus <field>` | the click on a reference field |
//! | `snapshot <range>` | remembers those cells, for `assert cells unchanged` |
//! | `shot <region>` | files a PNG of the region |
//! | `assert …` | see below |
//! | `native-dialog cancel` | (Windows) finds the suite's native dialog, holds it, cancels it |
//! | `native-dialog open <path>` | (Windows) the same, typing the path (as `open` takes it) and pressing OK |
//! | `window click <region>` | (Windows) a left click posted to the suite's window as window messages |
//!
//! `native-dialog` and `window click` act from outside the process
//! ([`crate::native_dialog`], #2195): while Open's picker is up the control
//! pump answers nothing, and a harness verb's pointer input runs inside the
//! pump's task, never from a window message as a real click does.
//!
//! ## Terminal scripts (#1204)
//!
//! A script whose first line is `terminal <docxy|xlsxy|yppxy> [args…]`
//! drives that terminal editor in a pseudo-terminal ([`crate::term`]): each
//! `open` starts the editor on the file, `call real-key`, `real-type` and
//! `pointer-click` write real key and mouse bytes into its terminal, and every
//! other `call` is the editor's own control verb. Its steps are `open`,
//! `call`, `call-error` and `assert reply.<path>`; anything that reads the
//! suite's window or state is refused here.
//!
//! ## Format plugins
//!
//! A suite script may start with `plugin <name>` lines (before its first
//! case): the runner copies each named library (`yppx_fixture`, the test
//! fixture `projcore/tests/plugin_fixture` builds) from beside the harness
//! into the sandbox's `docxy/plugins/` before it launches the suite, which
//! loads the format plugins there at start ([`crate::launch::install_plugins`]).
//!
//! ## Extension plugins
//!
//! A suite script may start with `ext-plugin <name>` lines (#2330): the runner
//! copies each named Rust library (`docxy_ext_fixture`, which
//! `suite/ext_fixture_plugin` builds beside the suite) into the sandbox's
//! `ext-plugins/`, the folder every harness launch points the suite's
//! `DOCXY_EXT_PLUGIN_DIR` at ([`crate::launch::install_ext_plugins`]). A
//! script without the lines starts the suite with that folder empty.
//!
//! ## Help manuals
//!
//! A suite script may start with `manual <editor> <dir>` lines (before its
//! first case; `editor` is `word`, `excel` or `project`, `dir` a manual
//! bundle relative to the script, e.g. `../../helpdocs/tests/fixture/word`):
//! the runner copies the bundle into the sandbox's `docxy/manual/<editor>/`
//! before it launches the suite (#1855), the only place a harness instance
//! reads a manual from ([`crate::launch::install_manuals`]).
//!
//! ## Start screen
//!
//! A suite script may start with a `start screen` line (before its first
//! case): the suite then starts with no tab and the File > New page up
//! (#806) instead of the sample document every other script begins with. The
//! runner puts a marker in the sandbox before it launches
//! ([`crate::launch::request_start_screen`]).
//!
//! ## Test extension
//!
//! A suite script may start with an `ext fixture` line (before its first
//! case): the suite then draws Mail tabs with its built-in test extension, an
//! embedded read-only document view (#1873). `ext fixture ribbon` is the same
//! extension describing its ribbon to the suite (#1870). The runner puts a
//! marker in the sandbox before it launches
//! ([`crate::launch::request_ext_fixture`]).
//!
//! ## Operating systems
//!
//! A script may start with an `os <name> [name…]` line (before its first
//! case; names `windows`, `linux`, `macos`): it runs only there. Elsewhere
//! `uiharness run` reports it skipped without launching anything, and the
//! sweep (`scripts/ui-linux-sweep.py`) skips it (#2195).
//!
//! ## Assertions
//!
//! | Assertion | Reads |
//! |---|---|
//! | `border A1:C5 solid teal` | the pixels ([`crate::expect`]) |
//! | `no border H20 teal` | the pixels |
//! | `<key> is [not] [exactly] <value>` | one key of the app's state reply |
//! | `<key> is [not] {<verb>.<path>}` | that key against a field of the verb's last reply in the case |
//! | `cell B2 is [not] [exactly] <text>` | what that cell shows |
//! | `no fill preview` | `filling` and `fill_preview` together |
//! | `cells unchanged` | every cell of the last `snapshot` |
//!
//! `no fill preview` and `cells unchanged` are the two phrases from the plan's
//! own example script. They are not sugar for one state key: an auto-fill that
//! ran leaves `filling` false again afterwards and only the *cells* show it,
//! and a fill that is merely armed shows in `fill_preview` while no cell has
//! changed yet. Asking for one of those and not the other is how the original
//! regression got through.

use crate::expect::{BorderExpect, parse_border};
pub use crate::term::TerminalSpec;
use ctlcore::json::Json;

/// One parsed script.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// `terminal <app> [args…]`: the script drives that terminal editor in a
    /// pseudo-terminal ([`crate::term`]) rather than the suite (#1204).
    pub terminal: Option<TerminalSpec>,
    /// `plugin <name>` lines: the format plugins the suite starts with
    /// ([`crate::launch::install_plugins`]).
    pub plugins: Vec<String>,
    /// `ext-plugin <name>` lines: the extension plugins the suite starts with
    /// ([`crate::launch::install_ext_plugins`], #2330).
    pub ext_plugins: Vec<String>,
    /// A `start screen` line: the suite starts with no tab (#806).
    pub start_screen: bool,
    /// An `ext fixture` line: Mail tabs are the test extension's (#1873).
    pub ext_fixture: bool,
    /// The line was `ext fixture ribbon`: the test extension describes its
    /// ribbon to the suite (#1870).
    pub ext_fixture_ribbon: bool,
    /// `manual <editor> <dir>` lines: the help manuals the suite starts with
    /// (#1855), `dir` relative to the script ([`crate::launch::install_manuals`]).
    pub manuals: Vec<Manual>,
    /// An `os <name>…` line: the only systems the script runs on (#2195);
    /// `None` runs everywhere. Names from [`OS_NAMES`].
    pub os: Option<Vec<String>>,
    pub cases: Vec<Case>,
}

/// The names an `os` line takes (#2195).
pub const OS_NAMES: [&str; 3] = ["windows", "linux", "macos"];

/// This system's name in an `os` line.
pub const fn this_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

impl Script {
    /// Whether the script runs on `os` (one of [`OS_NAMES`]).
    pub fn runs_on(&self, os: &str) -> bool {
        self.os
            .as_ref()
            .is_none_or(|names| names.iter().any(|n| n == os))
    }
}

/// A `manual <editor> <dir>` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manual {
    /// `word`, `excel` or `project`.
    pub editor: String,
    /// The bundle's directory, relative to the script.
    pub dir: String,
}

/// The editors a help manual is published for (#1022).
pub const MANUAL_EDITORS: [&str; 3] = ["word", "excel", "project"];

/// One test case: a name and the steps under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub name: String,
    /// The 1-based line its `test` header is on, for a message.
    pub line: usize,
    pub steps: Vec<Step>,
}

/// One step, with the line it came from so a failure can quote the script.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub line: usize,
    /// The step as written, comment and indentation stripped.
    pub source: String,
    pub action: Action,
}

/// What a step does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Open a file. The path is as written; the runner resolves it against the
    /// script's directory, so a case cannot be made to depend on the working
    /// directory it was run from.
    Open(String),
    /// Copy a fixture into the run sandbox before opening it.
    OpenCopy(String),
    /// Copy a fixture under a unique plain filename before opening it.
    OpenCopyAs {
        path: String,
        name: String,
    },
    /// Raw control request with an object payload, parsed before launch.
    Call {
        verb: String,
        args: Json,
    },
    /// Assert that a control request is refused with a particular message.
    CallError {
        verb: String,
        args: Json,
        message: String,
    },
    Click {
        cell: String,
        shift: bool,
        double: bool,
        /// Ctrl held: the click adds an area to the selection (#670).
        ctrl: bool,
    },
    Drag {
        from: String,
        to: String,
        /// Ctrl held: the sweep adds an area (#670).
        ctrl: bool,
    },
    Type(String),
    Key(Vec<String>),
    SelectChart(usize),
    FocusField(String),
    /// Remember the cells of a range, for a later `assert cells unchanged`.
    Snapshot {
        range: String,
        cells: Vec<String>,
    },
    /// File a PNG of a region.
    Shot(String),
    Assert(Assertion),
    /// Answer the suite's native dialog from outside the process (#2195):
    /// cancel it (`None`), or type the file an `open` step would open (an
    /// `Open`, `OpenCopy` or `OpenCopyAs`) and press OK.
    NativeDialog(Option<Box<Action>>),
    /// A left click on a region posted to the suite's window as window
    /// messages (#2195).
    WindowClick(String),
}

impl Action {
    /// The file a step opens, as written: an `open` step's path, or the one a
    /// `native-dialog open` types into the dialog (#2195). `None` for any
    /// other step.
    pub fn opened_path(&self) -> Option<&str> {
        match self {
            Action::Open(path) | Action::OpenCopy(path) | Action::OpenCopyAs { path, .. } => {
                Some(path)
            }
            Action::NativeDialog(Some(open)) => open.opened_path(),
            _ => None,
        }
    }
}

/// What a step asserts.
#[derive(Debug, Clone, PartialEq)]
pub enum Assertion {
    /// A border expectation, read from the region's pixels.
    Border(Box<BorderExpect>),
    /// One key of the app's state reply.
    State {
        key: String,
        negated: bool,
        /// `is exactly`: compared as written, case and spaces included.
        exact: bool,
        value: String,
    },
    /// What a cell shows.
    Cell {
        cell: String,
        negated: bool,
        exact: bool,
        value: String,
    },
    /// No fill is armed and none is previewed.
    NoFillPreview,
    /// Every cell of the last `snapshot` still holds what it held.
    CellsUnchanged,
}

/// A parse failure, with the line it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    /// 1-based; 0 when the complaint is about the file as a whole.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            f.write_str(&self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for ScriptError {}

fn err(line: usize, message: impl Into<String>) -> ScriptError {
    ScriptError {
        line,
        message: message.into(),
    }
}

/// The steps a script may use, for an error message.
const STEP_WORDS: &str = "open, call, click, drag, type, key, select chart, focus, snapshot, \
                          shot, assert, native-dialog, window click";

/// The first case name two of `scripts` share, as a message naming both files.
///
/// ⚠️ [`parse_script`] refuses a repeated `test` name, but only within the file
/// it is parsing — and a run's evidence is filed under `<case>/<line>-<region>`
/// with no room for which file the case came from. So `uiharness run a.uit
/// b.uit`, where both hold a case called `smoke`, would have b's captures land
/// on a's, and a's failing step would point at a picture of the other case's
/// window. Checked over the whole run, before anything is launched, for the
/// same reason parsing is: a name clash costs milliseconds rather than a cold
/// start.
pub fn duplicate_case(scripts: &[(String, &Script)]) -> Option<String> {
    // Compared as slugs, not as written: the evidence directory is
    // `slug(case.name)`, so `smoke case` and `smoke-case` are two accepted
    // names that file their captures in one place. Comparing the spellings
    // would wave them through.
    let mut seen: Vec<(String, &str, &str)> = Vec::new();
    for (file, script) in scripts {
        for case in &script.cases {
            let key = crate::run::slug(&case.name);
            match seen.iter().find(|(slug, _, _)| *slug == key) {
                Some((_, first_name, first_file)) if *first_name == case.name => {
                    return Some(format!(
                        "both {first_file} and {file} have a case called '{}'; their captures                          would land on top of each other",
                        case.name
                    ));
                }
                Some((_, first_name, first_file)) => {
                    return Some(format!(
                        "'{first_name}' in {first_file} and '{}' in {file} both file their                          evidence under '{key}'; their captures would land on top of each other",
                        case.name
                    ));
                }
                None => seen.push((key, &case.name, file)),
            }
        }
    }
    None
}

/// Parse a whole script.
///
/// Pure. Blank lines are skipped and a `#` starts a comment to end of line,
/// except inside `type`/`call` steps (whose payloads are verbatim) and a six-digit colour
/// in a border assertion such as `#2f6fdb`.
pub fn parse_script(text: &str) -> Result<Script, ScriptError> {
    let mut cases: Vec<Case> = Vec::new();
    let mut terminal: Option<TerminalSpec> = None;
    let mut plugins: Vec<String> = Vec::new();
    let mut ext_plugins: Vec<String> = Vec::new();
    let mut start_screen = false;
    let mut ext_fixture = false;
    let mut ext_fixture_ribbon = false;
    let mut manuals: Vec<Manual> = Vec::new();
    let mut os: Option<Vec<String>> = None;
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let (head, rest) = split_word(raw.trim());
        // `type` and `call` keep their payloads verbatim. Decided from the
        // first word, before trimming, so the rule is one place.
        let verbatim = head.eq_ignore_ascii_case("type") || head.eq_ignore_ascii_case("call");
        // A colour can only appear in a *border* assertion, so that is the only
        // place `#rrggbb` outranks a comment. Narrower than "any assert": the
        // other forms take a value that is prose, so `assert range is A1:C5
        // #decade later` would otherwise keep `#decade` and fail on a line its
        // author believes they commented out.
        let colors = head.eq_ignore_ascii_case("assert") && names_a_border(rest);
        let stripped = if verbatim {
            raw.trim().to_string()
        } else {
            strip_comment(raw, colors).trim().to_string()
        };
        if stripped.is_empty() {
            continue;
        }
        let (head, rest) = if verbatim {
            (head, rest)
        } else {
            split_word(&stripped)
        };
        let (head, rest) = (head.to_string(), rest.to_string());

        if head.eq_ignore_ascii_case("terminal") {
            if !cases.is_empty() || terminal.is_some() {
                return Err(err(
                    line,
                    "'terminal' is the script's first line, and there is one",
                ));
            }
            terminal = Some(parse_terminal(&rest, line)?);
            continue;
        }

        if head.eq_ignore_ascii_case("plugin") {
            if !cases.is_empty() {
                return Err(err(line, "'plugin' lines come before the first case"));
            }
            let name = parse_plugin(&rest, line)?;
            if plugins.contains(&name) {
                return Err(err(line, format!("the plugin '{name}' is named twice")));
            }
            plugins.push(name);
            continue;
        }

        if head.eq_ignore_ascii_case("ext-plugin") {
            if !cases.is_empty() {
                return Err(err(line, "'ext-plugin' lines come before the first case"));
            }
            let name = parse_ext_plugin(&rest, line)?;
            if ext_plugins.contains(&name) {
                return Err(err(
                    line,
                    format!("the extension plugin '{name}' is named twice"),
                ));
            }
            ext_plugins.push(name);
            continue;
        }

        if head.eq_ignore_ascii_case("manual") {
            if !cases.is_empty() {
                return Err(err(line, "'manual' lines come before the first case"));
            }
            let m = parse_manual(&rest, line)?;
            if manuals.iter().any(|o| o.editor == m.editor) {
                return Err(err(line, format!("the {} manual is named twice", m.editor)));
            }
            manuals.push(m);
            continue;
        }

        if head.eq_ignore_ascii_case("os") {
            if !cases.is_empty() {
                return Err(err(line, "'os' comes before the first case"));
            }
            if os.is_some() {
                return Err(err(line, "there is one 'os' line"));
            }
            os = Some(parse_os(&rest, line)?);
            continue;
        }

        if head.eq_ignore_ascii_case("start") {
            if !rest.eq_ignore_ascii_case("screen") {
                return Err(err(line, "the only 'start' line is 'start screen'"));
            }
            if !cases.is_empty() {
                return Err(err(line, "'start screen' comes before the first case"));
            }
            if start_screen {
                return Err(err(line, "'start screen' is named twice"));
            }
            start_screen = true;
            continue;
        }

        if head.eq_ignore_ascii_case("ext") {
            let mut words = rest.split_whitespace();
            let ribbon = match (words.next(), words.next(), words.next()) {
                (Some(f), None, None) if f.eq_ignore_ascii_case("fixture") => false,
                (Some(f), Some(r), None)
                    if f.eq_ignore_ascii_case("fixture") && r.eq_ignore_ascii_case("ribbon") =>
                {
                    true
                }
                _ => {
                    return Err(err(
                        line,
                        "the only 'ext' lines are 'ext fixture' and 'ext fixture ribbon'",
                    ));
                }
            };
            if !cases.is_empty() {
                return Err(err(line, "'ext fixture' comes before the first case"));
            }
            if ext_fixture {
                return Err(err(line, "'ext fixture' is named twice"));
            }
            ext_fixture = true;
            ext_fixture_ribbon = ribbon;
            continue;
        }

        if head.eq_ignore_ascii_case("test") {
            let name = rest.trim();
            if name.is_empty() {
                return Err(err(line, "'test' needs a name: 'test what it must do'"));
            }
            if cases.iter().any(|c| c.name == name) {
                return Err(err(
                    line,
                    format!(
                        "a second case is also called '{name}'; their captures would \
                         land on top of each other"
                    ),
                ));
            }
            cases.push(Case {
                name: name.to_string(),
                line,
                steps: Vec::new(),
            });
            continue;
        }

        let action = parse_step(&head, &rest, line)?;
        match cases.last_mut() {
            Some(c) => c.steps.push(Step {
                line,
                source: stripped,
                action,
            }),
            None => {
                return Err(err(
                    line,
                    format!("'{head}' is outside any case; start one with 'test <name>'"),
                ));
            }
        }
    }
    if cases.is_empty() {
        return Err(err(
            0,
            "this script has no cases; start one with 'test <name>'",
        ));
    }
    if let Some(c) = cases.iter().find(|c| c.steps.is_empty()) {
        return Err(err(c.line, format!("the case '{}' has no steps", c.name)));
    }
    if terminal.is_some() && !plugins.is_empty() {
        return Err(err(
            0,
            "'plugin' installs a format plugin for the suite; a terminal script has none",
        ));
    }
    if terminal.is_some() && !ext_plugins.is_empty() {
        return Err(err(
            0,
            "'ext-plugin' installs an extension plugin for the suite; a terminal script has none",
        ));
    }
    if terminal.is_some() && !manuals.is_empty() {
        return Err(err(
            0,
            "'manual' installs a help manual for the suite; a terminal script has none",
        ));
    }
    if terminal.is_some() && ext_fixture {
        return Err(err(
            0,
            "'ext fixture' is the suite's; a terminal script has none",
        ));
    }
    if terminal.is_some() && start_screen {
        return Err(err(
            0,
            "'start screen' is the suite's; a terminal script has none",
        ));
    }
    if terminal.is_some() {
        for step in cases.iter().flat_map(|c| &c.steps) {
            if !terminal_step(&step.action) {
                return Err(err(
                    step.line,
                    format!(
                        "'{}' needs the suite; a terminal script's steps are {TERMINAL_STEP_WORDS}",
                        step.source
                    ),
                ));
            }
        }
    }
    Ok(Script {
        terminal,
        plugins,
        ext_plugins,
        start_screen,
        ext_fixture,
        ext_fixture_ribbon,
        manuals,
        os,
        cases,
    })
}

/// `os <name> [name…]`: one or more of [`OS_NAMES`], each once.
fn parse_os(rest: &str, line: usize) -> Result<Vec<String>, ScriptError> {
    let names = OS_NAMES.join(", ");
    let mut out: Vec<String> = Vec::new();
    for word in rest.split_whitespace() {
        let w = word.to_ascii_lowercase();
        if !OS_NAMES.contains(&w.as_str()) {
            return Err(err(
                line,
                format!("'{word}' is not an operating system: they are {names}"),
            ));
        }
        if out.contains(&w) {
            return Err(err(line, format!("'{w}' is named twice")));
        }
        out.push(w);
    }
    if out.is_empty() {
        return Err(err(
            line,
            format!("'os' needs one or more of {names}, e.g. 'os windows'"),
        ));
    }
    Ok(out)
}

/// `manual <editor> <dir>`: one of [`MANUAL_EDITORS`] and a directory, which
/// may be quoted when it holds spaces.
fn parse_manual(rest: &str, line: usize) -> Result<Manual, ScriptError> {
    const USAGE: &str = "'manual' needs an editor and a directory, e.g. 'manual word ../../helpdocs/tests/fixture/word'";
    let (editor, dir) = split_word(rest.trim());
    if editor.is_empty() {
        return Err(err(line, USAGE));
    }
    let editor = editor.to_ascii_lowercase();
    if !MANUAL_EDITORS.contains(&editor.as_str()) {
        return Err(err(
            line,
            format!("'{editor}' has no manual: the editors are word, excel and project"),
        ));
    }
    let dir = dir.trim();
    let dir = match dir.strip_prefix('"') {
        Some(q) => q
            .strip_suffix('"')
            .ok_or_else(|| err(line, "the manual's directory has no closing quote"))?,
        None if dir.contains(char::is_whitespace) => {
            return Err(err(
                line,
                "'manual' takes one directory; quote one that holds spaces",
            ));
        }
        None => dir,
    };
    if dir.is_empty() {
        return Err(err(line, USAGE));
    }
    Ok(Manual {
        editor,
        dir: dir.to_string(),
    })
}

/// `plugin <name>`: one library stem, `yppx_` then letters, digits, `_` or
/// `-`, as the suite loads only `yppx_*` libraries.
fn parse_plugin(rest: &str, line: usize) -> Result<String, ScriptError> {
    let mut words = rest.split_whitespace();
    let name = words.next().ok_or_else(|| {
        err(
            line,
            "'plugin' needs a library name, e.g. 'plugin yppx_fixture'",
        )
    })?;
    if words.next().is_some() {
        return Err(err(line, "'plugin' takes one library name"));
    }
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !plain || !name.starts_with("yppx_") || name.len() == "yppx_".len() {
        return Err(err(
            line,
            format!(
                "'{name}' is not a format plugin's name: the suite loads `yppx_*` libraries, \
                 named here without the platform's prefix or extension (e.g. yppx_fixture)"
            ),
        ));
    }
    Ok(name.to_string())
}

/// `ext-plugin <name>`: an extension plugin's library name, `docxy_ext_*`
/// without the platform's prefix or extension (#2330).
fn parse_ext_plugin(rest: &str, line: usize) -> Result<String, ScriptError> {
    let mut words = rest.split_whitespace();
    let name = words.next().ok_or_else(|| {
        err(
            line,
            "'ext-plugin' needs a library name, e.g. 'ext-plugin docxy_ext_fixture'",
        )
    })?;
    if words.next().is_some() {
        return Err(err(line, "'ext-plugin' takes one library name"));
    }
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !plain || !name.starts_with("docxy_ext_") || name.len() == "docxy_ext_".len() {
        return Err(err(
            line,
            format!(
                "'{name}' is not an extension plugin's name: the suite loads `docxy_ext_*` \
                 libraries, named here without the platform's prefix or extension \
                 (e.g. docxy_ext_fixture)"
            ),
        ));
    }
    Ok(name.to_string())
}

/// What a terminal script may do: open a file (which starts the editor on
/// it), send verbs, and assert on their replies. Everything else reads the
/// suite's window or state.
const TERMINAL_STEP_WORDS: &str = "open, call, call-error and assert reply.<path> is …";

fn terminal_step(action: &Action) -> bool {
    match action {
        Action::Open(_)
        | Action::OpenCopy(_)
        | Action::OpenCopyAs { .. }
        | Action::Call { .. }
        | Action::CallError { .. } => true,
        Action::Assert(Assertion::State { key, .. }) => key.starts_with("reply."),
        _ => false,
    }
}

/// `terminal <app> [args…]`.
fn parse_terminal(rest: &str, line: usize) -> Result<TerminalSpec, ScriptError> {
    let mut words = rest.split_whitespace();
    let apps = crate::term::APPS.join(", ");
    let app = words
        .next()
        .ok_or_else(|| err(line, format!("'terminal' needs an editor: {apps}")))?;
    if !crate::term::APPS.contains(&app) {
        return Err(err(
            line,
            format!("'{app}' is not a terminal editor; they are {apps}"),
        ));
    }
    Ok(TerminalSpec {
        app: app.to_string(),
        args: words.map(String::from).collect(),
    })
}

/// One step's line, past its first word.
fn parse_step(head: &str, rest: &str, line: usize) -> Result<Action, ScriptError> {
    let lower = head.to_ascii_lowercase();
    let rest_trim = rest.trim();
    match lower.as_str() {
        "call" | "call-error" => {
            let (request, message) = if lower == "call-error" {
                let (request, message) = rest_trim
                    .rsplit_once(" => ")
                    .ok_or_else(|| err(line, "'call-error' needs '=> <expected message>'"))?;
                if message.trim().is_empty() {
                    return Err(err(line, "'call-error' needs an expected message"));
                }
                (request, Some(message.trim()))
            } else {
                (rest_trim, None)
            };
            let (verb, payload) = split_word(request);
            if verb.is_empty() {
                return Err(err(line, "'call' needs a verb and a JSON object"));
            }
            let args =
                Json::parse(payload).map_err(|e| err(line, format!("invalid call JSON: {e}")))?;
            if !matches!(args, Json::Obj(_)) {
                return Err(err(line, "'call' args must be a JSON object"));
            }
            match message {
                Some(message) => Ok(Action::CallError {
                    verb: verb.into(),
                    args,
                    message: message.into(),
                }),
                None => Ok(Action::Call {
                    verb: verb.into(),
                    args,
                }),
            }
        }
        "open" => {
            if rest_trim.is_empty() {
                return Err(err(line, "'open' needs a path"));
            }
            let path = unquote(rest_trim);
            if let Some(path) = path.strip_prefix("copy:") {
                if path.is_empty() {
                    return Err(err(line, "'open copy:' needs a path"));
                }
                // Only a quoted source may use `as`; otherwise a real path
                // containing those words would be parsed as a rename.
                let (source, name) = if let Some(quoted) = path.strip_prefix('"') {
                    let close = quoted
                        .find('"')
                        .ok_or_else(|| err(line, "unclosed open copy path quote"))?;
                    let source = &quoted[..close];
                    let tail = &quoted[close + 1..];
                    if tail.is_empty() {
                        (source, None)
                    } else if let Some(name) = tail.strip_prefix(" as ") {
                        (source, Some(name))
                    } else {
                        return Err(err(
                            line,
                            "expected ' as <name>' after quoted open copy path",
                        ));
                    }
                } else {
                    (path, None)
                };
                if let Some(name) = name {
                    if source.is_empty()
                        || name.is_empty()
                        || name == "."
                        || name.contains("..")
                        || name.contains('/')
                        || name.contains('\\')
                        || name.contains(':')
                    {
                        return Err(err(
                            line,
                            "'open copy:... as' needs a plain target filename",
                        ));
                    }
                    Ok(Action::OpenCopyAs {
                        path: source.into(),
                        name: name.into(),
                    })
                } else {
                    Ok(Action::OpenCopy(source.into()))
                }
            } else {
                Ok(Action::Open(path.into()))
            }
        }

        "click" => {
            let mut words = rest_trim.split_whitespace();
            let cell = words
                .next()
                .ok_or_else(|| err(line, "'click' needs a cell, e.g. 'click B2'"))?;
            let cell = validate_cell(cell).map_err(|e| err(line, e))?;
            let (mut shift, mut double, mut ctrl) = (false, false, false);
            for w in words {
                match w.to_ascii_lowercase().as_str() {
                    "shift" => shift = true,
                    "double" | "dbl" => double = true,
                    "ctrl" => ctrl = true,
                    other => {
                        return Err(err(
                            line,
                            format!("'{other}' is not a click modifier (shift, double, ctrl)"),
                        ));
                    }
                }
            }
            Ok(Action::Click {
                cell,
                shift,
                double,
                ctrl,
            })
        }

        "drag" => {
            // `drag A1 -> C5`, `drag A1 to C5` and `drag A1 C5` all read the
            // same way to someone skimming; the arrow is the one the plan's own
            // example uses.
            // A trailing `ctrl` sweeps a new area (#670).
            let mut words: Vec<&str> = rest_trim
                .split_whitespace()
                .filter(|w| *w != "->" && !w.eq_ignore_ascii_case("to"))
                .collect();
            let ctrl = words.last().is_some_and(|w| w.eq_ignore_ascii_case("ctrl"));
            if ctrl {
                words.pop();
            }
            if words.len() != 2 {
                return Err(err(
                    line,
                    "'drag' needs two cells: 'drag A1 -> C5' (then 'ctrl' to add an area)"
                        .to_string(),
                ));
            }
            Ok(Action::Drag {
                from: validate_cell(words[0]).map_err(|e| err(line, e))?,
                to: validate_cell(words[1]).map_err(|e| err(line, e))?,
                ctrl,
            })
        }

        // Verbatim between the ends: the line is trimmed on the right before it
        // gets here, so trimming the left too keeps the two symmetric.
        //
        // ⚠️ `split_word` takes off exactly ONE separator, so `type   =SUM(`
        // would otherwise type two leading spaces into the cell — which makes
        // it text rather than a formula, and the case then fails several steps
        // later for a reason that has nothing to do with the app.
        "type" => {
            let text = rest.trim_start();
            if text.is_empty() {
                return Err(err(line, "'type' needs something to type"));
            }
            Ok(Action::Type(text.to_string()))
        }

        "key" => {
            let keys: Vec<String> = rest_trim.split_whitespace().map(str::to_string).collect();
            if keys.is_empty() {
                return Err(err(line, "'key' needs a key, e.g. 'key escape'"));
            }
            Ok(Action::Key(keys))
        }

        // `select chart 0`, and `select-chart 0` for anyone who typed the verb.
        "select" | "select-chart" => {
            let mut words = rest_trim.split_whitespace().peekable();
            if lower == "select" {
                match words.next() {
                    Some(w) if w.eq_ignore_ascii_case("chart") => {}
                    Some(w) => {
                        return Err(err(
                            line,
                            format!(
                                "'select {w}' is not a step; the only one is 'select chart <n>'"
                            ),
                        ));
                    }
                    None => return Err(err(line, "'select' needs 'chart <n>'")),
                }
            }
            let n = words
                .next()
                .ok_or_else(|| err(line, "'select chart' needs an index; they count from 0"))?;
            let idx: usize = n.parse().map_err(|_| {
                err(
                    line,
                    format!("'{n}' is not a chart index (they count from 0)"),
                )
            })?;
            if let Some(extra) = words.next() {
                return Err(err(
                    line,
                    format!("'{extra}' is not part of 'select chart'"),
                ));
            }
            Ok(Action::SelectChart(idx))
        }

        "focus" | "focus-field" => {
            if rest_trim.is_empty() {
                return Err(err(
                    line,
                    "'focus' needs a field, e.g. 'focus chart-range'".to_string(),
                ));
            }
            Ok(Action::FocusField(rest_trim.to_string()))
        }

        "snapshot" => {
            if rest_trim.is_empty() {
                return Err(err(line, "'snapshot' needs a range, e.g. 'snapshot A1:C5'"));
            }
            let cells = cells_in_range(rest_trim).map_err(|e| err(line, e))?;
            Ok(Action::Snapshot {
                range: rest_trim.to_string(),
                cells,
            })
        }

        "shot" => {
            if rest_trim.is_empty() {
                return Err(err(line, format!("'shot' needs a region ({REGION_WORDS})")));
            }
            Ok(Action::Shot(
                validate_region(rest_trim).map_err(|e| err(line, e))?,
            ))
        }

        "assert" => Ok(Action::Assert(parse_assertion(rest_trim, line)?)),

        "native-dialog" => {
            const USAGE: &str = "'native-dialog' is 'native-dialog cancel' or \
                                 'native-dialog open <path>' (a path as 'open' takes it)";
            let (word, path) = split_word(rest_trim);
            if word.eq_ignore_ascii_case("cancel") && path.trim().is_empty() {
                Ok(Action::NativeDialog(None))
            } else if word.eq_ignore_ascii_case("open") && !path.trim().is_empty() {
                Ok(Action::NativeDialog(Some(Box::new(parse_step(
                    "open", path, line,
                )?))))
            } else {
                Err(err(line, USAGE))
            }
        }

        "window" => {
            let (word, region) = split_word(rest_trim);
            if !word.eq_ignore_ascii_case("click") || region.trim().is_empty() {
                return Err(err(
                    line,
                    format!("the 'window' step is 'window click <region>' ({REGION_WORDS})"),
                ));
            }
            Ok(Action::WindowClick(
                validate_region(region.trim()).map_err(|e| err(line, e))?,
            ))
        }

        other => Err(err(line, format!("'{other}' is not a step ({STEP_WORDS})"))),
    }
}

/// One assertion's text, past the `assert`.
fn parse_assertion(text: &str, line: usize) -> Result<Assertion, ScriptError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(err(
            line,
            "'assert' needs an expectation (border …, <key> is <value>, \
             cell <ref> is <text>, no fill preview, cells unchanged)",
        ));
    }
    let lower = t.to_ascii_lowercase();

    // The two phrases from the plan's own example script.
    if lower == "no fill preview" {
        return Ok(Assertion::NoFillPreview);
    }
    if lower == "cells unchanged" {
        return Ok(Assertion::CellsUnchanged);
    }

    // Anything about a border goes to the vocabulary that already exists.
    if lower.starts_with("border ") || lower.starts_with("no border ") {
        let exp = parse_border(t).map_err(|e| err(line, e))?;
        // The one thing `parse_border` deliberately leaves to the app; a script
        // is checked whole before it starts, so it is caught here instead.
        validate_region(&exp.region).map_err(|e| err(line, e))?;
        return Ok(Assertion::Border(Box::new(exp)));
    }

    // `cell B2 is 12` / `<key> is [not] <value>`.
    let (subject, rest) = split_word(t);
    if subject.eq_ignore_ascii_case("cell") && !split_word(rest.trim()).0.eq_ignore_ascii_case("is")
    {
        let (cell, rest) = split_word(rest.trim());
        let cell = validate_cell(cell).map_err(|e| err(line, e))?;
        let (negated, exact, value) = parse_is(rest, line, t)?;
        return Ok(Assertion::Cell {
            cell,
            negated,
            exact,
            value,
        });
    }
    if subject.is_empty() {
        return Err(err(line, format!("'{t}' is not an expectation")));
    }
    let (negated, exact, value) = parse_is(rest, line, t)?;
    Ok(Assertion::State {
        key: subject.to_string(),
        negated,
        exact,
        value,
    })
}

/// The `is [not] [exactly] <value>` tail the state and cell assertions
/// share: (negated, exact, value).
fn parse_is(rest: &str, line: usize, whole: &str) -> Result<(bool, bool, String), ScriptError> {
    let (word, rest) = split_word(rest.trim());
    if !word.eq_ignore_ascii_case("is") {
        return Err(err(
            line,
            format!(
                "'{whole}' is not an expectation; write '<key> is <value>' \
                 (or 'border …', 'no fill preview', 'cells unchanged')"
            ),
        ));
    }
    let mut value = rest.trim();
    let mut negated = false;
    let (maybe_not, after_not) = split_word(value);
    if maybe_not.eq_ignore_ascii_case("not") {
        negated = true;
        value = after_not.trim();
    }
    // `exactly` compares the text as written (#1200): `Ab1` is not `ab1`.
    let mut exact = false;
    let (maybe_exactly, after_exactly) = split_word(value);
    if maybe_exactly.eq_ignore_ascii_case("exactly") && !after_exactly.trim().is_empty() {
        exact = true;
        value = after_exactly.trim();
    }
    if value.is_empty() {
        return Err(err(
            line,
            format!("'{whole}' does not say what to expect after 'is'"),
        ));
    }
    Ok((negated, exact, unquote(value).to_string()))
}

// ---------------------------------------------------------------------------
// The pure helpers a step is validated with
// ---------------------------------------------------------------------------

/// The region names, for an error message. Mirrors `harness::parse_region`.
pub const REGION_WORDS: &str = "window, title-tabs, tab-prev, tab-next, tab-more, tab-more-item:0, tab-chip:0, grid, chart-panel, cell:B3, cell:A1:C5, chart:0, picture:0, gantt, bar:3, project-hbar-table, project-hbar-chart, project-vbar, project-timeline, project-split, gallery, ribbon, ribbon-flyout, ribbon-group:0, ribbon-launch:Number, gallery-more:fixture.wide, filter-button:B";

/// A region name a script may use, normalized to the form the app's `rect`
/// verb takes (`A1:C5` becomes `cell:A1:C5`).
///
/// This mirrors `suite/docxy/src/harness.rs`'s `parse_region`, which is the
/// authority; the copy exists because the two crates are in different
/// workspaces, and it only has to reject what that one would — a script that
/// passed here and failed there would still fail, just later and worse.
pub fn validate_region(name: &str) -> Result<String, String> {
    let full = crate::expect::normalize_region(name);
    let (head, arg) = match full.split_once(':') {
        Some((h, a)) => (h.trim(), Some(a.trim())),
        None => (full.as_str(), None),
    };
    match head.to_ascii_lowercase().as_str() {
        "window" | "title-tabs" | "tab-prev" | "tab-next" | "tab-more" | "grid" | "chart-panel"
        | "gantt" | "project-hbar-table" | "project-hbar-chart" | "project-vbar"
        | "project-timeline" | "project-split" | "gallery" | "ribbon" | "ribbon-flyout" => {
            if arg.is_some() {
                return Err(format!("'{head}' takes no argument"));
            }
            Ok(full.clone())
        }
        "cell" | "cells" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| format!("'{head}' needs a cell or a range, e.g. {head}:B3"))?;
            match a.split_once(':') {
                Some((s, e)) => {
                    validate_cell(s)?;
                    validate_cell(e)?;
                }
                None => {
                    validate_cell(a)?;
                }
            }
            Ok(full.clone())
        }
        "bar" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'bar' needs a task ID, e.g. bar:3")?;
            a.parse::<i32>()
                .map_err(|_| format!("'{a}' is not a task ID"))?;
            Ok(full.clone())
        }
        "chart" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| "'chart' needs an index, e.g. chart:0".to_string())?;
            a.parse::<usize>()
                .map_err(|_| format!("'{a}' is not a chart index (they count from 0)"))?;
            Ok(full.clone())
        }
        // A floating picture on the sheet (#2228), by its index in drawing order.
        "picture" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| "'picture' needs an index, e.g. picture:0".to_string())?;
            a.parse::<usize>()
                .map_err(|_| format!("'{a}' is not a picture index (they count from 0)"))?;
            Ok(full.clone())
        }
        "tab-more-item" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'tab-more-item' needs an index")?;
            a.parse::<usize>()
                .map_err(|_| "'tab-more-item' needs a numeric index")?;
            Ok(full.clone())
        }
        "tab-chip" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'tab-chip' needs an index")?;
            a.parse::<usize>()
                .map_err(|_| "'tab-chip' needs a numeric index")?;
            Ok(full.clone())
        }
        "ribbon-group" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'ribbon-group' needs a group index")?;
            a.parse::<usize>()
                .map_err(|_| "'ribbon-group' needs a numeric index")?;
            Ok(full.clone())
        }
        // A suite File rail item, by its id without `bs-` (#2195); the app
        // names the items when one is wrong.
        "bs-rail" => {
            arg.filter(|a| !a.is_empty())
                .ok_or("'bs-rail' needs a File rail item, e.g. bs-rail:open")?;
            Ok(full.clone())
        }
        "ribbon-launch" => {
            arg.filter(|a| !a.is_empty())
                .ok_or("'ribbon-launch' needs a group title, e.g. ribbon-launch:Number")?;
            Ok(full.clone())
        }
        "gallery-more" => {
            arg.filter(|a| !a.is_empty())
                .ok_or("'gallery-more' needs a gallery id, e.g. gallery-more:fixture.wide")?;
            Ok(full.clone())
        }
        "filter-button" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'filter-button' needs a column, e.g. filter-button:B")?;
            if !a.chars().all(|c| c.is_ascii_alphabetic()) {
                return Err(format!("'{a}' is not a column letter"));
            }
            Ok(full.clone())
        }
        other => Err(format!("unknown region '{other}' ({REGION_WORDS})")),
    }
}

/// An A1-style cell reference, upper-cased. `$` is accepted and dropped: a
/// test author pasting a reference out of the formula bar should not have to
/// think about it.
pub fn validate_cell(text: &str) -> Result<String, String> {
    let t: String = text.trim().chars().filter(|c| *c != '$').collect();
    let up = t.to_ascii_uppercase();
    match parse_a1(&up) {
        Some(_) => Ok(up),
        None => Err(format!(
            "'{}' is not a cell reference, e.g. B3",
            text.trim()
        )),
    }
}

/// `B3` as 0-based `(row, col)`. `None` for anything that is not a plain A1
/// reference — the same shape `gridcore::sheet::parse_cell_name` takes, kept
/// here because this crate does not depend on gridcore.
pub fn parse_a1(text: &str) -> Option<(u32, u32)> {
    let t = text.trim();
    let letters: String = t.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &t[letters.len()..];
    if letters.is_empty() || digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Excel's bijective base 26; anything past the sheet's own limits is the
    // app's business, not the parser's.
    let mut col: u32 = 0;
    for c in letters.chars() {
        col = col
            .checked_mul(26)?
            .checked_add(c.to_ascii_uppercase() as u32 - 'A' as u32 + 1)?;
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 {
        return None;
    }
    Some((row - 1, col - 1))
}

/// `A1` for a 0-based `(row, col)`.
pub fn a1_name(row: u32, col: u32) -> String {
    let mut n = col + 1;
    let mut letters = String::new();
    while n > 0 {
        let rem = ((n - 1) % 26) as u8;
        letters.insert(0, (b'A' + rem) as char);
        n = (n - 1) / 26;
    }
    format!("{letters}{}", row + 1)
}

/// The cells of `A1:C5`, in reading order — what `snapshot` remembers.
///
/// Capped, because `snapshot A1:XFD1048576` would ask the app for ten billion
/// cells one round trip at a time and look like a hang.
pub fn cells_in_range(text: &str) -> Result<Vec<String>, String> {
    let t = text.trim();
    let (a, b) = match t.split_once(':') {
        Some((a, b)) => (a, b),
        None => (t, t),
    };
    let (r0, c0) = parse_a1(&validate_cell(a)?).ok_or_else(|| format!("'{a}' is not a cell"))?;
    let (r1, c1) = parse_a1(&validate_cell(b)?).ok_or_else(|| format!("'{b}' is not a cell"))?;
    let (rlo, rhi) = (r0.min(r1), r0.max(r1));
    let (clo, chi) = (c0.min(c1), c0.max(c1));
    let count = (rhi - rlo + 1) as u64 * (chi - clo + 1) as u64;
    const MAX: u64 = 2000;
    if count > MAX {
        return Err(format!(
            "'{t}' is {count} cells; a snapshot reads them one at a time, so it is \
             capped at {MAX}"
        ));
    }
    let mut out = Vec::with_capacity(count as usize);
    for r in rlo..=rhi {
        for c in clo..=chi {
            out.push(a1_name(r, c));
        }
    }
    Ok(out)
}

/// The first whitespace-separated word, and the rest of the line untrimmed —
/// the untrimmed tail is what lets `type` take its text verbatim.
fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    // ⚠️ Split by the separator's own length, not by 1. `char::is_whitespace` is
    // true for U+00A0 and U+3000 as well as for a space, and those are two and
    // three bytes in UTF-8 — slicing at `i + 1` lands inside the character and
    // panics. A non-breaking space is what pasting a step out of a document or
    // a browser leaves behind, and the parser's whole contract is that a bad
    // line comes back as a message with a line number on it.
    match s.char_indices().find(|(_, c)| c.is_whitespace()) {
        Some((i, c)) => (&s[..i], &s[i + c.len_utf8()..]),
        None => (s, ""),
    }
}

/// Everything before an unquoted `#`, with `#rrggbb` kept where a colour can
/// appear.
///
/// ⚠️ `#rrggbb` is a colour, and `assert border A1:B4 solid #2f6fdb` was
/// silently becoming `assert border A1:B4 solid` — an assertion that still
/// passed, about a weaker thing than the case said. Caught by reading the
/// runner's transcript of a case that passed, which is the argument for
/// printing every step rather than only the failures.
///
/// `colors` is why the exception does not apply everywhere: only an assertion
/// names a colour, and plenty of ordinary English words are six hex digits
/// (`beefed`, `decade`, `deface`), so `click A1 #decade later` on any other
/// step would keep a "colour" nothing can parse and fail on a line its author
/// believes they commented out.
fn strip_comment(line: &str, colors: bool) -> &str {
    let mut in_quote = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '#' if !in_quote => {
                // A colour only outranks a comment where a colour can appear.
                if colors && starts_hex_color(&line[i + 1..]) {
                    continue;
                }
                return &line[..i];
            }
            _ => {}
        }
    }
    line
}

/// Whether an `assert`'s remainder is the one expectation that names a colour.
/// Kept beside [`parse_assertion`]'s own test of the same two words so the pair
/// cannot drift apart.
fn names_a_border(rest: &str) -> bool {
    let t = rest.trim_start().to_ascii_lowercase();
    t.starts_with("border ") || t.starts_with("no border ")
}

/// Whether `rest` opens with exactly six hex digits followed by a word break —
/// the tail of a `#rrggbb`.
fn starts_hex_color(rest: &str) -> bool {
    let mut it = rest.chars();
    for _ in 0..6 {
        match it.next() {
            Some(c) if c.is_ascii_hexdigit() => {}
            _ => return false,
        }
    }
    !it.next().is_some_and(|c| c.is_ascii_alphanumeric())
}

/// A `"quoted value"` without its quotes; anything else untouched.
fn unquote(s: &str) -> &str {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expect::ExpectKind;
    use crate::run::slug;

    const VALID: &str = "\
# the drag-to-select regressions
test drag-to-select does not fill
  open fixtures/basic.xlsx
  snapshot A1:C5
  drag A1 -> C5           # a sweep, not a fill
  assert range is A1:C5
  assert no fill preview
  assert cells unchanged
  shot cell:A1:C5
  assert border A1:C5 solid teal

test a pointed range dashes
  click E2
  type =SUM(
  assert editing is true
  drag A1 -> D5
  assert border A1:D5 dashed teal
";

    #[test]
    fn a_valid_script_parses_into_its_cases_and_steps() {
        let s = parse_script(VALID).unwrap();
        assert_eq!(s.cases.len(), 2);
        assert_eq!(s.cases[0].name, "drag-to-select does not fill");
        assert_eq!(s.cases[1].name, "a pointed range dashes");
        assert_eq!(s.cases[0].steps.len(), 8);
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Open("fixtures/basic.xlsx".to_string())
        );
        assert_eq!(
            s.cases[0].steps[2].action,
            Action::Drag {
                from: "A1".to_string(),
                to: "C5".to_string(),
                ctrl: false
            },
            "the trailing comment is not part of the step"
        );
        assert_eq!(
            s.cases[0].steps[3].action,
            Action::Assert(Assertion::State {
                key: "range".to_string(),
                negated: false,
                exact: false,
                value: "A1:C5".to_string()
            })
        );
        assert_eq!(
            s.cases[0].steps[4].action,
            Action::Assert(Assertion::NoFillPreview)
        );
        assert_eq!(
            s.cases[0].steps[5].action,
            Action::Assert(Assertion::CellsUnchanged)
        );
        assert_eq!(
            s.cases[0].steps[6].action,
            Action::Shot("cell:A1:C5".to_string()),
            "a bare range is the app's cell: region"
        );
        // The line numbers are the script's own, so a failure can be found.
        assert_eq!(s.cases[0].line, 2);
        assert_eq!(s.cases[0].steps[0].line, 3);
    }

    #[test]
    fn named_fixture_copies_need_plain_unique_filenames() {
        let script =
            parse_script("test copies\n  open copy:\"../fixtures/basic.docx\" as tab-07.docx\n")
                .unwrap();
        assert_eq!(
            script.cases[0].steps[0].action,
            Action::OpenCopyAs {
                path: "../fixtures/basic.docx".into(),
                name: "tab-07.docx".into()
            }
        );
        for name in [
            "../escape.docx",
            "sub/file.docx",
            "sub\\file.docx",
            "..docx",
            "C:drive.docx",
        ] {
            assert!(
                parse_script(&format!("test bad\n  open copy:\"basic.docx\" as {name}\n")).is_err(),
                "{name}"
            );
        }
        let legacy =
            parse_script("test path\n  open copy:\"../fixtures/save as draft.docx\"\n").unwrap();
        assert_eq!(
            legacy.cases[0].steps[0].action,
            Action::OpenCopy("../fixtures/save as draft.docx".into())
        );
        let bare = parse_script("test path\n  open copy:../fixtures/save as draft.docx\n").unwrap();
        assert_eq!(
            bare.cases[0].steps[0].action,
            Action::OpenCopy("../fixtures/save as draft.docx".into())
        );
        let renamed =
            parse_script("test path\n  open copy:\"../fixtures/save as draft.docx\" as tab.docx\n")
                .unwrap();
        assert_eq!(
            renamed.cases[0].steps[0].action,
            Action::OpenCopyAs {
                path: "../fixtures/save as draft.docx".into(),
                name: "tab.docx".into()
            }
        );
    }

    #[test]
    fn call_error_requires_a_specific_refusal() {
        let script = parse_script(
            "test t\n  call-error ribbon-click {\"tab\":\"Home\"} => ribbon is hidden\n",
        )
        .unwrap();
        assert_eq!(
            script.cases[0].steps[0].action,
            Action::CallError {
                verb: "ribbon-click".into(),
                args: Json::parse("{\"tab\":\"Home\"}").unwrap(),
                message: "ribbon is hidden".into(),
            }
        );
        assert!(parse_script("test t\n  call-error ribbon-click {}\n").is_err());
    }

    #[test]
    fn cell_state_and_cell_value_assertions_are_unambiguous() {
        assert_eq!(
            parse_assertion("cell is Duration", 1).unwrap(),
            Assertion::State {
                key: "cell".into(),
                negated: false,
                exact: false,
                value: "Duration".into()
            }
        );
        assert_eq!(
            parse_assertion("cell C2 is 3d", 1).unwrap(),
            Assertion::Cell {
                cell: "C2".into(),
                negated: false,
                exact: false,
                value: "3d".into()
            }
        );
    }

    #[test]
    fn a_border_assertion_keeps_the_vocabulary_it_already_has() {
        let s = parse_script(VALID).unwrap();
        let Action::Assert(Assertion::Border(b)) = &s.cases[0].steps[7].action else {
            panic!("{:?}", s.cases[0].steps[7].action);
        };
        assert_eq!(b.region, "cell:A1:C5");
        assert_eq!(b.kind, ExpectKind::Solid);
        assert_eq!(b.color_label.as_deref(), Some("teal"));
    }

    /// `type` takes its line verbatim: a `#` is a character, not a comment.
    #[test]
    fn type_keeps_everything_after_the_word() {
        let s = parse_script("test t\n  type =SUM(A1:C5) # 1\n").unwrap();
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Type("=SUM(A1:C5) # 1".to_string())
        );
    }

    /// A `#rrggbb` colour is not a comment. It was, once, and the assertion
    /// that lost its colour still passed — about less than it said.
    #[test]
    fn a_hex_colour_survives_comment_stripping() {
        let s =
            parse_script("test t\n  assert border A1:B4 solid #2f6fdb   # the ref wash\n").unwrap();
        let Action::Assert(Assertion::Border(b)) = &s.cases[0].steps[0].action else {
            panic!("{:?}", s.cases[0].steps[0].action)
        };
        assert_eq!(b.color, Some([0x2f, 0x6f, 0xdb, 0xff]));
        assert_eq!(b.color_label.as_deref(), Some("#2f6fdb"));
        assert_eq!(
            s.cases[0].steps[0].source,
            "assert border A1:B4 solid #2f6fdb"
        );
        // A word that merely starts with a `#` is still a comment.
        assert!(
            strip_comment("assert border A1 solid #2f6fdbish", true)
                .trim()
                .ends_with("solid")
        );
        assert!(
            strip_comment("shot grid # note", false)
                .trim()
                .ends_with("grid")
        );
        assert!(
            strip_comment("shot grid #notes", false)
                .trim()
                .ends_with("grid")
        );
        // ⚠️ And on a step that has no colour to name, a hex-looking word is a
        // comment like any other: `decade`, `beefed` and `deface` are all six
        // hex digits, and keeping them would fail the line as an unknown
        // argument instead of ignoring it as its author meant.
        let s = parse_script(
            "test t
  click A1 #decade later
",
        )
        .unwrap();
        assert_eq!(s.cases[0].steps[0].source, "click A1");
        // ⚠️ And the same on an `assert` that is not about a border. Only a
        // border assertion names a colour; the others take a value that is
        // prose, so `#decade` there is a comment too. Getting this wrong is
        // worse than an unknown argument: `parse_is` would have stored
        // `A1:C5 #decade later` as the expected value and reported a failure
        // against a line the author had commented out.
        let s = parse_script(
            "test t
  assert range is A1:C5 #decade later
",
        )
        .unwrap();
        assert_eq!(s.cases[0].steps[0].source, "assert range is A1:C5");
        let s = parse_script(
            "test t
  assert cells unchanged #decade
",
        )
        .unwrap();
        assert_eq!(s.cases[0].steps[0].source, "assert cells unchanged");
        // But a border assertion still outranks the comment, both spellings.
        for src in [
            "assert border H20 solid #4472c4",
            "assert no border H20 #4472c4",
        ] {
            let s = parse_script(&format!(
                "test t
  {src}
"
            ))
            .unwrap();
            assert_eq!(s.cases[0].steps[0].source, src);
        }
    }

    #[test]
    fn an_unknown_step_names_the_ones_there_are() {
        let e = parse_script("test t\n  frobnicate A1\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("frobnicate"), "{e}");
        assert!(e.message.contains("assert"), "{e}");
    }

    #[test]
    fn a_malformed_assertion_says_what_the_shapes_are() {
        let e = parse_script("test t\n  assert range A1:C5\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("is"), "{e}");
        // An assertion with nothing after `is`.
        let e = parse_script("test t\n  assert range is\n").unwrap_err();
        assert!(e.message.contains("after 'is'"), "{e}");
        // A border assertion that does not say what the border should be.
        let e = parse_script("test t\n  assert border A1:C5 teal\n").unwrap_err();
        assert!(e.message.contains("solid"), "{e}");
        // And an empty one.
        let e = parse_script("test t\n  assert\n").unwrap_err();
        assert!(e.message.contains("expectation"), "{e}");
    }

    #[test]
    fn a_step_naming_a_region_that_does_not_exist_is_refused_before_anything_launches() {
        let e = parse_script("test t\n  shot grd\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("unknown region 'grd'"), "{e}");
        assert!(e.message.contains("chart-panel"), "{e}");
        // Inside an assertion too — the path that goes through `parse_border`.
        let e = parse_script("test t\n  assert border sidebar solid\n").unwrap_err();
        assert!(e.message.contains("unknown region 'sidebar'"), "{e}");
        // A region whose argument is wrong, rather than its name.
        let e = parse_script("test t\n  shot chart:left\n").unwrap_err();
        assert!(e.message.contains("chart index"), "{e}");
        let e = parse_script("test t\n  shot cell:\n").unwrap_err();
        assert!(e.message.contains("needs a cell"), "{e}");
    }

    #[test]
    fn a_step_outside_a_case_and_a_case_with_no_steps_are_both_refused() {
        let e = parse_script("open a.xlsx\n").unwrap_err();
        assert!(e.message.contains("outside any case"), "{e}");
        let e = parse_script("test empty\n").unwrap_err();
        assert!(e.message.contains("no steps"), "{e}");
        let e = parse_script("# nothing but a comment\n").unwrap_err();
        assert_eq!(e.line, 0);
        assert!(e.message.contains("no cases"), "{e}");
        let e = parse_script("test one\n  click A1\ntest one\n  click A1\n").unwrap_err();
        assert!(e.message.contains("also called"), "{e}");
    }

    /// The per-file rule is not enough: two files run together share one
    /// evidence tree, so the same case name in both would still overwrite.
    #[test]
    fn two_files_in_one_run_may_not_share_a_case_name() {
        let a = parse_script(
            "test smoke
  click A1
",
        )
        .unwrap();
        let b = parse_script(
            "test smoke
  click B2
",
        )
        .unwrap();
        let c = parse_script(
            "test other
  click C3
",
        )
        .unwrap();
        assert_eq!(
            duplicate_case(&[("a.uit".to_string(), &a), ("c.uit".to_string(), &c)]),
            None
        );
        let clash = duplicate_case(&[("a.uit".to_string(), &a), ("b.uit".to_string(), &b)])
            .expect("the shared name is refused");
        assert!(clash.contains("a.uit"), "{clash}");
        assert!(clash.contains("b.uit"), "{clash}");
        assert!(clash.contains("smoke"), "{clash}");
        // The degenerate spelling of the same mistake.
        assert!(duplicate_case(&[("a.uit".to_string(), &a), ("a.uit".to_string(), &a)]).is_some());
    }

    /// ⚠️ Two names that are not equal can still be one directory: evidence is
    /// filed under `slug(case.name)`, which lowercases and folds punctuation to
    /// dashes. Comparing the names as written would let `smoke case` and
    /// `smoke-case` both through, and the later capture would overwrite the
    /// earlier one — the same silent swap the equal-name check exists to stop.
    #[test]
    fn cases_that_differ_only_below_the_slug_are_refused_too() {
        let a = parse_script(
            "test smoke case
  click A1
",
        )
        .unwrap();
        let b = parse_script(
            "test Smoke-Case
  click B2
",
        )
        .unwrap();
        assert_eq!(slug(&a.cases[0].name), slug(&b.cases[0].name));
        let clash = duplicate_case(&[("a.uit".to_string(), &a), ("b.uit".to_string(), &b)])
            .expect("one evidence directory for two cases is refused");
        assert!(clash.contains("smoke case"), "{clash}");
        assert!(clash.contains("Smoke-Case"), "{clash}");
        assert!(clash.contains("smoke-case"), "{clash}");
        // Within one file as well, which is the collision the parser's own
        // equal-name check cannot see.
        let both = parse_script(
            "test smoke case
  click A1
test Smoke-Case
  click B2
",
        )
        .unwrap();
        assert!(duplicate_case(&[("a.uit".to_string(), &both)]).is_some());
    }

    /// A non-breaking space is what pasting a step out of a document, a chat
    /// window or a browser leaves behind, and it is invisible in an editor. The
    /// parser used to slice one byte past the separator, which lands inside a
    /// multi-byte space and panics — so a typo took the process down instead of
    /// coming back with a line number on it.
    #[test]
    fn a_non_ascii_space_separates_words_like_any_other_and_never_panics() {
        for gap in ["\u{a0}", "\u{3000}", "\u{2009}"] {
            let s = parse_script(&format!("test t\n  click{gap}A1\n")).unwrap();
            assert_eq!(
                s.cases[0].steps[0].action,
                Action::Click {
                    cell: "A1".to_string(),
                    shift: false,
                    double: false,
                    ctrl: false
                },
                "{gap:?}"
            );
        }
        // The same character inside a word is reported, not panicked on.
        let e = parse_script("test t\n  cli\u{a0}ck A1\n").unwrap_err();
        assert!(e.message.contains("cli"), "{e}");
        // A step that is nothing but one is an empty line, not a step.
        let e = parse_script("test t\n  \u{a0}\n").unwrap_err();
        assert!(e.message.contains("no steps"), "{e}");
    }

    #[test]
    fn the_drag_arrow_is_optional_and_the_cells_are_checked() {
        for text in [
            "drag A1 -> C5",
            "drag A1 to C5",
            "drag A1 C5",
            "drag $A$1 C5",
        ] {
            let s = parse_script(&format!("test t\n  {text}\n")).unwrap();
            assert_eq!(
                s.cases[0].steps[0].action,
                Action::Drag {
                    from: "A1".to_string(),
                    to: "C5".to_string(),
                    ctrl: false
                },
                "{text}"
            );
        }
        let e = parse_script("test t\n  drag A1\n").unwrap_err();
        assert!(e.message.contains("two cells"), "{e}");
        let e = parse_script("test t\n  drag A1 -> zz\n").unwrap_err();
        assert!(e.message.contains("not a cell reference"), "{e}");
    }

    #[test]
    fn click_takes_its_modifiers_and_refuses_the_ones_it_does_not_have() {
        let s = parse_script("test t\n  click B2 shift double\n").unwrap();
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Click {
                cell: "B2".to_string(),
                shift: true,
                double: true,
                ctrl: false
            }
        );
        let s = parse_script("test t\n  click B2 ctrl\n  drag A1 -> C3 ctrl\n").unwrap();
        assert!(matches!(
            s.cases[0].steps[0].action,
            Action::Click { ctrl: true, .. }
        ));
        assert!(matches!(
            s.cases[0].steps[1].action,
            Action::Drag { ctrl: true, .. }
        ));
        let e = parse_script("test t\n  click B2 alt\n").unwrap_err();
        assert!(e.message.contains("not a click modifier"), "{e}");
    }

    #[test]
    fn select_chart_takes_an_index_either_way_it_is_written() {
        for text in ["select chart 0", "select-chart 0"] {
            let s = parse_script(&format!("test t\n  {text}\n")).unwrap();
            assert_eq!(s.cases[0].steps[0].action, Action::SelectChart(0), "{text}");
        }
        let e = parse_script("test t\n  select chart first\n").unwrap_err();
        assert!(e.message.contains("chart index"), "{e}");
        let e = parse_script("test t\n  select cell\n").unwrap_err();
        assert!(e.message.contains("select chart"), "{e}");
    }

    #[test]
    fn a_negated_state_or_cell_assertion_parses() {
        let s = parse_script("test t\n  assert editing is not true\n  assert cell B2 is not 12\n")
            .unwrap();
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Assert(Assertion::State {
                key: "editing".to_string(),
                negated: true,
                exact: false,
                value: "true".to_string()
            })
        );
        assert_eq!(
            s.cases[0].steps[1].action,
            Action::Assert(Assertion::Cell {
                cell: "B2".to_string(),
                negated: true,
                exact: false,
                value: "12".to_string()
            })
        );
    }

    /// #1200: `is exactly` compares as written; a lone `exactly` is a value.
    #[test]
    fn an_exact_assertion_parses_and_a_lone_exactly_is_a_value() {
        let s = parse_script(
            "test t\n  assert edit is exactly \"Ab1 \"\n  assert cell A1 is not exactly ab\n  assert edit is exactly\n",
        )
        .unwrap();
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Assert(Assertion::State {
                key: "edit".to_string(),
                negated: false,
                exact: true,
                value: "Ab1 ".to_string()
            })
        );
        assert_eq!(
            s.cases[0].steps[1].action,
            Action::Assert(Assertion::Cell {
                cell: "A1".to_string(),
                negated: true,
                exact: true,
                value: "ab".to_string()
            })
        );
        assert_eq!(
            s.cases[0].steps[2].action,
            Action::Assert(Assertion::State {
                key: "edit".to_string(),
                negated: false,
                exact: false,
                value: "exactly".to_string()
            })
        );
    }

    /// A value with spaces in it needs quotes, and the quotes are not part of
    /// the value.
    #[test]
    fn a_quoted_value_keeps_its_spaces_and_loses_its_quotes() {
        let s = parse_script("test t\n  assert cell A1 is \"North West\"\n").unwrap();
        assert_eq!(
            s.cases[0].steps[0].action,
            Action::Assert(Assertion::Cell {
                cell: "A1".to_string(),
                negated: false,
                exact: false,
                value: "North West".to_string()
            })
        );
        // And a `#` inside quotes is not a comment.
        let s = parse_script("test t\n  assert cell A1 is \"#DIV/0!\"\n").unwrap();
        let Action::Assert(Assertion::Cell { value, .. }) = &s.cases[0].steps[0].action else {
            panic!()
        };
        assert_eq!(value, "#DIV/0!");
    }

    #[test]
    fn snapshot_enumerates_the_range_and_refuses_an_unreadable_one() {
        let s = parse_script("test t\n  snapshot A1:B2\n").unwrap();
        let Action::Snapshot { range, cells } = &s.cases[0].steps[0].action else {
            panic!()
        };
        assert_eq!(range, "A1:B2");
        assert_eq!(cells, &["A1", "B1", "A2", "B2"]);
        // One cell is a range of one.
        let s = parse_script("test t\n  snapshot C7\n").unwrap();
        let Action::Snapshot { cells, .. } = &s.cases[0].steps[0].action else {
            panic!()
        };
        assert_eq!(cells, &["C7"]);
        let e = parse_script("test t\n  snapshot A1:XFD1048576\n").unwrap_err();
        assert!(e.message.contains("capped"), "{e}");
    }

    #[test]
    fn a1_names_and_references_round_trip() {
        for (name, rc) in [
            ("A1", (0, 0)),
            ("B3", (2, 1)),
            ("Z1", (0, 25)),
            ("AA1", (0, 26)),
            ("XFD1048576", (1_048_575, 16_383)),
        ] {
            assert_eq!(parse_a1(name), Some(rc), "{name}");
            assert_eq!(a1_name(rc.0, rc.1), name, "{name}");
        }
        for bad in ["", "1", "A", "A0", "1A", "A1B", "A 1"] {
            assert_eq!(parse_a1(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_regions_a_script_may_name_are_the_ones_the_app_answers_for() {
        for (written, normalized) in [
            ("window", "window"),
            ("grid", "grid"),
            ("chart-panel", "chart-panel"),
            ("title-tabs", "title-tabs"),
            ("tab-prev", "tab-prev"),
            ("tab-next", "tab-next"),
            ("tab-more", "tab-more"),
            ("tab-more-item:19", "tab-more-item:19"),
            ("cell:B3", "cell:B3"),
            ("B3", "cell:B3"),
            ("A1:C5", "cell:A1:C5"),
            ("cell:A1:C5", "cell:A1:C5"),
            ("chart:0", "chart:0"),
            ("picture:2", "picture:2"),
            ("gantt", "gantt"),
            ("bar:3", "bar:3"),
            ("project-hbar-table", "project-hbar-table"),
            ("project-hbar-chart", "project-hbar-chart"),
            ("project-vbar", "project-vbar"),
            ("project-timeline", "project-timeline"),
            ("project-split", "project-split"),
            ("gallery", "gallery"),
            ("ribbon", "ribbon"),
            ("ribbon-flyout", "ribbon-flyout"),
            ("ribbon-group:6", "ribbon-group:6"),
            ("ribbon-launch:Number", "ribbon-launch:Number"),
            ("filter-button:B", "filter-button:B"),
        ] {
            assert_eq!(validate_region(written).unwrap(), normalized, "{written}");
        }
        assert!(validate_region("project-vbar:1").is_err());
        assert!(validate_region("project-timeline:1").is_err());
        assert!(validate_region("project-split:1").is_err());
        assert!(validate_region("bar:abc").is_err());
        assert!(validate_region("picture:x").is_err());
        assert!(
            validate_region("picture").is_err(),
            "a picture needs its index"
        );
        assert!(validate_region("gantt:1").is_err());
        assert!(validate_region("grid:1").is_err(), "grid takes no argument");
        assert!(
            validate_region("gallery:1").is_err(),
            "gallery takes no argument"
        );
        assert!(validate_region("galery").is_err());
        assert!(validate_region("ribbon-group").is_err());
        assert!(validate_region("ribbon-group:x").is_err());
        assert!(validate_region("ribbon-launch").is_err());
        assert!(validate_region("gallery-more").is_err());
        assert!(validate_region("gallery-more:fixture.wide").is_ok());
    }

    #[test]
    fn a_terminal_script_names_its_editor_and_keeps_to_its_steps() {
        let s = parse_script(
            "# a comment first
terminal docxy --vim
test t
  open copy:a.docx
               call real-key {\"key\":\"ctrl+f\"}
  assert reply.value is x
",
        )
        .unwrap();
        assert_eq!(
            s.terminal,
            Some(TerminalSpec {
                app: "docxy".into(),
                args: vec!["--vim".into()]
            })
        );
        assert_eq!(s.cases[0].steps.len(), 3);
        assert_eq!(parse_script(VALID).unwrap().terminal, None);
        assert!(s.plugins.is_empty());

        let refused = |text: &str| parse_script(text).unwrap_err().to_string();
        assert!(
            refused(
                "terminal
test t
  open a
"
            )
            .contains("needs an editor")
        );
        assert!(
            refused(
                "terminal vim
test t
  open a
"
            )
            .contains("not a terminal editor")
        );
        assert!(
            refused(
                "test t
  open a
terminal docxy
"
            )
            .contains("first line"),
            "a terminal line after a case"
        );
        for step in [
            "click A1",
            "shot grid",
            "assert dirty is true",
            "type abc",
            "key enter",
        ] {
            let e = refused(&format!(
                "terminal xlsxy
test t
  open a
  {step}
"
            ));
            assert!(e.contains("needs the suite"), "{step}: {e}");
        }
    }

    #[test]
    fn manual_lines_name_the_help_manuals_a_suite_script_starts_with() {
        let s = parse_script(&format!(
            "manual word ../../helpdocs/tests/fixture/word\nmanual Excel \"my manuals/excel\"\n{VALID}"
        ))
        .unwrap();
        assert_eq!(
            s.manuals,
            [
                Manual {
                    editor: "word".into(),
                    dir: "../../helpdocs/tests/fixture/word".into()
                },
                Manual {
                    editor: "excel".into(),
                    dir: "my manuals/excel".into()
                },
            ]
        );
        assert!(parse_script(VALID).unwrap().manuals.is_empty());
        let refused = |text: String| parse_script(&text).unwrap_err().to_string();
        for (line, why) in [
            ("manual", "needs an editor and a directory"),
            ("manual word", "needs an editor and a directory"),
            ("manual mail x", "has no manual"),
            ("manual word a b", "quote one that holds spaces"),
            ("manual word \"a b", "no closing quote"),
        ] {
            let e = refused(format!("{line}\n{VALID}"));
            assert!(e.contains(why), "{line}: {e}");
        }
        let e = refused(format!("manual word a\nmanual word b\n{VALID}"));
        assert!(e.contains("named twice"), "{e}");
        let e = refused(format!("{VALID}\nmanual word a"));
        assert!(e.contains("before the first case"), "{e}");
        let e = refused("terminal docxy\nmanual word a\ntest t\n  key f1\n".into());
        assert!(e.contains("a terminal script has none"), "{e}");
    }

    #[test]
    fn an_ext_fixture_line_asks_for_the_test_extension() {
        let s = parse_script(&format!("ext fixture\n{VALID}")).unwrap();
        assert!(s.ext_fixture);
        assert!(!parse_script(VALID).unwrap().ext_fixture);
        let e = parse_script(&format!("{VALID}\next fixture")).unwrap_err();
        assert!(e.to_string().contains("before the first case"), "{e}");
        let e = parse_script(&format!("ext fixture\next fixture\n{VALID}")).unwrap_err();
        assert!(e.to_string().contains("twice"), "{e}");
        let e = parse_script(&format!("ext mail\n{VALID}")).unwrap_err();
        assert!(e.to_string().contains("ext fixture"), "{e}");
        let e = parse_script("terminal docxy\next fixture\ntest t\n  key f1\n").unwrap_err();
        assert!(e.to_string().contains("a terminal script has none"), "{e}");
        assert!(
            !parse_script(&format!("ext fixture\n{VALID}"))
                .unwrap()
                .ext_fixture_ribbon
        );
    }

    /// #1870: `ext fixture ribbon` asks for the test extension with its
    /// ribbon; anything else after `ext fixture` is refused.
    #[test]
    fn an_ext_fixture_ribbon_line_asks_for_the_extension_ribbon() {
        let s = parse_script(&format!("ext fixture ribbon\n{VALID}")).unwrap();
        assert!(s.ext_fixture && s.ext_fixture_ribbon);
        let s = parse_script(&format!("EXT Fixture Ribbon\n{VALID}")).unwrap();
        assert!(s.ext_fixture_ribbon);
        for junk in ["ext fixture tabs", "ext fixture ribbon now", "ext ribbon"] {
            let e = parse_script(&format!("{junk}\n{VALID}")).unwrap_err();
            assert!(
                e.to_string().contains("'ext fixture ribbon'"),
                "{junk}: {e}"
            );
        }
        let e = parse_script(&format!("ext fixture\next fixture ribbon\n{VALID}")).unwrap_err();
        assert!(e.to_string().contains("twice"), "{e}");
    }

    /// #2195: `os` names the systems a script runs on; anywhere else it is
    /// skipped. One line, before the first case, known names, each once.
    #[test]
    fn an_os_line_names_where_the_script_runs() {
        let s = parse_script(&format!("os windows\n{VALID}")).unwrap();
        assert_eq!(s.os, Some(vec!["windows".to_string()]));
        assert!(s.runs_on("windows"));
        assert!(!s.runs_on("linux") && !s.runs_on("macos"));
        let s = parse_script(&format!("OS Linux macos  # not on Windows\n{VALID}")).unwrap();
        assert_eq!(s.os, Some(vec!["linux".to_string(), "macos".to_string()]));
        assert!(s.runs_on("linux") && s.runs_on("macos") && !s.runs_on("windows"));
        let everywhere = parse_script(VALID).unwrap();
        assert_eq!(everywhere.os, None);
        assert!(OS_NAMES.iter().all(|os| everywhere.runs_on(os)));
        assert!(OS_NAMES.contains(&this_os()));
        for (bad, says) in [
            ("os", "needs one or more of windows, linux, macos"),
            ("os windows windows", "'windows' is named twice"),
            ("os win32", "'win32' is not an operating system"),
            ("os windows\nos linux", "one 'os' line"),
        ] {
            let e = parse_script(&format!("{bad}\n{VALID}")).unwrap_err();
            assert!(e.to_string().contains(says), "{bad}: {e}");
        }
        let e = parse_script(&format!("{VALID}\nos windows")).unwrap_err();
        assert!(e.to_string().contains("before the first case"), "{e}");
    }

    /// #2195: the file a step opens, for the fixture guard in
    /// `tests/cases.rs`, includes the one a `native-dialog open` types.
    #[test]
    fn a_steps_opened_path_includes_the_native_dialogs() {
        let steps = parse_script(
            "test t\n  open a.docx\n  open copy:b.xlsx\n  open copy:\"c.xml\" as d.xml\n  \
             native-dialog open copy:e.xlsx\n  native-dialog cancel\n  type x\n",
        )
        .unwrap()
        .cases
        .remove(0)
        .steps;
        let paths: Vec<Option<&str>> = steps.iter().map(|s| s.action.opened_path()).collect();
        assert_eq!(
            paths,
            [
                Some("a.docx"),
                Some("b.xlsx"),
                Some("c.xml"),
                Some("e.xlsx"),
                None,
                None
            ]
        );
    }

    /// #2195: `native-dialog` cancels, or opens a path written as `open`
    /// takes it; `window click` takes a region `shot` would.
    #[test]
    fn native_dialog_and_window_click_steps() {
        let step = |line: &str| {
            parse_script(&format!("test t\n  {line}\n")).map(|s| s.cases[0].steps[0].action.clone())
        };
        assert_eq!(step("native-dialog cancel"), Ok(Action::NativeDialog(None)));
        assert_eq!(
            step("native-dialog open copy:../fixtures/basic.xlsx"),
            Ok(Action::NativeDialog(Some(Box::new(Action::OpenCopy(
                "../fixtures/basic.xlsx".into()
            )))))
        );
        assert_eq!(
            step("native-dialog open fixtures/a.docx"),
            Ok(Action::NativeDialog(Some(Box::new(Action::Open(
                "fixtures/a.docx".into()
            )))))
        );
        assert_eq!(
            step(r#"native-dialog open copy:"../f/b.xlsx" as two.xlsx"#),
            Ok(Action::NativeDialog(Some(Box::new(Action::OpenCopyAs {
                path: "../f/b.xlsx".into(),
                name: "two.xlsx".into()
            }))))
        );
        for bad in [
            "native-dialog",
            "native-dialog ok",
            "native-dialog cancel now",
            "native-dialog open",
        ] {
            let e = step(bad).unwrap_err();
            assert!(e.to_string().contains("native-dialog cancel"), "{bad}: {e}");
        }
        assert_eq!(
            step("window click bs-rail:open"),
            Ok(Action::WindowClick("bs-rail:open".into()))
        );
        assert_eq!(
            step("window click B3"),
            Ok(Action::WindowClick("cell:B3".into()))
        );
        for bad in ["window", "window click", "window press bs-rail:open"] {
            let e = step(bad).unwrap_err();
            assert!(
                e.to_string().contains("window click <region>"),
                "{bad}: {e}"
            );
        }
        assert!(step("window click bs-rail").is_err());
        assert!(step("window click nowhere").is_err());
        // Both need the suite.
        for line in ["native-dialog cancel", "window click bs-rail:open"] {
            let e = parse_script(&format!("terminal docxy\ntest t\n  {line}\n")).unwrap_err();
            assert!(e.to_string().contains("needs the suite"), "{line}: {e}");
        }
    }

    #[test]
    fn a_start_screen_line_asks_for_no_sample_tab() {
        let s = parse_script(&format!("start screen\n{VALID}")).unwrap();
        assert!(s.start_screen);
        assert!(!parse_script(VALID).unwrap().start_screen);
        let e = parse_script(&format!("{VALID}\nstart screen")).unwrap_err();
        assert!(e.to_string().contains("before the first case"), "{e}");
        let e = parse_script(&format!("start screen\nstart screen\n{VALID}")).unwrap_err();
        assert!(e.to_string().contains("twice"), "{e}");
        let e = parse_script(&format!("start now\n{VALID}")).unwrap_err();
        assert!(e.to_string().contains("start screen"), "{e}");
    }

    #[test]
    fn plugin_lines_name_the_format_plugins_a_suite_script_starts_with() {
        let s = parse_script(
            "# plugins first
plugin yppx_fixture
plugin yppx_other-2  # a comment
test t
  open a.xml
",
        )
        .unwrap();
        assert_eq!(s.plugins, ["yppx_fixture", "yppx_other-2"]);
        assert!(parse_script(VALID).unwrap().plugins.is_empty());

        let refused = |text: &str| parse_script(text).unwrap_err().to_string();
        for (line, why) in [
            ("plugin", "needs a library name"),
            ("plugin yppx_a yppx_b", "one library name"),
            ("plugin fixture", "not a format plugin's name"),
            ("plugin yppx_", "not a format plugin's name"),
            ("plugin libyppx_fixture.so", "not a format plugin's name"),
            ("plugin ../yppx_fixture", "not a format plugin's name"),
        ] {
            let e = refused(&format!("{line}\ntest t\n  open a\n"));
            assert!(e.contains(why), "{line}: {e}");
        }
        assert!(
            refused("plugin yppx_a\nplugin yppx_a\ntest t\n  open a\n").contains("named twice")
        );
        assert!(parse_script(VALID).unwrap().ext_plugins.is_empty());
        assert!(refused("test t\n  open a\nplugin yppx_a\n").contains("before the first case"));
        assert!(
            refused("terminal yppxy\nplugin yppx_a\ntest t\n  open a\n")
                .contains("a terminal script has none")
        );
    }

    /// #2330: `ext-plugin` lines name the extension plugins a suite script
    /// starts with, before the first case, each once, `docxy_ext_*` only.
    #[test]
    fn ext_plugin_lines_name_the_extension_plugins_a_suite_script_starts_with() {
        let s = parse_script(
            "ext-plugin docxy_ext_fixture
ext-plugin docxy_ext_other-2  # a comment
test t
  open a.docx
",
        )
        .unwrap();
        assert_eq!(s.ext_plugins, ["docxy_ext_fixture", "docxy_ext_other-2"]);
        assert!(s.plugins.is_empty());

        let refused = |text: &str| parse_script(text).unwrap_err().to_string();
        for (line, why) in [
            ("ext-plugin", "needs a library name"),
            ("ext-plugin docxy_ext_a docxy_ext_b", "one library name"),
            ("ext-plugin yppx_fixture", "not an extension plugin's name"),
            ("ext-plugin docxy_ext_", "not an extension plugin's name"),
            (
                "ext-plugin libdocxy_ext_fixture.so",
                "not an extension plugin's name",
            ),
            (
                "ext-plugin ../docxy_ext_fixture",
                "not an extension plugin's name",
            ),
        ] {
            let e = refused(&format!("{line}\ntest t\n  open a\n"));
            assert!(e.contains(why), "{line}: {e}");
        }
        assert!(
            refused("ext-plugin docxy_ext_a\next-plugin docxy_ext_a\ntest t\n  open a\n")
                .contains("named twice")
        );
        assert!(
            refused("test t\n  open a\next-plugin docxy_ext_a\n").contains("before the first case")
        );
        assert!(
            refused("terminal yppxy\next-plugin docxy_ext_a\ntest t\n  open a\n")
                .contains("a terminal script has none")
        );
    }
}

//! The suite's MCP tools (#2327): one per control verb, built-in and
//! mounted ([`crate::ext::ControlNamespace`]), and `suite --mcp`, the thin
//! MCP stdio client of the running suite that lists them and forwards each
//! call to the live instance's control server.
//!
//! A tool is `<namespace>_<verb>` with `.` and `-` as `_`: `suite_tabs_list`,
//! `word_doc_read`, `sheet_cell_set`, `mail_messages_list`. Project's tools
//! keep yppxy's names under `project_` (`project_tasks`), the one table both
//! serve ([`projctl::mcp`]).
use crate::ext::{ControlNamespace, ControlTool};
use ctlcore::json::Json;
use ctlcore::mcp::{McpServer, annotate, item_array, item_ty, prop, prop_array, prop_types, tool};
use std::path::Path;

/// The suite's own namespaces: its tool name prefixes.
pub(crate) const BUILT_IN_NAMESPACES: &[&str] = &["suite", "word", "sheet", "project"];

/// What a call says when no suite is running: `--mcp` does not start one
/// (the suite has no hidden or tray mode to start in).
pub(crate) const NOT_RUNNING: &str = "the suite is not running: start it, then try again";

/// The suite-level verbs: tabs, files and the window.
pub(crate) const SUITE_VERBS: &[(&str, bool)] = &[
    ("tabs.list", true),
    ("tab.activate", false),
    ("open", false),
    ("new", false),
    ("save", false),
    ("save-as", false),
    ("close", false),
    ("window.activate", false),
    ("app-info", true),
];

/// One MCP tool and the control verb it forwards to.
#[derive(Clone, Debug)]
pub(crate) struct ToolEntry {
    /// The tool's name.
    pub name: String,
    /// The wire verb (`doc.read`, `mail.messages.list`); `None` for
    /// `suite_list`, which the MCP process answers itself.
    pub verb: Option<String>,
    /// The tool definition `tools/list` gives, annotated.
    pub def: Json,
}

/// `<namespace>_<verb>` with `.` and `-` as `_`.
pub(crate) fn tool_name(namespace: &str, verb: &str) -> String {
    format!("{namespace}_{}", verb.replace(['.', '-'], "_"))
}

fn tab_prop(kinds: &str) -> (&'static str, Json) {
    (
        "tab",
        prop_types(
            &["integer", "string"],
            &format!(
                "Optional: the {kinds} tab, as a zero-based tab index or a case-insensitive title/path substring (suite_tabs_list lists them). Omit for the active tab."
            ),
        ),
    )
}

fn target_prop() -> (&'static str, Json) {
    (
        "target",
        prop(
            "string",
            "Optional: which running suite to act on (a substring of its instance id, from suite_list) when several are running.",
        ),
    )
}

/// What a built-in verb's tool says and takes, beyond `tab` and `target`.
struct Spec {
    verb: &'static str,
    description: &'static str,
    props: Vec<(&'static str, Json)>,
    required: &'static [&'static str],
    /// The tool deletes or discards something.
    destructive: bool,
}

fn spec(
    verb: &'static str,
    description: &'static str,
    props: Vec<(&'static str, Json)>,
    required: &'static [&'static str],
) -> Spec {
    Spec {
        verb,
        description,
        props,
        required,
        destructive: false,
    }
}

fn destructive(mut s: Spec) -> Spec {
    s.destructive = true;
    s
}

fn suite_specs() -> Vec<Spec> {
    let any_tab = || {
        (
            "tab",
            prop_types(
                &["integer", "string"],
                "The tab, as a zero-based tab index or a case-insensitive title/path substring.",
            ),
        )
    };
    let opt_tab = || {
        (
            "tab",
            prop_types(
                &["integer", "string"],
                "Optional: the tab, as a zero-based index or a case-insensitive title/path substring. Omit for the active tab.",
            ),
        )
    };
    vec![
        spec(
            "tabs.list",
            "List the open tabs of the suite's selected window: index, kind (word, sheet, project, mail, help, pdf or an extension's kind), title, path, dirty, active, read_only, and placeholder when the tab's body is not drawn.",
            vec![],
            &[],
        ),
        spec(
            "tab.activate",
            "Bring a tab to the front, as a click on it does. Answers its row.",
            vec![any_tab()],
            &["tab"],
        ),
        spec(
            "open",
            "Open a file as File > Open does (any type the suite opens: Word, workbook, Project, PDF, ...), and bring its tab to the front; a file already open is only brought to the front. Answers the tab's row.",
            vec![
                ("path", prop("string", "The file's absolute path.")),
                (
                    "read_only",
                    prop(
                        "boolean",
                        "Optional: open a workbook read-only (a save then needs save-as); refused for any other file.",
                    ),
                ),
            ],
            &["path"],
        ),
        spec(
            "new",
            "Make a new tab, as File > New does. Answers the new tab's row.",
            vec![(
                "kind",
                prop(
                    "string",
                    "word, sheet or project, or an extension's tab kind (its File > New card).",
                ),
            )],
            &["kind"],
        ),
        destructive(spec(
            "save",
            "Save a tab to its own file, as Save does. A tab that has never been saved, or must be saved under a new name (read-only, repaired, converted), is refused: use save-as.",
            vec![
                opt_tab(),
                (
                    "drop_macros",
                    prop(
                        "boolean",
                        "Optional (workbooks): save as a macro-free type (.xlsx, .xltx) even though it drops the workbook's macros; without it such a save is refused with what would be lost.",
                    ),
                ),
            ],
            &[],
        )),
        destructive(spec(
            "save-as",
            "Save a tab under a new name, as Save As does; the type follows the extension. A file that exists, other than the tab's own, is refused unless replace is true.",
            vec![
                opt_tab(),
                (
                    "path",
                    prop(
                        "string",
                        "The new file's absolute path, with its extension.",
                    ),
                ),
                (
                    "replace",
                    prop("boolean", "Optional: replace a file that is already there."),
                ),
                (
                    "drop_macros",
                    prop(
                        "boolean",
                        "Optional (workbooks): save as a macro-free type (.xlsx, .xltx) even though it drops the workbook's macros; without it such a save is refused with what would be lost.",
                    ),
                ),
            ],
            &["path"],
        )),
        destructive(spec(
            "close",
            "Close a tab. A tab with unsaved changes is refused unless discard is true, which closes it as Don't Save does (its changes are lost; a workbook's last AutoRecover copy is kept as a draft when the suite keeps drafts).",
            vec![
                opt_tab(),
                (
                    "discard",
                    prop(
                        "boolean",
                        "Optional: close a tab with unsaved changes without saving them.",
                    ),
                ),
            ],
            &[],
        )),
        spec(
            "window.activate",
            "Bring the suite's selected window to the front of the desktop.",
            vec![(
                "token",
                prop(
                    "string",
                    "Optional (Linux): an activation token (XDG_ACTIVATION_TOKEN or a startup id) handed over by the launcher, so the window manager lets the window take the focus.",
                ),
            )],
            &[],
        ),
        spec(
            "app-info",
            "The suite's build: version, commit, last merged PR, build kind, loaded plugins and manuals.",
            vec![],
            &[],
        ),
    ]
}

fn word_specs() -> Vec<Spec> {
    let start = || {
        (
            "start",
            prop(
                "integer",
                "The first block's index (from word_doc_read or word_doc_outline).",
            ),
        )
    };
    let end = || {
        (
            "end",
            prop(
                "integer",
                "Optional: the last block's index; start's by default.",
            ),
        )
    };
    let markdown = || {
        (
            "markdown",
            prop(
                "boolean",
                "Optional: read text as Markdown (headings, lists, bold, italic, code, quotes); refused while Track Changes is on.",
            ),
        )
    };
    vec![
        spec(
            "doc.path",
            "The document's path, format, modified flag and block count, with its tab index and title, and whether it is final, in Protected View or read-only.",
            vec![],
            &[],
        ),
        spec(
            "doc.outline",
            "The document's headings: block index, level and text.",
            vec![],
            &[],
        ),
        spec(
            "doc.read",
            "Read blocks (paragraphs and tables) with their index, kind and text; the whole document by default. Unsaved edits included.",
            vec![
                (
                    "start",
                    prop("integer", "Optional: the first block's index."),
                ),
                ("end", prop("integer", "Optional: the last block's index.")),
                (
                    "range",
                    prop("string", "Optional: \"a..b\", \"a..\", \"..b\" or \"a\"."),
                ),
            ],
            &[],
        ),
        spec(
            "doc.find",
            "Find text: each match's block path, offsets, and for a top-level paragraph its block index and text.",
            vec![
                ("query", prop("string", "The text to find.")),
                ("case_sensitive", prop("boolean", "Optional: match case.")),
            ],
            &["query"],
        ),
        spec(
            "doc.export",
            "The live document as Markdown or plain text (nothing is written).",
            vec![("format", prop("string", "markdown or text."))],
            &["format"],
        ),
        spec(
            "doc.stats",
            "Word, character, paragraph and block counts.",
            vec![],
            &[],
        ),
        spec(
            "doc.metadata",
            "The document's properties (title, author, subject, keywords, comments, dates) that are set.",
            vec![],
            &[],
        ),
        spec(
            "doc.comments",
            "The review comments: id, author, initials, date, text, the text they anchor and whether resolved.",
            vec![],
            &[],
        ),
        spec(
            "doc.notes",
            "Footnotes then endnotes: id, kind and text.",
            vec![],
            &[],
        ),
        spec(
            "doc.header",
            "The last section's default header: its blocks' index, kind and text.",
            vec![],
            &[],
        ),
        spec(
            "doc.footer",
            "The last section's default footer: its blocks' index, kind and text.",
            vec![],
            &[],
        ),
        spec(
            "doc.replace-range",
            "Replace blocks start..end with text (one paragraph per line, or Markdown). One undo step.",
            vec![
                start(),
                end(),
                ("text", prop("string", "The new text.")),
                markdown(),
            ],
            &["start", "text"],
        ),
        spec(
            "doc.insert",
            "Insert text as new paragraphs before block at (the block count appends). One undo step.",
            vec![
                ("at", prop("integer", "The block index to insert before.")),
                (
                    "text",
                    prop("string", "The text: one paragraph per line, or Markdown."),
                ),
                markdown(),
            ],
            &["at", "text"],
        ),
        spec(
            "doc.append",
            "Append text as new paragraphs at the end. One undo step.",
            vec![
                (
                    "text",
                    prop("string", "The text: one paragraph per line, or Markdown."),
                ),
                markdown(),
            ],
            &["text"],
        ),
        spec(
            "doc.replace-all",
            "Replace every match of query with text, as Replace All does (read-only text is skipped and counted). One undo step.",
            vec![
                ("query", prop("string", "The text to find.")),
                ("text", prop("string", "The replacement.")),
                ("case_sensitive", prop("boolean", "Optional: match case.")),
            ],
            &["query", "text"],
        ),
        spec(
            "doc.format",
            "Set character formatting over blocks start..end: patch keys bold, italic, underline, strike, font, size, color (#RRGGBB), highlight. One undo step.",
            vec![
                start(),
                end(),
                (
                    "patch",
                    prop(
                        "object",
                        "The formatting to set, e.g. {\"bold\": true, \"size\": 14}.",
                    ),
                ),
            ],
            &["start", "patch"],
        ),
        spec(
            "doc.set-style",
            "Set the paragraph style (Heading1-Heading6, Quote, SourceCode, Normal) and/or alignment (left, center, right, justify) of blocks start..end. One undo step.",
            vec![
                start(),
                end(),
                ("style", prop("string", "Optional: the paragraph style id.")),
                (
                    "align",
                    prop("string", "Optional: left, center, right or justify."),
                ),
            ],
            &["start"],
        ),
        spec(
            "doc.undo",
            "Undo the document's last edit, as Undo does; done is false when there is nothing to undo.",
            vec![],
            &[],
        ),
        spec(
            "doc.redo",
            "Redo the last undone edit; done is false when there is nothing to redo.",
            vec![],
            &[],
        ),
        destructive(spec(
            "doc.save",
            "Save the document to its file, or with path under a new name (save-as's rules: an existing file is refused unless replace is true).",
            vec![
                (
                    "path",
                    prop("string", "Optional: a new absolute path (save as)."),
                ),
                (
                    "replace",
                    prop(
                        "boolean",
                        "Optional: with path, replace a file that is there.",
                    ),
                ),
            ],
            &[],
        )),
    ]
}

fn sheet_specs() -> Vec<Spec> {
    let sheet = || {
        (
            "sheet",
            prop_types(
                &["integer", "string"],
                "Optional: the sheet, by zero-based index or name; the sheet in view by default.",
            ),
        )
    };
    let sheet_required = || {
        (
            "sheet",
            prop_types(
                &["integer", "string"],
                "The sheet, by zero-based index or name.",
            ),
        )
    };
    let at_count = |what: &'static str| {
        vec![
            sheet(),
            ("at", prop("integer", what)),
            (
                "count",
                prop("integer", "Optional: how many; 1 by default."),
            ),
        ]
    };
    vec![
        spec(
            "wb.path",
            "The workbook's path, modified, read-only and Protected View flags, its sheet count and the sheet in view, with its tab index and title.",
            vec![],
            &[],
        ),
        spec(
            "sheet.list",
            "The sheets: index, name and used size.",
            vec![],
            &[],
        ),
        spec(
            "sheet.read",
            "Read a sheet's non-empty cells (ref, value, text, formula); the used range by default, at most 5000 cells.",
            vec![
                sheet(),
                ("range", prop("string", "Optional: A1 or A1:C10.")),
            ],
            &[],
        ),
        spec(
            "cell.get",
            "Read one cell: value, display text and formula.",
            vec![sheet(), ("ref", prop("string", "The cell, e.g. B4."))],
            &["ref"],
        ),
        spec(
            "sheet.find",
            "Find text in a workbook's values and formulas, every sheet or one: at most 200 matches (xlsxy's find; bare find is Project's).",
            vec![
                sheet(),
                ("query", prop("string", "The text to find, any case.")),
            ],
            &["query"],
        ),
        spec(
            "formula.eval",
            "Evaluate a formula against the live workbook at ref (A1 by default) without writing it anywhere.",
            vec![
                sheet(),
                ("formula", prop("string", "The formula, e.g. =SUM(A1:A10).")),
                (
                    "ref",
                    prop("string", "Optional: the cell it is evaluated as."),
                ),
            ],
            &["formula"],
        ),
        spec(
            "sheet.stats",
            "Sum, count, numeric count, average, min and max over a range.",
            vec![
                sheet(),
                ("range", prop("string", "The range, e.g. A1:C10.")),
            ],
            &["range"],
        ),
        spec(
            "comment.list",
            "Every comment of the workbook: sheet, cell, author and text.",
            vec![],
            &[],
        ),
        spec(
            "cell.set",
            "Enter text into a cell as typing does (=formula, number, date, text), checked as an entry is: a locked cell of a protected sheet, an unfinished formula, part of an array or a data-validation rule refuses it. One undo step.",
            vec![
                sheet(),
                ("ref", prop("string", "The cell, e.g. B4.")),
                ("text", prop("string", "What to enter.")),
            ],
            &["ref", "text"],
        ),
        spec(
            "range.set",
            "Enter a block of texts from start, each checked as cell.set checks it before any is written. One undo step.",
            vec![
                sheet(),
                ("start", prop("string", "The top-left cell, e.g. A1.")),
                (
                    "rows",
                    prop_array(
                        item_array(item_ty("string")),
                        "The rows, each an array of cell texts.",
                    ),
                ),
            ],
            &["start", "rows"],
        ),
        destructive(spec(
            "range.clear",
            "Clear a range's values and formulas, keeping formats, as Delete does. One undo step.",
            vec![
                sheet(),
                ("range", prop("string", "The range, e.g. A1:C10.")),
            ],
            &["range"],
        )),
        spec(
            "sheet.add",
            "Add a sheet and show it. One undo step.",
            vec![(
                "name",
                prop(
                    "string",
                    "Optional: its name (a taken name gets \" 2\", ...); Sheet by default.",
                ),
            )],
            &[],
        ),
        spec(
            "sheet.rename",
            "Rename a sheet; formulas follow.",
            vec![sheet_required(), ("name", prop("string", "The new name."))],
            &["sheet", "name"],
        ),
        destructive(spec(
            "sheet.remove",
            "Delete a sheet (never the last one). One undo step.",
            vec![sheet_required()],
            &["sheet"],
        )),
        spec(
            "row.insert",
            "Insert rows before zero-based row at. One undo step.",
            at_count("The zero-based row to insert before."),
            &["at"],
        ),
        destructive(spec(
            "row.delete",
            "Delete rows from zero-based row at. One undo step.",
            at_count("The zero-based first row to delete."),
            &["at"],
        )),
        spec(
            "col.insert",
            "Insert columns before zero-based column at. One undo step.",
            at_count("The zero-based column to insert before."),
            &["at"],
        ),
        destructive(spec(
            "col.delete",
            "Delete columns from zero-based column at. One undo step.",
            at_count("The zero-based first column to delete."),
            &["at"],
        )),
        destructive(spec(
            "wb.save",
            "Save the workbook to its file, or with path under a new name (save-as's rules: an existing file is refused unless replace is true).",
            vec![
                (
                    "path",
                    prop("string", "Optional: a new absolute path (save as)."),
                ),
                (
                    "replace",
                    prop(
                        "boolean",
                        "Optional: with path, replace a file that is there.",
                    ),
                ),
                (
                    "drop_macros",
                    prop(
                        "boolean",
                        "Optional (workbooks): save as a macro-free type (.xlsx, .xltx) even though it drops the workbook's macros; without it such a save is refused with what would be lost.",
                    ),
                ),
            ],
            &[],
        )),
    ]
}

/// A built-in namespace: its name, its tools, the tab kind its `tab`
/// names (none for the suite's), and its verbs with whether each reads.
type Group = (
    &'static str,
    Vec<Spec>,
    Option<&'static str>,
    &'static [(&'static str, bool)],
);

/// Project verbs that delete or may write over a file: MCP's
/// `destructiveHint`.
fn project_destructive(verb: &str) -> bool {
    // `proj.save` with a `path` writes over whatever file is there.
    verb.ends_with(".del") || verb == "level.clear" || verb == "proj.save"
}

/// Every built-in tool: `suite_list`, then the suite, Word, Sheet and
/// Project namespaces.
pub(crate) fn built_in_tools() -> Vec<ToolEntry> {
    let mut out = vec![ToolEntry {
        name: "suite_list".into(),
        verb: None,
        def: annotate(
            tool(
                "suite_list",
                "List the running suites (instance id, port, pid): pass one's id as target when several run.",
                vec![],
                &[],
            ),
            true,
            false,
        ),
    }];
    let groups: [Group; 3] = [
        ("suite", suite_specs(), None, SUITE_VERBS),
        (
            "word",
            word_specs(),
            Some("Word"),
            crate::control_doc::DOC_VERBS,
        ),
        (
            "sheet",
            sheet_specs(),
            Some("workbook"),
            crate::control_sheet::SHEET_VERBS,
        ),
    ];
    for (namespace, specs, tab_kind, verbs) in groups {
        for s in specs {
            let read_only = verbs.iter().any(|&(v, read)| v == s.verb && read);
            let name = tool_name(namespace, s.verb);
            let mut props = s.props;
            if let Some(kind) = tab_kind {
                props.push(tab_prop(kind));
            }
            props.push(target_prop());
            out.push(ToolEntry {
                def: annotate(
                    tool(&name, s.description, props, s.required),
                    read_only,
                    s.destructive,
                ),
                name,
                verb: Some(s.verb.into()),
            });
        }
    }
    let Json::Arr(project) = projctl::mcp::tool_defs_for("project") else {
        unreachable!("the Project tool table is an array")
    };
    for def in project {
        let name = def.get_str("name").unwrap_or_default().to_string();
        let Some(verb) = projctl::mcp::tool_verb_for("project", &name) else {
            continue;
        };
        let read_only = !projctl::MUTATING.contains(&verb) && verb != "proj.save";
        out.push(ToolEntry {
            def: annotate(def, read_only, project_destructive(verb)),
            name,
            verb: Some(verb.into()),
        });
    }
    out
}

/// Every built-in wire verb.
pub(crate) fn built_in_verbs() -> Vec<String> {
    let mut verbs: Vec<String> = built_in_tools()
        .into_iter()
        .filter_map(|t| t.verb)
        .collect();
    // Project's verbs no tool forwards to are served all the same.
    verbs.extend(projctl::MUTATING.iter().map(|v| v.to_string()));
    verbs.extend(
        [
            "proj.get",
            "proj.highlight",
            "proj.new",
            "proj.open",
            "proj.reload",
        ]
        .map(String::from),
    );
    verbs.sort();
    verbs.dedup();
    verbs
}

/// The names a mounted namespace may not take: the built-in namespaces and
/// the first segment of every built-in wire verb (`doc`, `cell`, `tab`,
/// ...), which a namespace's `<namespace>.<verb>` would shadow.
pub(crate) fn reserved_namespaces() -> Vec<String> {
    let mut names: Vec<String> = BUILT_IN_NAMESPACES.iter().map(|s| s.to_string()).collect();
    for verb in built_in_verbs() {
        let first = verb.split('.').next().unwrap_or(&verb);
        names.push(first.to_string());
    }
    names.sort();
    names.dedup();
    names
}

/// MCP's limit on a tool name.
const TOOL_NAME_MAX: usize = 64;

/// Whether `ns` is a namespace's shape: `[a-z][a-z0-9]*`.
fn namespace_shape(ns: &str) -> bool {
    let mut chars = ns.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Whether `verb` is a mounted verb's shape: `[a-z0-9][a-z0-9.-]*`.
fn verb_shape(verb: &str) -> bool {
    let mut chars = verb.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
}

/// The tests' shorthand for [`validate_namespaces_from`] with every
/// namespace `main`'s.
#[cfg(test)]
pub(crate) fn validate_namespaces(
    namespaces: Vec<ControlNamespace>,
) -> (Vec<ControlNamespace>, Vec<String>) {
    let (kept, errors) =
        validate_namespaces_from(namespaces.into_iter().map(|n| (None, n)).collect());
    (kept, errors.into_iter().map(|(_, e)| e).collect())
}

/// The namespaces an extension mounts, less those left out, and a line
/// for each left out: a bad or reserved name, one repeated, or a tool
/// whose verb is malformed, or whose tool name is too long or repeats
/// another's. Each namespace says where it came from: `None` for the ones
/// `main` passed, an extension plugin's file name (#2330) for its own, which
/// the line for one left out names; each line comes with that origin.
pub(crate) fn validate_namespaces_from(
    namespaces: Vec<(Option<String>, ControlNamespace)>,
) -> (Vec<ControlNamespace>, Vec<(Option<String>, String)>) {
    let reserved = reserved_namespaces();
    let mut names: Vec<String> = built_in_tools().into_iter().map(|t| t.name).collect();
    let mut kept: Vec<ControlNamespace> = Vec::new();
    let mut errors = Vec::new();
    'next: for (origin, ns) in namespaces {
        let from = origin
            .as_ref()
            .map_or_else(String::new, |f| format!(" from plugin {f}"));
        let n = &ns.namespace;
        if !namespace_shape(n) {
            errors.push((
                origin.clone(),
                format!("control namespace '{n}'{from} left out: a namespace is lowercase letters and digits, starting with a letter"),
            ));
            continue;
        }
        if reserved.contains(n) {
            errors.push((
                origin.clone(),
                format!(
                    "control namespace '{n}'{from} left out: the suite's own verbs use that name"
                ),
            ));
            continue;
        }
        if kept.iter().any(|k| &k.namespace == n) {
            errors.push((
                origin.clone(),
                format!(
                    "control namespace '{n}'{from} left out: an earlier namespace has that name"
                ),
            ));
            continue;
        }
        let mut own = Vec::new();
        for t in &ns.tools {
            let why = if !verb_shape(&t.verb) {
                Some(format!(
                    "its verb '{}' is not lowercase letters, digits, '.' and '-'",
                    t.verb
                ))
            } else {
                let name = tool_name(n, &t.verb);
                if name.len() > TOOL_NAME_MAX {
                    Some(format!(
                        "its tool {name} is longer than {TOOL_NAME_MAX} characters"
                    ))
                } else if names.contains(&name) || own.contains(&name) {
                    Some(format!("its tool {name} repeats another tool's name"))
                } else {
                    own.push(name);
                    None
                }
            };
            if let Some(why) = why {
                errors.push((
                    origin.clone(),
                    format!("control namespace '{n}'{from} left out: {why}"),
                ));
                continue 'next;
            }
        }
        names.extend(own);
        kept.push(ns);
    }
    (kept, errors)
}

/// A mounted tool's entry: its definition with the suite's `tab` and
/// `target` added to its schema, annotated.
fn mounted_entry(ns: &ControlNamespace, t: &ControlTool) -> ToolEntry {
    let name = tool_name(&ns.namespace, &t.verb);
    let mut schema = match &t.input_schema {
        Json::Obj(_) => t.input_schema.clone(),
        _ => Json::obj(vec![("type", Json::Str("object".into()))]),
    };
    if let Json::Obj(pairs) = &mut schema {
        if !pairs.iter().any(|(k, _)| k == "properties") {
            pairs.push(("properties".into(), Json::obj(vec![])));
        }
        if let Some((_, Json::Obj(props))) = pairs.iter_mut().find(|(k, _)| k == "properties") {
            let kinds = if ns.kinds.is_empty() {
                ns.namespace.clone()
            } else {
                ns.kinds.join(" or ")
            };
            let mut extra = vec![tab_prop(&kinds), target_prop()];
            if ns.kinds.is_empty() {
                extra.remove(0);
            }
            for (k, v) in extra {
                if !props.iter().any(|(p, _)| p == k) {
                    props.push((k.into(), v));
                }
            }
        }
    }
    let def = Json::obj(vec![
        ("name", Json::Str(name.clone())),
        ("description", Json::Str(t.description.clone())),
        ("inputSchema", schema),
    ]);
    ToolEntry {
        def: annotate(def, t.read_only, t.destructive),
        name,
        verb: Some(format!("{}.{}", ns.namespace, t.verb)),
    }
}

/// Every tool: the built-in ones, then `mounted`'s, in order.
pub(crate) fn all_tools(mounted: &[ControlNamespace]) -> Vec<ToolEntry> {
    let mut out = built_in_tools();
    for ns in mounted {
        out.extend(ns.tools.iter().map(|t| mounted_entry(ns, t)));
    }
    out
}

/// Run tool `name` with `args` against the suite whose discovery files
/// are in `dir`: `suite_list` lists them, any other tool's verb goes to the
/// one `target` names (the only one when there is one), `target` taken out
/// of the arguments.
pub(crate) fn call_tool(
    tools: &[ToolEntry],
    dir: &Path,
    name: &str,
    args: &Json,
) -> Result<String, String> {
    let entry = tools
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("unknown tool: {name}"))?;
    let Some(verb) = &entry.verb else {
        return Ok(ctlcore::client::list_running(dir, "suite").to_string());
    };
    let target = args.get_str("target");
    let client = ctlcore::client::resolve_target_for_new(dir, "suite", target)?
        .ok_or_else(|| NOT_RUNNING.to_string())?;
    let args = match args {
        Json::Obj(pairs) => Json::Obj(
            pairs
                .iter()
                .filter(|(k, _)| k != "target")
                .cloned()
                .collect(),
        ),
        _ => Json::obj(vec![]),
    };
    client.call(verb, args).map(|j| j.to_string())
}

/// `suite --mcp`: serve MCP over stdio until stdin closes, with the
/// built-in tools and `mounted`'s, each call forwarded to the running
/// suite under config root `root`. Opens no window and starts no suite.
pub(crate) fn serve_mcp(root: &Path, mounted: &[ControlNamespace]) -> std::io::Result<()> {
    let tools = all_tools(mounted);
    let dir = crate::harness::control_dir(root);
    let handler = |name: &str, args: &Json| call_tool(&tools, &dir, name, args);
    McpServer {
        name: "suite",
        version: buildinfo::long_version(env!("CARGO_PKG_VERSION")),
        tools: Json::Arr(tools.iter().map(|t| t.def.clone()).collect()),
        handler: &handler,
    }
    .run()
}

/// The skill `suite install skill` writes: how an agent drives the suite,
/// then every tool by namespace, so the list never lags the table.
pub(crate) fn skill_text(tools: &[ToolEntry]) -> String {
    let mut text = include_str!("skill.md").to_string();
    text.push_str("\n## Tools\n\n");
    for t in tools {
        let description = t.def.get_str("description").unwrap_or_default();
        let first = description.split(". ").next().unwrap_or(description);
        let first = first.trim_end_matches('.');
        let read_only = t
            .def
            .get("annotations")
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let mark = if read_only { " (read-only)" } else { "" };
        text.push_str(&format!("- `{}`{mark}: {first}.\n", t.name));
    }
    text
}

/// What `args` (the command line after the program) asks of an agent's
/// way in, run here: `--mcp` serves MCP over stdio (with `mounted`'s tools,
/// against the suites under config root `root`) until stdin closes, and
/// `install skill` writes the skill. The exit code, or `None` for a run
/// that is neither.
pub(crate) fn agent_mode(
    args: &[std::ffi::OsString],
    root: &Path,
    mounted: Vec<(Option<String>, ControlNamespace)>,
) -> Option<i32> {
    let args: Vec<&str> = args.iter().map(|a| a.to_str().unwrap_or("")).collect();
    match args.as_slice() {
        ["--mcp"] => {
            let (mounted, errors) = validate_namespaces_from(mounted);
            for (_, e) in errors {
                eprintln!("suite: {e}");
            }
            Some(match serve_mcp(root, &mounted) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("suite --mcp: {e}");
                    1
                }
            })
        }
        ["install", "skill"] => {
            let (mounted, _) = validate_namespaces_from(mounted);
            let text = skill_text(&all_tools(&mounted));
            Some(match ctlcore::install_skill("suite", &text) {
                Ok(summary) => {
                    println!("{summary}");
                    0
                }
                Err(e) => {
                    eprintln!("suite install skill: {e}");
                    1
                }
            })
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "control_tools_tests.rs"]
mod tests;

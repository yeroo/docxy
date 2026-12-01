//! Word control verbs over live document tabs (#2327): terminal docxy's
//! `doc.*` names and reply shapes, through the suite's own edit path
//! ([`DocTab::edit_with`], the one a ribbon command takes), so an agent's
//! edit is one step on the tab's undo stack and dirties it as a keypress
//! would. GPUI-free: the host applies the [`Effect`].
use crate::control::{Effect, Want, resolve_tab};
use crate::*;
use ctlcore::json::Json;
use docxcore::agent;
use docxcore::editor::{Caret, FoundMatch, Match};

/// What a write verb says while the header or footer is open for editing:
/// the keys go to it, so an edit or undo of the body would land where the
/// person is not looking.
pub(crate) const HF_OPEN: &str = "the header or footer is being edited: close it first";

/// What a write verb says while a new comment is being written: the bar
/// comments on the selection, which an edit would move.
pub(crate) const COMMENT_OPEN: &str = "a comment is being written: post or cancel it first";

/// What a write verb says on a document that is still being converted.
const PENDING: &str = "this document has not been converted yet: open its tab first";

/// The Word verbs, with whether each only reads. `doc.save` is the suite's
/// own `save`/`save-as` ([`crate::control_suite`]).
pub(crate) const DOC_VERBS: &[(&str, bool)] = &[
    ("doc.path", true),
    ("doc.outline", true),
    ("doc.read", true),
    ("doc.find", true),
    ("doc.export", true),
    ("doc.stats", true),
    ("doc.metadata", true),
    ("doc.comments", true),
    ("doc.notes", true),
    ("doc.header", true),
    ("doc.footer", true),
    ("doc.replace-range", false),
    ("doc.insert", false),
    ("doc.append", false),
    ("doc.replace-all", false),
    ("doc.format", false),
    ("doc.set-style", false),
    ("doc.undo", false),
    ("doc.redo", false),
    ("doc.save", false),
];

/// Whether `verb` is a Word verb that changes the document.
pub(crate) fn doc_writes(verb: &str) -> bool {
    DOC_VERBS.iter().any(|&(v, read)| v == verb && !read) && verb != "doc.save"
}

/// The suite's state a Word verb needs beyond its tab.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DocPolicy {
    /// Review shows No Markup or Original: text that is not the
    /// document's, so nothing is edited ([`crate::VIEW_ONLY_STATUS`]).
    pub view_only: bool,
}

/// Run Word verb `verb` on the tab its `tab` argument names, else the
/// active one. `None` when `verb` is not a Word verb (`doc.save` is the
/// host's).
pub(crate) fn doc_verb(
    tabs: &mut [DocTab],
    active: usize,
    verb: &str,
    args: &Json,
    policy: DocPolicy,
) -> Option<Result<(Json, Effect), String>> {
    if !DOC_VERBS.iter().any(|&(v, _)| v == verb) || verb == "doc.save" {
        return None;
    }
    Some((|| {
        let index = resolve_tab(tabs, active, args.get("tab"), Want::Word)?;
        let tab = &mut tabs[index];
        if doc_writes(verb) {
            refuse_doc_write(tab, policy)?;
        }
        let read = |json: Json| Ok((json, Effect::default()));
        match verb {
            "doc.path" => read(path_info(tab, index)),
            "doc.outline" => read(outline(editor(tab))),
            "doc.read" => read(read_blocks(editor(tab), args)?),
            "doc.find" => read(find(editor(tab), args)?),
            "doc.export" => read(export(editor(tab), args)?),
            "doc.stats" => read(stats(editor(tab))),
            "doc.metadata" => read(metadata(tab)),
            "doc.comments" => read(comments(tab)),
            "doc.notes" => read(notes(tab)),
            "doc.header" => read(header_footer(tab, true)),
            "doc.footer" => read(header_footer(tab, false)),
            _ => write(tab, verb, args),
        }
    })())
}

/// Why `tab` takes no edit now, in the words the UI says it with.
pub(crate) fn refuse_doc_write(tab: &DocTab, policy: DocPolicy) -> Result<(), String> {
    if tab.access.locked() {
        return Err(tab.access.locked_status().into());
    }
    if policy.view_only {
        return Err(VIEW_ONLY_STATUS.into());
    }
    if tab.pending_conversion {
        return Err(PENDING.into());
    }
    if tab.hf_edit.is_some() {
        return Err(HF_OPEN.into());
    }
    if tab.comment_draft.is_some() {
        return Err(COMMENT_OPEN.into());
    }
    if let Some(d) = tab.dialogs.top().filter(|_| tab.dialogs.modal_open()) {
        return Err(format!("a dialog is open: {}", d.title));
    }
    Ok(())
}

fn editor(tab: &DocTab) -> &Editor {
    let Surface::Doc(ed) = &tab.surface else {
        unreachable!("resolve_tab gives a loaded document")
    };
    ed
}

/// An edit's effect: the view redraws and the activity dot flashes.
fn edited() -> Effect {
    Effect {
        repaint: true,
        activity: true,
        ..Effect::default()
    }
}

// ---- reads ----------------------------------------------------------------

/// `doc.path`: terminal docxy's fields for this tab, with its index and
/// title.
fn path_info(tab: &DocTab, index: usize) -> Json {
    let format = if tab.markdown {
        "markdown"
    } else if tab.bundle_html.is_some() {
        "docx-html"
    } else {
        "docx"
    };
    let path = tab
        .path
        .as_ref()
        .map_or(Json::Null, |p| Json::Str(p.display().to_string()));
    let mut fields = vec![
        ("path", path),
        ("format", Json::Str(format.into())),
        ("modified", Json::Bool(tab.dirty)),
        (
            "blocks",
            Json::Num(editor(tab).doc.content_block_count() as f64),
        ),
        ("tab", Json::Num(index as f64)),
        ("title", Json::Str(tab.title.to_string())),
    ];
    if let Some(p) = tab.pkg.as_ref().and_then(|p| p.protection().label()) {
        fields.push(("protection", Json::Str(p.into())));
    }
    if tab.access.marked_final {
        fields.push(("final", Json::Bool(true)));
    }
    if tab.access.protected {
        fields.push(("protected_view", Json::Bool(true)));
    }
    if tab.access.read_only {
        fields.push(("read_only", Json::Bool(true)));
    }
    Json::obj(fields)
}

fn outline(ed: &Editor) -> Json {
    let items = agent::outline(&ed.doc)
        .into_iter()
        .map(|h| {
            Json::obj(vec![
                ("index", Json::Num(h.index as f64)),
                ("level", Json::Num(h.level as f64)),
                ("text", Json::Str(h.text)),
            ])
        })
        .collect();
    Json::obj(vec![("headings", Json::Arr(items))])
}

fn read_blocks(ed: &Editor, args: &Json) -> Result<Json, String> {
    let n = ed.doc.content_block_count();
    let (start, end) = range_args(args, n)?;
    let blocks = agent::read(&ed.doc, start, end)?;
    let joined = blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let arr = blocks
        .into_iter()
        .map(|b| {
            let mut fields = vec![
                ("index", Json::Num(b.index as f64)),
                ("kind", Json::Str(b.kind.to_string())),
                ("text", Json::Str(b.text)),
            ];
            if let Some(level) = b.heading {
                fields.push(("heading", Json::Num(level as f64)));
            }
            Json::obj(fields)
        })
        .collect();
    Ok(Json::obj(vec![
        ("total", Json::Num(n as f64)),
        ("start", Json::Num(start as f64)),
        ("end", Json::Num(end as f64)),
        ("text", Json::Str(joined)),
        ("blocks", Json::Arr(arr)),
    ]))
}

fn find(ed: &Editor, args: &Json) -> Result<Json, String> {
    let query = args.get_str("query").ok_or("doc.find needs a 'query'")?;
    let case_sensitive = flag(args, "case_sensitive");
    let body = &ed.doc.body;
    let mut matches = Vec::new();
    for m in agent::find(&ed.doc, query, case_sensitive) {
        let mut f = vec![
            (
                "path",
                Json::Arr(m.path.iter().map(|&x| Json::Num(x as f64)).collect()),
            ),
            ("start", Json::Num(m.start as f64)),
            ("end", Json::Num(m.end as f64)),
        ];
        // A top-level paragraph's match carries its block index and text,
        // which a client feeds back to `doc.replace-range`.
        if m.path.len() == 1 {
            f.push(("block", Json::Num(m.path[0] as f64)));
            if let Some(Block::Paragraph(p)) = body.get(m.path[0]) {
                f.push(("text", Json::Str(p.plain_text())));
            }
        }
        matches.push(Json::obj(f));
    }
    Ok(Json::obj(vec![
        ("query", Json::Str(query.to_string())),
        ("count", Json::Num(matches.len() as f64)),
        ("matches", Json::Arr(matches)),
    ]))
}

/// `doc.export`: the live document as Markdown or plain text, unsaved
/// edits included.
fn export(ed: &Editor, args: &Json) -> Result<Json, String> {
    let format = args
        .get_str("format")
        .ok_or("doc.export needs a 'format' (markdown|text)")?;
    let text = match format {
        "markdown" => docxcore::markdown::to_markdown(&ed.doc),
        "text" => ed.doc.plain_text(),
        other => return Err(format!("unknown format '{other}' (markdown|text)")),
    };
    Ok(Json::obj(vec![
        ("format", Json::Str(format.to_string())),
        ("text", Json::Str(text)),
    ]))
}

fn stats(ed: &Editor) -> Json {
    let (words, chars, paragraphs, blocks) = agent::stats(&ed.doc);
    Json::obj(vec![
        ("words", Json::Num(words as f64)),
        ("chars", Json::Num(chars as f64)),
        ("paragraphs", Json::Num(paragraphs as f64)),
        ("blocks", Json::Num(blocks as f64)),
    ])
}

/// `doc.metadata`: `docProps/core.xml`'s properties that are set.
fn metadata(tab: &DocTab) -> Json {
    let props = tab
        .pkg
        .as_ref()
        .and_then(|p| p.part("docProps/core.xml"))
        .map(|b| docxcore::field::parse_core_props(std::str::from_utf8(b).unwrap_or("")))
        .unwrap_or_default();
    let mut fields: Vec<(&str, Json)> = Vec::new();
    for (key, val) in [
        ("title", &props.title),
        ("author", &props.author),
        ("subject", &props.subject),
        ("keywords", &props.keywords),
        ("comments", &props.comments),
        ("last_saved_by", &props.last_saved_by),
        ("revision", &props.revision),
    ] {
        if !val.is_empty() {
            fields.push((key, Json::Str(val.clone())));
        }
    }
    if let Some(dt) = &props.created {
        fields.push(("created", Json::Str(docxcore::field::format_iso(dt))));
    }
    if let Some(dt) = &props.modified {
        fields.push(("modified", Json::Str(docxcore::field::format_iso(dt))));
    }
    Json::obj(fields)
}

/// `doc.comments`: the comments the review pane lists and a save writes
/// ([`live_comments`]): an undone Add Comment is not among them.
fn comments(tab: &DocTab) -> Json {
    let items = live_comments(tab, &editor(tab).doc)
        .iter()
        .map(|c| {
            Json::obj(vec![
                ("id", Json::Str(c.id.clone())),
                ("author", Json::Str(c.author.clone())),
                ("initials", Json::Str(c.initials.clone())),
                ("date", Json::Str(c.date.clone())),
                ("text", Json::Str(c.text.clone())),
                ("anchor", Json::Str(c.quoted.clone())),
                ("resolved", Json::Bool(c.resolved)),
            ])
        })
        .collect();
    Json::obj(vec![("comments", Json::Arr(items))])
}

/// `doc.notes`: footnotes then endnotes, in file order.
fn notes(tab: &DocTab) -> Json {
    let items = tab
        .notes
        .iter()
        .map(|n| {
            let kind = if n.endnote { "endnote" } else { "footnote" };
            Json::obj(vec![
                ("id", Json::Num(n.id as f64)),
                ("kind", Json::Str(kind.to_string())),
                ("text", Json::Str(n.text.clone())),
            ])
        })
        .collect();
    Json::obj(vec![("notes", Json::Arr(items))])
}

/// `doc.header` / `doc.footer`: the last section's default header or
/// footer, as the editor's live section properties apply it; empty when
/// there is none.
fn header_footer(tab: &DocTab, is_header: bool) -> Json {
    let blocks = tab
        .pkg
        .as_ref()
        .and_then(|pkg| {
            let parts = crate::hf::resolve(editor(tab), pkg);
            let part = parts
                .last()?
                .get(is_header, docxcore::package::HeaderVariant::Default)?;
            pkg.header_footer_blocks(&part.part_name)
        })
        .unwrap_or_default();
    let items = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            Json::obj(vec![
                ("index", Json::Num(i as f64)),
                ("kind", Json::Str(agent::block_kind(b).to_string())),
                ("text", Json::Str(b.plain_text())),
            ])
        })
        .collect();
    Json::obj(vec![("blocks", Json::Arr(items))])
}

// ---- writes ---------------------------------------------------------------

fn write(tab: &mut DocTab, verb: &str, args: &Json) -> Result<(Json, Effect), String> {
    let total = |tab: &DocTab| Json::Num(editor(tab).doc.content_block_count() as f64);
    match verb {
        "doc.replace-range" => {
            let start = args
                .get_usize("start")
                .ok_or("doc.replace-range needs a 'start' index")?;
            let end = args.get_usize("end").unwrap_or(start);
            let text = args
                .get_str("text")
                .ok_or("doc.replace-range needs 'text'")?;
            let replaced = if flag(args, "markdown") {
                // Checked before the package gains a list or a style.
                agent::validate_replace_range(&editor(tab).doc, start, end)?;
                let blocks = markdown_blocks(tab, text)?;
                edit(tab, "Replace", Span::replacing(start, end), |ed| {
                    agent::replace_range_blocks(ed, start, end, blocks).map(|r| r.0)
                })?
            } else {
                edit(tab, "Replace", Span::replacing(start, end), |ed| {
                    agent::replace_range(ed, start, end, text).map(|r| r.0)
                })?
            };
            Ok((
                Json::obj(vec![
                    ("replaced", Json::Num(replaced as f64)),
                    ("total", total(tab)),
                ]),
                edited(),
            ))
        }
        "doc.insert" => {
            let at = args
                .get_usize("at")
                .ok_or("doc.insert needs an 'at' index")?;
            let text = args.get_str("text").ok_or("doc.insert needs 'text'")?;
            if flag(args, "markdown") {
                agent::validate_insert_at(&editor(tab).doc, at)?;
                let blocks = markdown_blocks(tab, text)?;
                edit(tab, "Insert", Span::inserting(at), |ed| {
                    agent::insert_blocks(ed, at, blocks)
                })?;
            } else {
                edit(tab, "Insert", Span::inserting(at), |ed| {
                    agent::insert(ed, at, text)
                })?;
            }
            Ok((Json::obj(vec![("total", total(tab))]), edited()))
        }
        "doc.append" => {
            let text = args.get_str("text").ok_or("doc.append needs 'text'")?;
            let end = Span::inserting(editor(tab).doc.content_block_count());
            if flag(args, "markdown") {
                let blocks = markdown_blocks(tab, text)?;
                edit(tab, "Insert", end, |ed| {
                    agent::append_blocks(ed, blocks);
                    Ok(())
                })?;
            } else {
                edit(tab, "Insert", end, |ed| {
                    agent::append(ed, text);
                    Ok(())
                })?;
            }
            Ok((Json::obj(vec![("total", total(tab))]), edited()))
        }
        "doc.replace-all" => {
            let query = args
                .get_str("query")
                .ok_or("doc.replace-all needs a 'query'")?;
            let text = args.get_str("text").ok_or("doc.replace-all needs 'text'")?;
            if query.is_empty() {
                return Err("doc.replace-all needs a non-empty 'query'".into());
            }
            let case_sensitive = flag(args, "case_sensitive");
            // The UI's Replace All: what Find shows, read-only matches left
            // alone and counted.
            let (replaced, read_only) = tab
                .edit_with(|ed| {
                    let (n, ro) = replace_all_keeping_caret(ed, query, text, case_sensitive);
                    ((n, ro), n > 0)
                })
                .unwrap_or_default();
            let mut fields = vec![("replaced", Json::Num(replaced as f64))];
            if read_only > 0 {
                fields.push(("read_only_skipped", Json::Num(read_only as f64)));
            }
            let effect = if replaced > 0 {
                edited()
            } else {
                Effect::default()
            };
            Ok((Json::obj(fields), effect))
        }
        "doc.format" => {
            let start = args
                .get_usize("start")
                .ok_or("doc.format needs a 'start' index")?;
            let end = args.get_usize("end").unwrap_or(start);
            let patch = args.get("patch").ok_or("doc.format needs a 'patch'")?;
            let patch = agent::RunPatch::parse(&patch_pairs(patch)?)?;
            let formatted = edit(tab, "Font", Span::KEEPS_TEXT, |ed| {
                agent::format_range(ed, start, end, &patch)
            })?;
            Ok((
                Json::obj(vec![("formatted", Json::Num(formatted as f64))]),
                edited(),
            ))
        }
        "doc.set-style" => {
            let start = args
                .get_usize("start")
                .ok_or("doc.set-style needs a 'start' index")?;
            let end = args.get_usize("end").unwrap_or(start);
            let style = args.get_str("style");
            let align = args.get_str("align").map(parse_align).transpose()?;
            agent::validate_set_style_range(&editor(tab).doc, start, end, style, align)?;
            if let (Some(s), Some(pkg)) = (style.filter(|s| *s != "Normal"), tab.pkg.as_mut()) {
                pkg.ensure_styles(&[s]);
            }
            let styled = edit(tab, "Style", Span::KEEPS_TEXT, |ed| {
                agent::set_style_range(ed, start, end, style, align)
            })?;
            Ok((
                Json::obj(vec![("styled", Json::Num(styled as f64))]),
                edited(),
            ))
        }
        "doc.undo" | "doc.redo" => {
            let undo = verb == "doc.undo";
            // The QAT's Undo, on the body editor (the header's is refused
            // above): what a step took or brought back of a comment follows
            // through `live_comments`.
            let done = tab
                .edit_with(|ed| {
                    let done = if undo { ed.undo() } else { ed.redo() };
                    (done, done)
                })
                .unwrap_or(false);
            let effect = if done { edited() } else { Effect::default() };
            Ok((Json::obj(vec![("done", Json::Bool(done))]), effect))
        }
        other => Err(format!("unknown verb '{other}'")),
    }
}

/// Where an edit lands among the top-level blocks as they were before it:
/// the caret and selection the person had follow it ([`follow`]).
#[derive(Clone, Copy, Debug)]
struct Span {
    /// The first block it replaces, or the one it inserts before.
    start: usize,
    /// How many blocks it replaces.
    replaced: usize,
    /// Whether text moves: a format or style change leaves every block
    /// and offset where it was.
    moves_text: bool,
}

impl Span {
    const KEEPS_TEXT: Span = Span {
        start: 0,
        replaced: 0,
        moves_text: false,
    };

    fn replacing(start: usize, end: usize) -> Self {
        Span {
            start,
            replaced: end.saturating_sub(start) + 1,
            moves_text: true,
        }
    }

    fn inserting(at: usize) -> Self {
        Span {
            start: at,
            replaced: 0,
            moves_text: true,
        }
    }
}

/// Where `c` is after an edit over `span` that changed the block count by
/// `delta`: in place before it, moved by `delta` after it, and `None` inside
/// the blocks it replaced.
fn follow(c: &Caret, span: Span, delta: isize) -> Option<Caret> {
    let block = *c.path.first()?;
    if !span.moves_text || block < span.start {
        return Some(c.clone());
    }
    if block >= span.start + span.replaced {
        let mut moved = c.clone();
        moved.path[0] = block.checked_add_signed(delta)?;
        return Some(moved);
    }
    None
}

/// The ribbon's Replace All ([`Editor::replace_all_visible`]'s matches and
/// replace, one undo step), the person's caret and selection kept on their
/// text: each moves by what the matches before it in its paragraph grew
/// or shrank, and one inside a match goes to its start. The number
/// replaced and the read-only matches left alone.
fn replace_all_keeping_caret(
    ed: &mut Editor,
    query: &str,
    with: &str,
    case_sensitive: bool,
) -> (usize, usize) {
    let (caret, anchor) = (ed.caret.clone(), ed.anchor.clone());
    let (editable, read_only): (Vec<FoundMatch>, Vec<FoundMatch>) = ed
        .find_visible(query, case_sensitive)
        .into_iter()
        .partition(|m| m.editable);
    let matches: Vec<Match> = editable.iter().map(FoundMatch::to_match).collect();
    let replaced = ed.replace_matches(matches.clone(), with);
    if replaced > 0 {
        let width = with.chars().count();
        ed.caret = past_matches(&caret, &matches, width);
        ed.anchor = anchor.map(|a| past_matches(&a, &matches, width));
        ed.clamp();
    }
    (replaced, read_only.len())
}

/// Where `c` is once every match of `matches` (offsets before the
/// replace) became `width` characters: past those before it in its
/// paragraph, at the start of one it was inside.
fn past_matches(c: &Caret, matches: &[Match], width: usize) -> Caret {
    let mut offset = c.offset as isize;
    for m in matches.iter().filter(|m| m.path == c.path) {
        if m.end <= c.offset {
            offset += width as isize - (m.end - m.start) as isize;
        } else if m.start < c.offset {
            offset += m.start as isize - c.offset as isize;
        }
    }
    Caret {
        path: c.path.clone(),
        offset: offset.max(0) as usize,
    }
}

/// Run `f` on the body editor as one host edit ([`DocTab::edit_with`]) and
/// one undo step named `name` ([`Editor::one_step`]: a replace is a delete
/// and an insert to the editor): the tab turns dirty only when it
/// succeeds. The person's caret and selection stay on their text: the
/// agent's edit moves them only as far as the blocks before them moved
/// ([`follow`]); one inside the replaced blocks goes to the edit's start,
/// with no selection.
fn edit<R>(
    tab: &mut DocTab,
    name: &str,
    span: Span,
    f: impl FnOnce(&mut Editor) -> Result<R, String>,
) -> Result<R, String> {
    tab.edit_with(|ed| {
        let before = ed.doc.content_block_count();
        let (caret, anchor) = (ed.caret.clone(), ed.anchor.clone());
        let mut out = Err(String::new());
        ed.one_step(name, |ed| out = f(ed));
        let ok = out.is_ok();
        if ok {
            let delta = ed.doc.content_block_count() as isize - before as isize;
            let caret = follow(&caret, span, delta);
            let anchor = anchor.map(|a| follow(&a, span, delta));
            match (caret, anchor) {
                (Some(c), None) => (ed.caret, ed.anchor) = (c, None),
                (Some(c), Some(Some(a))) => (ed.caret, ed.anchor) = (c, Some(a)),
                _ => (ed.caret, ed.anchor) = (Caret::top(span.start, 0), None),
            }
            ed.clamp();
        } else {
            (ed.caret, ed.anchor) = (caret, anchor);
        }
        (out, ok)
    })
    .unwrap_or_else(|| Err("that tab is not a document".into()))
}

/// Markdown `text` as blocks to splice into `tab`, its lists on the
/// document's own list ids as Bullets and Numbering put them (#2180,
/// [`ListIds`]) and its paragraph styles defined in the package. A tab
/// with no package yet keeps docxy's own lists and gets their part with
/// its first save, as a Bullets click does.
fn markdown_blocks(tab: &mut DocTab, text: &str) -> Result<Vec<Block>, String> {
    // Track Changes cannot record whole paragraphs replaced.
    if editor(tab).track_changes() {
        return Err(
            "Track Changes is on: a Markdown splice is not recorded as a tracked change; \
             use plain text (no 'markdown'), or turn Track Changes off"
                .to_string(),
        );
    }
    let mut blocks = agent::parse_markdown_blocks(text)?;
    let (bullets, numbers) = agent::referenced_numbering_kinds(&blocks);
    if bullets || numbers {
        let ids = ListIds::of_package(tab.pkg.as_ref());
        for b in blocks.iter_mut() {
            if let Block::Paragraph(p) = b {
                p.props.num_id = match p.props.num_id {
                    Some(1) => Some(ids.id(true)),
                    Some(2) => Some(ids.id(false)),
                    other => other,
                };
            }
        }
        for (wanted, bullet) in [(bullets, true), (numbers, false)] {
            if wanted {
                ids.define(tab.pkg.as_mut(), bullet);
            }
        }
    }
    let styles = agent::referenced_style_ids(&blocks);
    if let (false, Some(pkg)) = (styles.is_empty(), tab.pkg.as_mut()) {
        pkg.ensure_styles(&styles);
    }
    Ok(blocks)
}

/// `doc.format`'s `patch` as `agent::RunPatch`'s pairs: scalars as text.
fn patch_pairs(patch: &Json) -> Result<Vec<(String, String)>, String> {
    let Json::Obj(pairs) = patch else {
        return Err("doc.format needs a 'patch' object".to_string());
    };
    Ok(pairs
        .iter()
        .map(|(k, v)| {
            let text = match v {
                Json::Str(s) => s.clone(),
                Json::Bool(b) => b.to_string(),
                Json::Num(n) => n.to_string(),
                Json::Null | Json::Arr(_) | Json::Obj(_) => String::new(),
            };
            (k.clone(), text)
        })
        .collect())
}

fn parse_align(s: &str) -> Result<docxcore::model::Align, String> {
    use docxcore::model::Align;
    match s {
        "left" => Ok(Align::Left),
        "center" => Ok(Align::Center),
        "right" => Ok(Align::Right),
        "justify" => Ok(Align::Justify),
        other => Err(format!(
            "bad align '{other}' (want left/center/right/justify)"
        )),
    }
}

fn flag(args: &Json, key: &str) -> bool {
    args.get(key).and_then(Json::as_bool).unwrap_or(false)
}

/// An optional block range from `{start, end}` or `{range: "a..b"}`, the
/// whole document by default.
fn range_args(args: &Json, n: usize) -> Result<(usize, usize), String> {
    if n == 0 {
        return Err("document is empty".into());
    }
    let mut start = args.get_usize("start");
    let mut end = args.get_usize("end");
    if let Some(r) = args.get_str("range") {
        let (a, b) = parse_range_str(r)?;
        start = start.or(a);
        end = end.or(b);
    }
    let start = start.unwrap_or(0);
    let end = end.unwrap_or(n - 1);
    agent::bounds(start, end, n)?;
    Ok((start, end))
}

/// `"a..b"`, `"a.."`, `"..b"` or `"a"` as optional bounds.
fn parse_range_str(s: &str) -> Result<(Option<usize>, Option<usize>), String> {
    let parse = |t: &str| -> Result<Option<usize>, String> {
        let t = t.trim();
        if t.is_empty() {
            Ok(None)
        } else {
            t.parse::<usize>()
                .map(Some)
                .map_err(|_| format!("bad range bound '{t}'"))
        }
    };
    match s.trim().split_once("..") {
        Some((a, b)) => Ok((parse(a)?, parse(b)?)),
        None => {
            let v = parse(s)?;
            Ok((v, v))
        }
    }
}

#[cfg(test)]
#[path = "control_doc_tests.rs"]
mod tests;

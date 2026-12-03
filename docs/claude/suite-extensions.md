# Suite extensions

Notes moved from `CLAUDE.md` (#1903). Read them before changing the suite as a library (`run(ext::Extensions)`), its extension surfaces (Mail tabs, `ext::DocView`) and tab tear-off. This file is not loaded automatically: the `CLAUDE.md` index (Area notes) points here. Paths are from the repository root. Add this area's new notes here as `##` sections.

## Extension surfaces and torn-off tabs

- The suite is a library (package `docxy-suite`, lib `docxy_suite`, still
  rooted at `suite/docxy/src/main.rs`) with `run(ext::Extensions)`; the
  `suite` binary (`src/bin/suite.rs`) passes no extension but its PDF engine
  (`pdf: Some(docxy_pdf_engine::engine())`, #2337), so the public build is
  unchanged. A build that links an extension calls `run` itself, and its
  host exe must pass `docxy_pdf_engine::engine()` too to keep the PDF view
  (`docs/claude/pdf-view.md`); no extension, edition or private repository
  is named here.
- `ext::Extensions::mail` is a factory (`Rc<dyn Fn(&mut App) ->
  Result<Box<dyn TabSurface>, String>>`) for Mail tabs. `Surface::Ext` holds
  the `TabSurface` (`view`, `focus_handle`, `title`, `set_dark`); a Mail tab
  still drawn as the placeholder gets it in `attach_ext_surfaces` (render, and
  File > New > Mail), and a refusal stays on the tab's status line
  (`Mail: ...`), not asked again. It saves as nothing (`hot_bytes`, the
  session's placeholder rule). While the tab is active the suite draws no
  ribbon row (the view draws its own) unless the surface describes one
  (#1870, below), its root focus goes on to the view
  (`focus_ext_surface`), keys the view does not stop bubble to `route_key`,
  and `ext::ShowBackstage` opens File (where the tab may add its own pages,
  and `ext::CloseTab` closes it: #1923, below; `ext::ShowBackstagePage` opens
  File on one of those pages: #2204, below). The theme's light/dark reaches it in
  `apply_theme`.
- Tearing a tab off (`tab_tear.rs`): a chip's drag (#545) noted by
  `on_drag_move` and let go away from the strip (more than `MARGIN` above or
  below the chip, or out of the window) moves the tab through
  `new_window_at` (New Window, #587, with the new window's top-left near the
  release); a release on the strip row still reorders. The window's mouse-up
  listener (`tab_tear_release`, registered with the gesture listeners) takes
  that release. One tab cannot tear (New Window's refusal on the status
  line). Not done: dropping a tab onto another window's strip (gpui drags do
  not cross windows), a harness verb for it.

## Embedded document view (#1873)

- `ext::DocView` (`suite/docxy/src/doc_view.rs`, with `ext::LinkClick`; its
  editing mode is below, #1947) is a public gpui entity an extension's view embeds: `cx.new(|cx|
  DocView::new(doc, Some(pkg), cx))`, `set_document`, `set_link_click`,
  `on_link`, `set_content_dark`, `zoom`/`set_zoom`, `selected_text`,
  `focus_handle` (give it as the tab's `TabSurface::focus_handle`). It fills
  its parent and draws the document with the suite's own renderer in the
  flow (Web Layout) style: `block_el` with `RenderCtx::ent` a `DocTarget`,
  `Suite(Entity<Docxy>)` for every suite story (each arm forwards to exactly
  the `Docxy` method the closures called before; only it fills `DOC_WORDS`
  and `DOC_ROWS`) or `Embed(view, words)`, whose painted pieces go to the
  view's own `Words`. The shared renderer records no links: the view
  derives its link spans from its words (`link_at`, `resolve_para`).
- Read-only (the default; editable, see "Editing mode (#1947)"): no caret
  is drawn (`caret_path` empty), nothing edits.
  Press, drag and Shift+press select (`place_click_caret`); Ctrl+A selects
  all; Ctrl+C writes the text and RTF through the document tabs' own path
  (`clip_payload`, `ClipboardStore::write_rich` with its `rtf_follows`
  gate), to the run's private clipboard in a harness instance
  (`doc_view::set_harness`, set in `run()`).
  Up/Down, Page Up/Down and (Ctrl+)Home/End scroll; Ctrl+=, Ctrl+-, Ctrl+0
  and Ctrl+wheel zoom by a tenth within 50%..300% (`step_zoom`, rounded to a
  tenth; the Project chart's `project::wheel_px` / `wheel_step`: a whole
  line steps, a fractional line counts as its pixels, pixels sum to 40). gpui's scroll
  area has already moved by a Ctrl+wheel, so the offset of the last render
  is put back (as the Project chart does). The view draws no table
  selection zones (`table_el`'s `selects` needs `DocTarget::is_suite`,
  #2003). Every other key bubbles to the suite; Tab and Shift+Tab (global
  actions) do nothing on an extension tab.
- Hyperlinks: a secondary press (Ctrl, ⌘ on macOS) on a link calls
  `on_link` with the URL (or `#bookmark`) and selects nothing, in either
  mode; in `LinkClick::Click` mode a plain press released without a drag
  does too. Only a press on a painted word or unit is on a link
  (`DocTarget::begin_select`'s `on_piece`): a press beside a row lands on
  the row's nearest stop, never a link. The callback runs deferred (`window.defer`), outside the view's
  update. The view never opens a link. The target is docxcore's
  `link_url` (`target#anchor` for a link with both, #1916). The link
  under the pointer and the hand cursor: "Link hover and the hand cursor (#1916)" below.
- Colours: the chrome (scroll bar, selection) is the theme's; the document
  is a white page in Print Layout's palette (`content_look`, `page_pal`) unless
  `set_content_dark(true)` on a dark theme, which draws on the host's page
  colour if it set one (#2003), else the theme's background, with the
  document's colours mapped against it as Word's dark mode maps them
  (`dark_page_pal`, #2079: `docs/claude/suite-document.md`).
  A link draws in its run's colour (#1906); only a link without one takes
  the palette's `Pal::link`: `LINK` `#2F6FDB` on the white page, `LINK_DARK`
  `#6CA0F0` on the dark one (7.5:1 on the stock `#0A0A0A`). HTML import
  colours every link `0563C1` and Word's Hyperlink style does too (about
  3.4:1 on `#0A0A0A`), so with dark mode for content such a link is
  lightened, hue kept, to 4.5:1 on the page (#2079), as any dark authored
  ink is.
- Pictures: the view's `pictures::Cache` is registered with
  `pictures::register_extra` and never reads `Docxy`: `set_document` and
  its release queue what it gave up (`queue_release`), the windows'
  `release_pictures` / `release_all_pictures` drain the queue, and
  `other_windows_picture_ids` counts every registered cache's live ids, so
  neither side drops a decode the other still draws.
- Harness: a script's `ext fixture` line (`uiharness::launch::request_ext_fixture`,
  marker `<root>/docxy/ext-fixture`, read under `--harness` only) installs
  `ext_fixture` as Mail when the build links none: a header over a DocView
  of a document built in code (`fixture_document`), recording each link.
  `ext-doc-read` (blocks, tables, pictures, links, selection,
  selected_paragraphs, zoom, scroll_y, max_scroll_y, scroll_x,
  max_scroll_x, text_width, table_widths, link_click,
  content_dark, focused, links_followed, link_calls; the page fields are
  #2003's, below), `ext-doc-set
  {link_click, content_dark}`, the regions `ext-doc-view`,
  `ext-doc-link:<n>[:left]` (`:left` 8 px left of the span, at mid-height),
  `ext-doc-picture:<n>` (#1998) and `ext-doc-word:<text>[:start|:end]` (`:end` a pixel
  past the last character), and `pointer-click`'s `ctrl`.
  `uiharness/cases/ext-doc-view.uit` drives it (run on Linux under
  `scripts/ui-linux.py`). `suite/docxy/tests/ext_doc_view_api.rs` holds the
  public API to what an extension crate needs, from outside the crate.
- Tables fit the view (#1895), as in a document tab's Web Layout (see
  `docs/claude/docx-editing.md`'s "Web Layout fits tables"): the view's
  text width comes from a last in-flow `w_full` zero-height probe in
  `ext-doc-scroll` (`text_w`), and `ext-doc-scroll` scrolls on both axes
  under the suite's document scrollbars (#2080, `doc_scrollbar`: 12 px
  strips over the view's right and bottom edges, shown while their axis
  overflows, the caret reveal keeping clear of the horizontal one; `ext-doc-vbar`, `ext-doc-hbar-thumb`, ... regions, and
  `ext-doc-read`'s `vbar` / `hbar`, see `docs/claude/suite-document.md`).
  A press on a bar stops there: it does not focus the view. gpui's X11, Wayland and Windows clients turn a shifted wheel
  into `delta.x` (macOS sends it), so the view has no shift handling;
  Ctrl+wheel's put-back restores both axes. `ext-doc-read` adds `scroll_x`
  / `max_scroll_x` (clamped as the next paint will), `text_width` and
  `table_widths` (each top-level table: `block`, `width`, `left` / `right`
  from the view's left, `fits_text`, `right_in_view`) and `picture_widths`
  (#1963: each top-level paragraph's inline picture as painted, `height`
  too; see `docs/claude/docx-editing.md`'s "Nested content and wide
  pictures"); `ext-doc-load {"html", "images": true}` imports the page's
  pictures as placeholders; `pointer-wheel`
  takes `"shift": true` (a horizontal delta, as the platforms deliver it).
  The fixture adds, after the 2x2 table, a 100% table imported from HTML
  (`fitted_html`, with a link to `CELL_URL`; in the model only) and a fixed
  12000-twip table.
- Out of scope: keyboard selection in
  read-only mode (the editing mode has it), table selection zones, a
  context menu, anchor links scrolling inside the view (they reach the
  callback as `#name`), macOS ⌘-key routing for the view (untested).

## Editing mode (#1947)

- `DocView::set_editable(true)` turns the view into an editor (read-only
  stays the default, and its key path is exactly #1873's). Public:
  `set_editable`, `editable`, `format(ext::DocFormat)`, `undo`, `redo`,
  `can_undo`, `can_redo`, `caret_format() -> ext::CaretFormat`,
  `on_change(Fn(&mut App))`, `document()` (`export_doc`), `package()` (a
  clone, with the numbering part a first list added). Host calls on a
  read-only view return false and change nothing. `DocFormat` and
  `CaretFormat` are `#[non_exhaustive]` (#1952 added links).
- The decisions are `doc_view/edit.rs`, over a plain `Editor` and
  `Option<&mut Package>` (unit-tested without a window): `edit_key` (the
  document tab's `on_key` editing map: navigation with Shift extending,
  Ctrl word/document moves, macOS ⌘/⌥ through `mac_nav`, Backspace,
  Delete, Enter, Shift+Enter, Ctrl+B/I/U/Z/Y/Shift+Z/A/C/X/M, Ctrl+Tab in
  a cell, Ctrl+Shift+Space, typed text with AltGr allowed and plain Alt
  never text off macOS; no AutoCorrect, Repeat, fields or breaks), `tab`
  (the action-bound Tab and Shift+Tab, taken by the view's root div:
  `tab_key` / `shift_tab_key`'s document rule, so cells move, Tab types a
  tab and Shift+Tab is Decrease Indent; Tab does not change a list's
  level, as in a document tab), `apply_format` (`apply_doc_act` and the
  font boxes' calls; Bullets/Numbering toggle the document's lists with
  `ListIds::of_package` and `ListIds::define`, #2087: 1 and 2 only where
  the numbering part is docxy's own, else 9990 / 9991, never a Word
  document's own 1 or 2, #2180; on and off by the kind of list,
  `all_in_list_kind`, `docs/claude/docx-editing.md` §Lists;
  `apply_doc_act`'s Bullets/Numbers are a no-op) and `caret_format`
  (`caret_format(ed, numbering)`: its list buttons by the same kind test;
  `caret_props_shown`,
  pending toggles included, #854; the caret end's, no mixed state; font,
  size and colour over the seeded styles, `None` only when neither the run
  nor its styles set one).
  Increase/Decrease Indent by any path repairs the package's list levels
  after a change (`repair_list_indents`, #1728). Every host command and
  Enter, Ctrl+B/I/U/M break the typing group first; moves end it
  (docxcore's `last`), so Ctrl+Z after a click takes back only the typing
  since.
- A change is told by comparing, before and after, the body's length and
  the top-level blocks the selection spans with one on each side
  (`edit_window`): typing and deleting coalesce into one undo step, and a
  step may change nothing (`set_align` checkpoints on a paragraph already
  aligned), so the history cannot tell. A key costs the blocks around the
  caret. Undo and Redo (Ctrl+Z/Y and the host's) compare the whole body
  (`edit::history`): undoing a step that changed nothing is no change.
  `on_change` fires deferred (`cx.defer`) only on a change: never for a
  move, a selection, scroll, zoom, a toggle at a collapsed caret, an undo
  of a step that changed nothing, `set_document` or `set_editable`. Styles are seeded into the editor
  (`set_styles_xml`, as `sync_editor_styles`) on `set_editable(true)`,
  `set_document` while editable and before each edit.
- The caret draws (`RenderCtx::caret_path`) while editable and focused.
  After a key or host command (`reveal`) the `viewport` canvas's paint,
  which runs after `ext-doc-scroll` has painted this frame's `Words`,
  scrolls the caret's piece (`caret_piece`) into view in y (`reveal_dy`),
  one frame late; a caret whose paragraph painted no piece follows its
  top-level block (`follow_item_y`). Piece-level, not block-level: a
  paragraph taller than a short compose pane would otherwise show its top
  on every key. Ctrl+Home/End also scroll to the very top and bottom.
- Links: editable, a plain press places the caret (never follows, whatever
  `LinkClick`); Ctrl+click follows.
- Dialogs: while a dialog takes the keys (`top_takes_keys`) or the
  more-tabs list is open, `focus_ext_surface` keeps the suite root focused
  and takes the focus back from the surface, so an editable view never
  types under a dialog; it gets the focus back when the dialog closes.
- Harness: `ext-doc-set {editable}`; `ext-doc-read` (and `ext-doc-set`) add
  `editable`, `caret` (`path`, `offset`), `caret_in_view` (null with no
  painted piece), `caret_format` (all fields, `align` by name),
  `can_undo`, `can_redo`, `change_calls` (the fixture's `on_change`
  count); `ext-doc-call` takes one of `format` (bold, italic, underline,
  bullets, numbering, indent, outdent, align-left/center/right/justify),
  `font`, `size`, `color`, `highlight` (null clears), `undo`, `redo`, and
  replies `done` plus `ext-doc-read`'s view fields; `ext-doc-document`
  replies `document()`'s top-level paragraphs (`text`, `num_id`, `ilvl`,
  `align`, `runs` with `text`/`bold`/`italic`/`underline`) and
  `package_has_numbering`. `uiharness/cases/ext-doc-edit.uit` drives it.
- Not done here: line-wise Up/Down (paragraph-wise, `move_vert`, as a document
  tab); AutoCorrect, Repeat; IME, dead keys and Windows' WM_CHAR packet
  text (the suite's input handler is the root's, so a focused view gets
  plain key-downs only).

## Host insert, copy and cut (#1977)

- `DocView::insert_text(&str)`, `copy`, `cut`, `can_copy`: a host ribbon's
  Insert Signature / Quick Part and its Clipboard group's Copy and Cut,
  without `document()` / `set_document()` (which lose the caret, the
  selection and the history). The decisions are `doc_view/edit.rs`'s
  `insert_text` and `cut`, tested without a window.
- `insert_text` is Paste Text Only's path (`Editor::paste_text_only`):
  it replaces the selection, newlines split paragraphs (`\r\n` and a lone
  `\r` are newlines too), tabs are tab inlines, every run takes the
  formatting typing at the caret would give (a format toggled at a
  collapsed caret too), the caret ends after it. `\u{0B}` (`LINE_BREAK`,
  Word's plain-text manual line break) is a line break inside the same
  step: the text is split on it, `paste_text_only` per piece and
  `insert_line_break` between them, in one outer `one_step`. It drops what
  a `w:t` cannot hold (`insertable`: other C0 controls, U+FFFE, U+FFFF,
  `FIELD_CHAR`, the field stand-in), as `serialize::esc_text` escapes only
  `& < >`. One undo
  step of its own (`one_step` ends the typing run before and after). A
  text with nothing left runs nothing and returns false. Inside a
  hyperlink the text lands between the link's two halves (`paste`'s
  `split_content`), as Paste Text Only does in a document tab.
- `cut` is Ctrl+X's path (`edit::cut`, which the key uses too): the
  document tab's `one_step("Cut", ...)` run through `edit()`, so it says
  whether the document changed. The clip goes on the clipboard through
  `write_clip` (text and RTF). A selection from body text into a table
  cell is copied, but `Editor::cut` only collapses it (no step), so
  `on_change` does not fire; `KeyOutcome::Cut` carries that flag. True
  when there was something to cut, false with nothing to cut.
- `copy` works in either mode, as Ctrl+C does in the read-only view
  (`write_copy`): a reader host's Copy button copies. This departs from
  the issue's "each returns false on a read-only view", which holds only
  for `insert_text` and `cut`. `can_copy` is `has_selection()` in either
  mode. A host enables Cut with `can_copy() && editable()`. A copy never
  fires `on_change`.
- Harness: `ext-doc-call` takes `{"insert_text": <text>}`,
  `{"copy": true}`, `{"cut": true}`; `ext-doc-read` (and `ext-doc-set`,
  `ext-doc-call`) add `can_copy`. The `issue 1977` test in
  `uiharness/cases/ext-doc-edit.uit` copies "Beta", then cuts the whole
  paragraph, so the second clipboard read can only be the cut's.

## Insert pictures and paste (#1953)

- `DocView::insert_picture(bytes, content_type)` and `paste()`, and Ctrl+V
  (Ctrl+Shift+V too, as the document tab's map takes it; Ctrl+Alt+V,
  Paste Special, is not the view's) in the editing mode. Read-only, both
  return false and Ctrl+V bubbles as before. The decisions are
  `doc_view/edit.rs`'s `picture_kind`, `insert_picture`, `paste_source`
  and `paste_clip`, tested without a window.
- A picture: `content_type` (any case, parameters dropped, the kinds'
  aliases `image/jpg`, `image/pjpeg`, `image/x-bmp`, `image/x-ms-bmp`)
  must name the kind `docxcore::image::sniff` reads (PNG, JPEG, GIF,
  BMP); WebP, SVG, TIFF are refused, not converted. It goes in as Insert
  Picture does: a `word/media/imageN.<ext>` part related from
  `word/document.xml` (outside the step: an undo leaves the part
  unreferenced), its pixels at 96 dpi scaled to the caret's section's text
  width, the last section's through `print_sheet::last_sect` (so a
  document with no sectPr is capped at Letter's), a `docPr` id past every
  story's, one undo step "Insert Picture" (a pasted image's is "Paste"). Its rId is none a body picture
  already names (`Package::add_part_image_avoiding`): a document handed
  over without its package keeps its pictures' `r:embed`s, which must not
  start drawing the new one. A view given no package is given
  `new_package`'s (empty styles: what it shows does not change, checked in
  the uit's `ext-doc-layout`), whose `document` is empty: the host exports
  `document()` with `package()`. A fresh package for a view whose
  document holds a list (after the insert or paste that made it) gets
  `add_markdown_numbering`'s part, defining the lists 1 and 2 the view
  toggled with no package. This step never touches a package the host
  gave (Bullets/Numbering and a pasted list still define their list
  there, `ListIds::define`, #1967/#2087) (#2181). The picture cache renews on the package's
  `parts_stamp`, so the new part draws on the next frame.
- Paste: the view keeps its own last copy or cut (`clip: Option<DocClip>`,
  with `pictures::capture`'s media, recorded in either mode), as a
  document tab keeps its own. `paste_source` is `doc_paste_from` (ours
  while the clipboard holds its text, else RTF, else HTML, else text) with
  the clipboard's image before the HTML when no text is beside it: a
  browser's Copy Image puts an `<img>` HTML beside the picture, and Word
  pastes the picture. The view never writes an image, so an image proves
  another copy and only the RTF goes before it. An image `sniff` cannot
  read counts as none, so the HTML or text after it still pastes. Ours
  brings its pictures' media into the view's package
  (`pictures::carry_avoiding`, which reuses a part with the same bytes and
  adds none under an id a body picture already names,
  `Package::add_part_media_avoiding`; a package is made first when a
  picture needs one). The clip outlives `set_document`: a copy from one
  document pastes into the next. A document tab's copy reaches the view through its
  RTF (formatting kept, pictures not: the view cannot read its window's
  `Docxy`, whose update a host call may be inside), and a view copy
  reaches a document tab the same way.
- Platforms differ when a copy offers an image and text: gpui's X11
  client asks for image kinds first and hands back only the image (no
  text: `ClipRead::NotText`), Wayland reads the text first and the image
  only without it, Windows gives both. So the same copy pastes the
  picture on X11 and the text elsewhere; neither is a bug to fix in one
  test. The clipboard is read once for both (`ClipboardStore::read_item`):
  on X11 every read transfers the image again, and two reads need not see
  the same copy.
- Ctrl+V is taken in the editing mode even with nothing to paste, as a
  document tab takes it. Each paste is one undo step named "Paste", a
  clipboard image's too (`insert_picture`'s `step`, as Word's undo names
  it; the host's `insert_picture` is "Insert Picture"), and `on_change`
  fires only on a change.
- Harness: `ext-doc-call` takes `{"insert_picture": {"hex": <bytes>,
  "content_type": <type>}}` and `{"paste": true}`; `clipboard write` takes
  `image_hex` (the private clipboard's image, dropped by any later text
  write) and `clipboard`'s reply adds `image_bytes`; `ext-doc-document`
  adds each paragraph's `pictures` (rIds), `has_package`, and `media`
  (each top-level picture's `rid`, `target`, `content_type`, `bytes`).
  The `issue 1953` tests in `uiharness/cases/ext-doc-edit.uit`.
- Not done here: Paste Special and Keep Text Only in the view; an OS image
  pasted into a document tab; WebP/SVG/TIFF conversion; a document tab's
  pictures pasted into the view (RTF carries none).

## Host hyperlinks (#1952)

- `DocFormat::InsertLink { text, url }`, `EditLink { text, url }`,
  `RemoveLink` through `DocView::format`, and `CaretFormat::link:
  Option<DocLink>` (`DocLink { text, url }`, `#[non_exhaustive]`, `url` the
  target, `#bookmark`, or `target#anchor` for a link with both, which is how
  Word stores a URL's fragment): a host's link dialog prefills from
  `selected_text()` or `caret_format().link`. Each runs as one undo step
  ("Hyperlink", "Edit Hyperlink", "Remove Hyperlink") through
  `edit.rs`'s `link_step`, whose `ran` is the editor method's own answer
  (a refused URL, or Edit/Remove off a link, do not run); `changed` is the
  usual body comparison. Read-only refuses all three; `link` still reads
  (the read-only view places a caret).
- The decisions are docxcore's (`editor/links.rs`, unit-tested there):
  `Editor::insert_hyperlink`, `edit_hyperlink`, `remove_hyperlink`,
  `caret_link`, `link_text`, `LINK_COLOR`. A URL is trimmed; `#name` is the
  bookmark `name`; empty, a bare `#` or one with a control character or
  U+FFFE/U+FFFF is refused. `link_text` makes the text one line: line ends,
  tabs and `LINE_BREAK` a space, other controls and `FIELD_CHAR` dropped
  (`selected_text()` across paragraphs joins them with `\n`); blank text is
  the URL, as in Word.
- The link at the caret is the top-level link typing there goes into
  (`locate`: a caret between two inlines is the one before's), so a caret
  just after a link is on it and one at its start after other text is not
  (a link opening the paragraph holds a caret at 0);
  a selection is on a link only inside it (its whole text too). This
  differs on purpose from `doc_view::link_at` (`[start, end)`), which names
  painted words and follows links. Links inside tracked changes or content
  controls are not found.
- Insert wraps when the text is the selection's own and the selection is
  one paragraph's runs (whole bookmark, comment-range, proofing and
  permission markers strictly inside allowed; a link holding one is a
  complex link, `content`): the runs keep their formatting. Decided before
  anything is split; zero-width inlines at either edge stay outside. Else,
  and always while tracking (a paste records it), the selection is
  replaced by one run of the text in the typing props (pending toggles
  included) through `paste`, so inside a link it lands between the link's
  halves: old half, new link, old half, never nested (Word would edit the
  old link instead). A paste at an empty content control inside a link
  goes into the link, so insert refuses (false, no step) when the caret or
  either selection end is at a top-level link holding a content control
  (`pastes_into_a_link`, asked before anything is deleted; #1952 r2). The link look is direct formatting, underline plus
  `0563C1` unless the run has a colour, not a `Hyperlink` style, which the
  package may lack. Remove takes off a `0563C1` colour with its underline
  and a `Hyperlink` character style, nothing else.
- Edit keeps a loaded link's `raw`: its opener is rewritten
  (`package::with_opener_attr`: `r:id` removed, `w:anchor` set or removed)
  and `content_changed` set, so its tooltip, target frame and namespace
  declarations stay; `rel_id` is `None` and `save_package` now writes the id
  it mints into a kept opener (`with_opener_rel_id`), as
  `link_part_hyperlinks` (now over `with_opener_attr` too) does. Both mint
  for the links in text boxes, tracked changes and target-less links'
  content too (`collect_inline_links`), and a text box loads with its
  part's relationships (`load::textbox_blocks`), so a link inserted in a
  text box keeps its URL (#1952 r2). The link's
  own URL and text as `caret_link` reads them are no change (true, no
  step): the URL is compared with `link_url` (so `target#anchor` keeps its
  fragment), the text after `link_text` on both sides (a TOC-style link's
  `\t` and field stay; #1952 r1). New text replaces the link's text (runs,
  tabs, breaks, fields) with one run in the first run's props and keeps its
  zero-width inlines in place (`retexted_content`: a bookmark the wrap put
  inside stays). Edit and remove are not recorded while tracking.
- Harness: `ext-doc-call` takes `{"insert_link": {"text", "url"}}`,
  `{"edit_link": {"text", "url"}}`, `{"remove_link": true}`;
  `caret_format` adds `link` (`null` or `{text, url}`); `ext-doc-document`'s
  runs add `color` and `link` (a complex link's runs in `content` too). The
  `issue 1952` test in `uiharness/cases/ext-doc-edit.uit` links bold
  "Beta", edits and removes the fixture's link, undoes each in turn and
  checks read-only.
- Not done: a Ctrl+K key or a dialog in the view (Ctrl+K bubbles), the
  document tab's own Insert > Link (it could call the same methods), a
  ScreenTip.

## Link hover and the hand cursor (#1916)

- `DocView::on_link_hover(Fn(Option<&LinkHover>, &mut Window, &mut App))`:
  called, deferred (`window.defer`), only when the link under the pointer
  changes (entering one, moving onto another `Inline::Hyperlink` even with
  the same target, `None` off every link, out of the view or the window).
  `DocView::on_link_with_text(Fn(&LinkHover, ..))` is called on every
  follow after `on_link`. `ext::LinkHover { url, text }`
  (`#[non_exhaustive]`): `url` as `on_link` gives it, `text` the whole
  link's, both from docxcore's `hyperlink_shown` (what
  `Editor::caret_link` reads too), so a tab or line break in the link
  stays `\t` / `\u{0B}`. `link_at` is now `link_hover_at` over `para_links`, and
  a link with a target and an anchor gives `target#anchor` everywhere
  (#1873 dropped the fragment).
- Read-only, the pointer is `CursorStyle::PointingHand` over each painted
  piece of a link, in both `LinkClick` modes; editable, no hand (a press
  places the caret) but the hover is still reported. The shared renderer
  is untouched: the view's overlay canvas (after `ext-doc-scroll`, before
  the bars and the Find box) inserts a `Normal` hitbox per painted link
  piece in its prepaint (`link_hitboxes`: the pieces' bounds are set in
  `ext-doc-scroll`'s prepaint, which runs first), clipped by `find_view`,
  and in paint asks for the hand on each. The hand comes after the words'
  I-beam, and the bars and the Find box come after the hand.
- The link under the pointer (`LinkHoverState::under_pointer`) is the
  first piece hitbox passing `should_handle_scroll`, not `is_hovered`,
  which is false after any key. That would report `None` under a still
  pointer on every key. `BlockMouse` overlays still hide it, and the Find
  box (`BlockMouseExceptScroll`) is clipped out. gpui keeps its last mouse
  position on `MouseExited`, so a `pointer_out` latch (set by the exit,
  cleared by a move) keeps a later frame from finding the link again. Each
  view has its own latch, and it starts out, as #1869's
  `pointer_in_window` starts false (r1). A new view (a tab opened or
  switched to by keyboard after the pointer left the window) never finds a
  link at the stale position. The cost: a view first shown under a still
  pointer reports its link only at the first move. A view hidden and shown
  again with no move in between never saw an exit that came while it was
  hidden, so it may still read the stale position. The harness's
  `pointer-click` and `pointer-wheel` send a move first, as the platforms
  do. On Windows outside the harness
  `window.is_window_hovered()` must hold too (no `MouseExited` there).
- It is looked at again from Capture-phase `MouseMoveEvent` /
  `MouseExitEvent` window listeners registered in the canvas's paint
  (never stopping an event), and at the end of every paint, so content
  moving under a still pointer (wheel, keys, zoom, a new document) is
  reported after its frame.
- Not reported: a view that stops being drawn while hovered (out of the
  tree, its tab hidden). The host clears its own status then. On Windows,
  leaving the window straight from a link reports `None` at the next
  event or frame. Not done: a hand while Ctrl is held in editable mode,
  links in Print Layout's headers and footers (not in `Words`), the
  document tabs' own link hover.
- Harness: the fixture records `on_link_hover` and `on_link_with_text`.
  `ext-doc-read` (and `ext-doc-set`, as a snapshot) add `hover_count`,
  `hover_calls` (`null` / `{url, text}`), `link_texts`, `hovered` (the
  view's current one) and `link_hand` (read-only and a link piece under
  the pointer: the view's own request, since gpui cannot read the cursor
  back). The `issue 1916` tests in `uiharness/cases/ext-doc-view.uit`
  cover pointer moves, `pointer-leave` and frames after it, a wheel under a
  still pointer, a new tab opened after `pointer-leave` over a link
  (nothing found there), and editable mode with arrow keys. Each test sets
  its own pointer first (gpui keeps the pointer where the previous test
  left it) and the editable one counts against `ext-doc-set`'s snapshot.

## Picture Alt Text tooltips (#1998)

- An inline picture with Alt Text shows it as a tooltip when the pointer
  rests on it, after gpui's hover delay (500 ms), in the embedded view
  only: a document tab's pictures have none. Alt Text is
  `docxcore::image::inline_alt_text`: the `wp:inline`'s `wp:docPr`
  `descr`, else its `title` (never `pic:cNvPr`'s copy, never a
  `wp:anchor` drawing), decoded as the loader decodes an attribute
  (`load::decode_attr`), white space collapsed, empty is none. The e-mail
  export (`export_email::alt_text`) reads `descr` only, so a picture with
  only a `title` has a tooltip here but `alt=""` in an e-mail. The HTML importer writes an `<img alt>` there, the #1880
  placeholder of a picture that did not load included; an `<img>` with no
  size is its alt as text, so no picture and no tooltip.
- The tooltip shows `doc_view::alt_tip_text`: at most `ALT_TIP_MAX` (200)
  characters, a longer one cut to 199 plus `…`, in gpui-component's
  `Tooltip` look (the theme's, light and dark), wrapped at
  `ALT_TIP_MAX_W` (360 px; `Tooltip` has no width limit of its own).
- The shared renderer draws it: in the picture branch, only when the
  paragraph's `Click` target is `DocTarget::Embed` and
  `doc_view::picture_tip(xml)` has text does the frame get
  `doc_view::picture_tip_el`, a full-size absolute stateful child with
  gpui's `.tooltip`. That arm is the only one that attaches it, which is
  why a document tab's pictures (`DocTarget::Suite`) show none. No test
  covers that: the suite's harness cannot see a document tab's tooltips. Its hitbox is `Normal`, so the unit's press and drag,
  the I-beam and #1916's link hand are unchanged; a press or a wheel hides
  the tooltip (gpui). Its id is `ext-pic-alt:<path>:<offset>`. It must be
  unique in the frame: two elements with one id share one tooltip state,
  and each one's move handler cancels the other's pending show. Only a
  paragraph with a `Click` gets one. Print Layout draws each body block
  once, in one band, and its headers and footers (`hf_para_el`) have no
  `Click`, so they show none.
- Harness: `ext-doc-read` adds `picture_alt` (the hit test
  `picture_alt_at_point` at the window's mouse position, through the
  painted `Words` unit pieces that `picture_pieces` finds, or null),
  `alt_tip_count` and `alt_tip`. Those two are how many tooltips gpui
  built for the view since `set_document` and the last one's text,
  counted by the tooltip's builder in a harness instance (gpui cannot be
  asked whether one is up). `ext-doc-read {"until_alt_tips": N,
  "within_ms": M}` asks again until N were built, for up to M ms (default
  2000). The pump's `Done::retry` dispatches the same request again every
  `RETRY_STEP` (25 ms) behind a timer, with the UI thread free, for up to
  `RETRY_MAX` (5 s). A timeout is no error, and the reply adds
  `waited_ms`. The region `ext-doc-picture:<n>` is the middle of the n-th
  painted inline picture. The `issue 1998`
  tests in `uiharness/cases/ext-doc-view.uit` drive it.

## Picture links in the embedded view (#1999)

- An inline picture whose `wp:docPr` `a:hlinkClick` `r:id`
  (`docxcore::image::inline_click_link`) names an external relationship
  (`Relationships::external_target`, never a part) of the view's
  `word/_rels/document.xml.rels` is a link, as the HTML import's
  `<a href><img></a>` is (`docs/claude/html-import.md`). `para_links`
  (`picture_link`) lists it beside the hyperlinks, over the picture's one
  caret offset, so `link_at`, `link_hover_at`, `link_spans`, the hitboxes,
  the hand, the hover reports, `LinkClick` and `follow` all take it as
  they take link text. Its `LinkHover.text` is its Alt Text
  (`inline_alt_text`) or empty: a host comparing text with the URL
  compares that.
- The view keeps its package's main-document relationships (`rels`), read
  in `new` and `set_document`, not per frame. Editing adds only media
  relationships, so they are not read again. A view with no package, an
  unknown `r:id`, an internal relationship or an empty target is no link.
  Only top-level picture runs of body paragraphs (cells included) are
  links: Print Layout's headers and footers are drawn without `Click`s,
  and their part's rels are not the document's.
- A press follows the link of the piece it lands on: `begin_select` takes
  `piece: Option<usize>`, a word's character under the press or a unit's
  own offset (`unit_drag`), `None` for the blank beside a row. The caret
  stop `off` is not used for it, as a unit's right half has the stop after
  the unit, outside its link.
- A document tab follows no picture link (its caret's harness `link`
  passes no rels).
- Tests: `a_picture_linked_to_a_url_is_a_link_…_1999` and
  `a_picture_whose_link_names_no_url_…_1999` in `doc_view.rs`; the `issue
  1999` test in `uiharness/cases/ext-doc-view.uit` (hover, Ctrl+click,
  click mode, an unlinked picture).

## Page inset and page background (#2003)

- `DocView::set_page_inset(Option<Edges<Pixels>>)` / `page_inset()`: the
  padding around the document inside `ext-doc-scroll`, all four edges, in
  logical px; `None` is `DEFAULT_PAGE_INSET` (48 left/right, 28 top/bottom,
  the old fixed padding). `resolve_page_inset` clamps each edge at 0. It
  does not scale with the zoom (the default never did): a host aligns the
  body with its own header in fixed pixels. The `w_full` width probe sits
  inside the padding, so `text_w` (what tables fit) and `column` follow it;
  the root's `on_mouse_down` covers the padding, so a press there focuses
  the view. That holds beside a table row too because the view draws no
  row-selection strips. Each strip is 12 px left of its row and stops its
  press; in the view they did nothing, so a press on one never focused it.
  CI's fonts wrapped the fitted table's cell and put its row under the
  mid-height press. The 12 px scroll-bar strips overlay the right and bottom
  padding: an edge under 12 px lets them cover the text's edge.
- `DocView::set_page_background(Option<Hsla>)` / `page_background()`: the
  dark page's colour (`content_look`'s `page_bg`, used only when content
  is dark on a dark theme); `None` is the theme's `background`. The light
  page stays white. The palette maps the document's colours against the
  host's page colour (`dark_page_pal`, #2079), so a host need not recolour
  the document's text. The colour paints the view's root, so the padding
  is that colour too.
- Both setters notify only when the stored value changes (`set_if_changed`);
  the getters return what the host set, `None` included.
- Harness: `ext-doc-set` takes `page_inset` (`null` or
  `{top,right,bottom,left}`, all four, px) and `page_background` (`null` or
  `"rrggbb"`, a leading `#` allowed); `ext-doc-read` adds `page_inset`
  (resolved), `page_background` (`rrggbb` or null), `page_color` (what the
  last frame painted) and `column_left` (the text column's left from the
  view's left), the last two read after a `shot`. Colours have no `#`: a
  case's `#` starts a comment. Regions `ext-doc-inset:left[:<word>]`
  (middle of the left padding, at mid-height or beside the painted word's
  row: the case presses beside `Alpha` and the table's `A1`, which do not
  depend on fonts) and `ext-doc-header` (the fixture's header
  line, 6 px above the view). The fixture's header has its own focus
  handle and takes it on a press. With nothing else focusable on a Mail tab,
  `focus_ext_surface` hands the root's focus straight back to the view, so
  this is the only way a case can start a press with the view unfocused.
  The `issue 2003` test in `uiharness/cases/ext-doc-view.uit` (a 1000 px
  window) checks 904 → 956 px of text, column at 48 → 22 and the page
  `262626` dark / `ffffff` light, and shoots each.
- An imported mail's Outlook-like margin (#1987) is a host inset: Outlook's
  reading pane has about 20 px from the pane edge to the text, and no extra
  band. The view's Web Layout does not read the HTML import's 15 px
  section margins (`docs/claude/html-import.md`): 15 px is the printed
  page's margin, not the ~20 px measured in Outlook's pane (#1979), and a
  host's inset must win. Its Print Layout (#1888) draws each section's own
  margins; the inset pads Web Layout only. The `issue 1987` test in
  `uiharness/cases/ext-doc-outlook-mail.uit` loads the #1979 mail with a
  20 / 12 px inset: `column_left` 20, the first line at x 0 from it, the
  list's numbers at 22 and text at 40, then 48 again once unset.

## Find in the embedded view (#1887)

- Ctrl+F (⌘F on macOS) in a focused `DocView` opens the view's own Find
  box at its top right (`doc_view/find.rs`; drawn by `DocView::find_box`
  over the scroll bars, in the theme's chrome palette), in either mode; it
  never reaches the suite. With the box open, Ctrl+F gives its field the
  keys again. Opening, or that, selects the field's whole text. Opening seeds the query from a
  one-line selection, as a document tab's Find does, and stays on the
  match the editor is already on (a reopen after Escape), else steps from
  the caret. Escape (whatever the field focus) closes it; the match stays
  selected and the query is kept. With the box closed Escape is the
  editing map's again (it collapses a selection).
- Matching and stepping are the document tab's: `Editor::find_visible`
  (case-insensitive) and `find_step_in`, by index while `is_at_found`,
  else from the caret; typing finds again from the top. An empty query or
  one with no match changes nothing in the document. The current match is
  the editor's selection; the other hits paint as amber quads at 35% over
  the glyphs (`find::hit_quads` over this frame's `Words`, in the
  `viewport` canvas, clipped to the view clear of the bars only,
  `find::visible_hits`: the box, drawn after, covers its own part, and a hit
  on the top line left of it shows), not in the shared
  renderer. A step reveals the match's start piece in y and, unlike the
  caret's reveal, in x too (`find::reveal_dx`: a match in a table wider
  than the view). `find::find_view` (clear of both bars, and below the open
  box's `BOX_BAND`, across the view's whole width) is what every reveal,
  `caret_in_view` and `current_in_view` use, so neither a match nor the
  caret is revealed under the box; a caret typed on the top line left of
  the box costs one band's scroll.
- Keys (`find::find_key`, run before `edit_key`): Escape and F3 /
  Shift+F3 while open; while the field has the keys, Enter / Shift+Enter
  step, typing (`edit::typed_text`, the editing map's rule: AltGr types,
  a plain Alt off macOS never does), Backspace/Delete (Ctrl too),
  Left/Right/Home/End (Shift moves as the plain key), Ctrl+A/C/X/V on the
  field (the view's `ClipboardStore`; Ctrl+C/X copy nothing without a
  field selection), the scroll and zoom keys to the read-only map
  (`view_key`), Tab / Shift+Tab nothing (`tab_action`), any other unmodified key
  dropped and any other chord (Ctrl+W, Ctrl+S, Ctrl+Tab, Ctrl+B, Alt,
  F-keys) on to the suite without the editing map. A press in the document
  gives the keys back (`begin_select`, `set_caret`, the root's press); the
  box stays with its hits. A press on the box never reaches the document
  (`block_mouse_except_scroll`, the wheel still scrolls).
- The suite's root never opens the document tab's Find bar on an extension
  tab, nor routes keys to it there (`on_key`'s two `active_is_ext` checks):
  that bar is drawn on document tabs only, and a bar left open by one used
  to take the letters and Escape a read-only view passes on.
- Harness: `ext-doc-read`'s `find` (`open`, `query`, `field_focused`,
  `count`, `current` 1-based or null, `current_path`, `current_in_view`,
  `hits_painted`: quads painted in view in the last frame, the current
  match excluded), the regions `ext-doc-find:<field|prev|next|close>` and
  the registered input `ext-doc-find` (`inputs.rs`, `Surface::Ext`;
  `inputs::press` / `read` take the `App` to reach the view). The
  `issue 1887` tests in `uiharness/cases/ext-doc-view.uit`.
- Not done: Replace, Match case and whole words, a host API to open Find
  from an extension's ribbon, F3 with the box closed (it bubbles as before),
  IME and dead keys in the box (the view's plain key-downs, as #1947).

## Print Layout in the embedded view (#1888)

- `DocView::set_layout(DocLayout)` / `layout()`: `DocLayout::Web` (the
  default, the flow) or `Print` (`#[non_exhaustive]`). The setter notifies
  only on a change and reveals the caret; the selection, zoom, editing
  mode and Find box stay. `page_count()` is the Print Layout page count in
  either layout (`print_sheet::page_count`, the live body, all markup: a
  document tab's `doc {}` `scroll.page_count` flows the markup view's
  body, equal for a file without revisions).
- Sharing, not a second renderer: `print_sheet.rs` holds what both Print
  Layouts use: `band_el` (Docxy's `build_band` closure moved verbatim; its
  line-number `slot_for` is a parameter, the view passes `|_| None`),
  `frame_geom` (a header/footer frame's `FrameGeom`, #767),
  `canvas_color`, `CANVAS_PAD` (24 px), `SHEET_GAP` (18 px) and
  `SHEET_BORDER`. Docxy's sheets (header/footer editing, rulers, line
  numbers, double-clicks, `page_follow`) stay in `Docxy::render`.
- The view's plan is `print_sheet::page_plan` over its live editor: the
  flow, slots, parts, the shown parts' blocks and page values. Its last
  section is `print_sheet::last_sect`: the body's trailing sectPr, else
  the package's, else `""`. That differs from a tab's `final_sect_pr`,
  which reads none without a package: a package-less HTML mail keeps its
  225-twip margins (#1928). The unit tests in `print_sheet/tests.rs` hold
  the view's plan equal to a document tab's (`tab_page_flow`,
  `hf::slots_of`, `hf::resolve`) for `header-inherit.docx`,
  `fixture_document()` and `sections_document()`.
- `doc_view::print_sheets` draws each page as Docxy does: a sheet of its
  section's size (`content_look`'s page colour, so the host's
  `page_background` paints the dark sheet), the header in the top margin
  at the header distance, the footer in the bottom margin, the bands with
  their own section's margins and columns, framed header/footer
  paragraphs at their frame. The body goes through the view's
  `RenderCtx` with `fit_width: None, flow: false, paras: None`, so
  selection, links, Find and the caret reveal work on pages unchanged;
  headers and footers are `hf_els` / `hf_para_el`, drawn only (not in
  `Words`: not selectable, not followed). Canvas: `CANVAS_DARK` under a
  dark sheet, `2b2b2b` for a light sheet on a dark theme, else `9a9a9a`.
  `page_inset` pads Web Layout only. A sheet is at least its page's
  height (`min_h`): one whose content runs past the flow's estimate
  grows, as in a document tab.
- In Print, `text_w`, `column` and `painted_gen` are left as Web set them
  (Web's table fit wants `text_w` for the switch back); `harness_json`
  reports `text_width`, `column_left` and `table_widths`' fit against
  `null`, and `layout_json` answers `painted: false`.
- Harness: `ext-doc-set {"layout":"web"|"print"}`; `ext-doc-read` adds
  `layout`, `page_count`, `pages` (each sheet painted last frame: `page`
  1-based, view-relative `x`/`y`/`w`/`h`, `header`/`footer` part names or
  null, `frames` relative to the sheet with `header` and `right`) and
  `canvas_color`; `ext-doc-word {"text"}` gives a painted word's box and,
  in Print, its `page` and `page_x`/`page_y` on the sheet (the sheet's
  1 px border counts: a 1" margin is `page_x` 97);
  `ext-doc-load {"fixture":"sections"|"header-inherit"|"theme-font"}`
  (`ext_fixture::named_document`; `header-inherit` is `include_bytes!` of
  the fixture, loaded by `load_bytes`; `theme-font` is
  `ext_fixture::theme_font_docx()`, the #1972 owner's shape: see
  `docs/claude/suite-document.md`, "Fonts of unnamed runs"). `ext-doc-word`
  also replies `face` (the drawn face's `family`, the run's `bold` /
  `italic`, and `bold_face` / `italic_face`: #1972). `sections_document()`: Letter
  with a header and a footer whose PAGE number is framed at the right
  margin, a landscape section with 0.5" margins, two 3" columns 0.5"
  apart with `w:sep`, then a continuous one-column section. The
  `issue 1888` tests in `uiharness/cases/ext-doc-view.uit`.
- Not done: rulers, line numbers, header/footer editing, selection or
  links in headers/footers, the document's page colour (#651), the page
  tip, page navigation or a current-page API, side-by-side pages.

## Extension ribbons and the suite theme (#1870)

- `TabSurface::ribbon(&self, cx) -> Option<ext::Ribbon>` (default `None`),
  `ribbon_action(id, window, cx)` and `theme_changed(&SuiteTheme, cx)`, all
  default methods. The data types (`Ribbon`, `RibbonTab`, `RibbonGroup`
  with `priority` 50 by default, `RibbonControl::{Large, Small, Toggle,
  Split(RibbonSplit), Dropdown(RibbonDropdown), Gallery(RibbonGallery)}`,
  `RibbonCommand` enabled and unchecked by default, `RibbonIcon::svg`) own
  their strings, are `#[non_exhaustive]` and are built through their
  constructors (no struct-like variants, so a later field breaks no
  extension). A surface with a ribbon has the suite draw File plus its tabs
  with the document ribbon's code: `render_group` / `render_control`,
  `ribbon_fit::fit_with` under `LabelsFirst`, Ctrl+F1 and the `ribbon-min`
  chevron, flyouts, menus and KeyTips; File and its `F` are the backstage.
  File's `F` is first in `ext_ribbon::tab_keytip_pick`, so an extension
  tab's KeyTip starting with `F` (any case) could never be typed: it is
  dropped at conversion (`tab_key_tip`), the tab kept with no badge.
  Double-click on a ribbon tab collapses no ribbon in the suite (a follow-up
  for every ribbon). A ribbon with nothing left to draw is `None`.
- `ext_ribbon.rs`: `convert` makes `rs::Tab<Act>`s whose acts are
  `Act::Ext(id)`, every string interned (`plugin_ui::intern`, a `HashSet`
  now, as this interns on every refresh; each distinct string is kept for
  the process's life, said on `ribbon()`), with a state map (enabled,
  checked) and the drop-downs' ids. Left out: an empty id, `qat-undo` /
  `qat-redo` (which `open_split_menu` and `split_menu_anchor` read as the
  QAT's), a gallery `tablestyles` (`render_control`'s Table Styles), then
  empty groups and tabs. A `Small` of more than three is several
  `Column`s; Small and Toggle labels are cut with `capped_label`, the full
  text the tip's title. A gallery's tiles are the bare swatch tiles
  (`is_swatch_gallery` takes `Act::Ext`), each showing its label.
- The cache is on the tab: `Surface::Ext(ExtTab)` holds the surface (it
  derefs to it) and `(generation, Option<ExtRibbon>)`, so it travels with a
  torn-off tab. `ext::ribbon_changed(cx)` needs no window: it bumps the
  `RibbonGeneration` global and refreshes the windows; it never calls into
  `Docxy` (`ribbon_action` runs inside a `Docxy` update).
  `refresh_ext_ribbons` reads a stale tab again at the top of `render`, at
  every harness verb's entry, and (forced) after `ribbon_action`; on the
  active tab the selected `RibbonTab::Ext(i)` follows its tab's name
  (`reselect`), else the first. Never converted per frame.
- `ext_dispatch` is the one guard: a disabled id (or one the ribbon does not
  hold) sets the status line and runs nothing, whether it came from a
  click, a KeyTip (`tab_keytip_cmd` checks no state), a menu or gallery
  item or `ribbon-click`. A drop-down's own id (its KeyTip runs the
  button's act, as a built-in's does) opens its menu instead, and that
  menu is always its own items (`dropdown_menu`'s `Act::Ext` arm comes
  before the id-keyed built-in menus: an id `hf-header` lists the
  extension's items, not Word's Header menu).
- Icons: `RibbonIcon` is SVG source, registered by content hash
  (`ext_ribbon::ICONS`) and named `ext/<hash>`; `DocxyAssets::load` serves
  `icons/ext/<hash>.svg` from it. It is drawn as a mask in the ribbon's ink,
  as the Fluent icons are (no colour icons). A command with no icon: the
  large button and drop-down draw the label alone and are estimated so
  (`ribbon_fit::icon_w`), a split keeps a blank 26 px upper half, the
  collapsed group's button takes the first icon there is
  (`model_group_icon`).
- Focus: on an extension's tab with a ribbon, `focus_ext_surface` takes the
  focus to the root while the KeyTips are up, a menu or a ribbon flyout is
  open, from whatever had it (the view, or a field of the extension's own
  beside it), remembered in `ext_focus_back` with the surface's view; it is
  called at once where the KeyTips go up (Alt/F10) and after each KeyTip
  letter, as gpui may run the next key before a frame. When they close,
  render gives the remembered handle back (while the same surface is
  active; else its `focus_handle`). The dialog and more-tabs rule is
  #1947's (only a focused view is taken from). A menu or flyout opened by the pointer is
  taken at the next frame. A tab without a ribbon keeps #1873's rule (a
  menu leaves the focus alone). A bare Alt already bubbles from `DocView`.
- Theme: `ext::suite_theme(cx)` is `render`'s colours (`background`,
  `secondary` as `panel`, `border`, `foreground`, `muted_foreground`,
  `selection`) plus `accent::for_kind(Some(Kind::Look), dark)`.
  `apply_theme` calls `theme_changed` beside `set_dark` (on the first frame
  too, as `applied` starts `None`); `attach_ext_surfaces` calls it once a
  theme is drawn.
- Harness: `ext fixture ribbon` (uiharness: the marker reads `ribbon`;
  `harness::ext_fixture_ribbon_requested`) has the fixture describe
  `fixture_ribbon`: Message (Respond: Reply with an SVG icon, a column,
  the Flag toggle; Move: the Move split, Archive disabled until set; Tags,
  the lowest priority, which collapses into a flyout at 460 px) and
  View (Arrange: the Sort drop-down, the density gallery; Window: Exit,
  #1923's `ext::CloseTab`). `ext-ribbon-read`
  replies `ribbon`, `actions` (ids run), `flag`, `archive_enabled`,
  `density`, `theme_calls` and `theme` (`dark` and `rrggbb` colours);
  `ext-ribbon-set {archive_enabled}` changes it through
  `ext::ribbon_changed`; `ext-ribbon-read` adds `header_focused` (the
  fixture's header line has the keys). The region `ext-ribbon-cmd:<id>` is
  a command: a button, a split's upper half or a drop-down, in place or in
  an open group flyout, or a gallery tile in place (only `Act::Ext`
  commands draw its probe). `ribbon-layout {"tab"}`, `ribbon-click` and
  `menu-open {"ribbon": ..}` name the extension's tabs (`ribbon_tab_named`,
  `ribbon_tab_def`); `ribbon-read` lists every one of them, and
  `ribbon-flyout` acts on the tab shown. `uiharness/cases/ext-ribbon.uit`
  drives it.
- Not done: contextual tabs, group launchers, Rows and combo cells, QAT
  entries, gallery live preview and colour icons for an extension; macOS
  menu-bar entries for its commands.

## Backstage pages and closing a tab (#1923)

- `TabSurface::backstage_pages(&self, cx) -> Vec<ext::BackstagePage>`
  (default empty) adds pages to File while the tab is active. A
  `BackstagePage` (`#[non_exhaustive]`, built by `new(id, label, view)`,
  `.icon(RibbonIcon)`, `.group(BackstageGroup)`) is a rail entry and the
  view drawn as the page body. `BackstageGroup::Top` (the default) entries
  go right after Back, ahead of the suite's items (Outlook's Info leads its
  rail; a document's Info would follow them, but an extension tab is never
  a document); `Bottom` entries go after Account, before Close (Outlook's
  Office Account, Options, Exit). An empty id or one an earlier page used
  is left out. `backstage_rail` (pure, `backstage_rail_tests`) composes the
  list; with no pages it is exactly `backstage_rail_items`, so the public
  `suite` binary's rail is unchanged.
- Read per draw, not cached like the ribbon (#1870): a rail entry needs no
  `&'static` string (element ids and probes own theirs), and the icon goes
  through `ext_ribbon::register_icon`, interned per content hash, so a
  re-read costs a hash. So no "pages changed" call and no stale entry. It
  is read any number of times while the tab is active (each File draw,
  twice a frame: `backstage_rail_now` and `shown_ext_page`, each key while
  File is up, the harness's verbs): the contract is that it is cheap, free
  of side effects, and returns the same views (`AnyView` clones), not new
  entities. The icon is drawn as a 16 px mask in the entry's ink
  (`group_hover` gives it the hover's).
- State: `bs_ext: Option<(EntityId, String)>`, the surface's view entity
  and the page id, set by `select_ext_backstage_page` (the entry's click).
  Every other page setter (`show_backstage_open_page`,
  `show_backstage_new_page`, `open_account`, Info, `open_export`) clears
  it, and it clears their flags, so `open_backstage` and Back reset it.
  `shown_ext_page` draws it only while the active surface is that entity
  and still lists the id; else File shows its default page. A cancelled
  Open… pick (`finish_open_file`) leaves it, so File stays on the page
  (#1078).
- The page body is not in `backstage_scroll_column`: a `backstage-content`
  column (same id and probe) holding the view `size_full`, which scrolls
  itself as a tab body does. `backstage_scroll_key` is skipped under it
  (`bs_scroll` is not drawn). Keys the view does not stop bubble to
  `on_key`'s backstage branch as on the suite's pages; Esc does nothing
  there, as on theirs (Esc → Back for every File page is a follow-up).
  `focus_ext_surface` returns early while File is up, so the tab's view
  does not take the focus back from the page.
- `ext::CloseTab` (an action) is handled on the window root
  (`KeyRouting`, both renders) by `close_ext_tab` (`close.rs`): on an
  extension tab it is `backstage_close` (the Info edit applied, File
  closed, `close_tab` of the active tab: the close button's path), on any
  other tab nothing. Only the active tab's view or File page is drawn, so
  a dispatch from the view, its page or `ribbon_action` (where the focus
  may be the suite root under KeyTips) is the active tab's. A late
  dispatch (a spawned task, after the user switched tabs) closes whichever
  extension tab is active then: the doc says to dispatch in response to
  the user's own input. Rejected: an `ext::close_tab(entity_id)` naming
  the tab (more API; the issue asks for an action).
- Fixture: every variant adds `fx.account` "Fixture Account" (Top, the
  Reply icon) and `fx.options` "Fixture Options" (Bottom), each a
  `FixturePage` (made once in `factory`) counting its renders and
  recording where it and its "Close tab" button (which dispatches
  `CloseTab`) painted. `ext fixture ribbon`'s View tab has Window: Exit
  (`fx.exit`), whose `ribbon_action` dispatches `CloseTab`.
- Harness: `backstage` replies `items` (the composed rail), `ext_items`
  (`id`, `label`, `group` top/bottom, `icon`) and `ext_page` (the shown
  page's id, or null); `backstage-layout` (and `backstage-page`) add
  `ext_page` and report `page` `ext` while one shows (their scroll fields
  are as the suite's page last drew them). `ext-page-read {"page"}`
  replies `renders`, `bounds` and `close_bounds` (null until painted),
  reached through the surface's own `backstage_pages`. `ext-close-tab {}`
  dispatches `CloseTab` from the focused element (`window.dispatch_action`),
  which on the fixture's tab must be inside its view (refused otherwise),
  and replies `from` (`view` or `suite`); gpui runs it after the reply, so
  a case draws a frame before reading the tabs. Regions: `bs-ext:<id>`
  (`Region::BackstageExt`, the entry's probe) and `ext-page-close:<id>`
  (the page's button, from the fixture). `uiharness/cases/ext-backstage.uit`
  drives it, and `ext-ribbon.uit`'s `issue 1923` test the ribbon's Exit.
- Not done: a selected state drawn in the rail (the suite's items draw
  none), colour icons, macOS menu-bar entries, extension entries on the
  Start screen (no tab). Opening File straight on an extension's page is
  #2204, below.

## Opening File on an extension's page (#2204)

- `ext::ShowBackstagePage { id }` is a public action with a field, so it is
  derived (`gpui::Action`, `#[action(namespace = docxy_ext, no_json)]`)
  rather than listed in `actions!`: `no_json` needs only `Clone` and
  `PartialEq`, no serde or schemars, and it is never bound from a keymap.
- The root takes it in `key_routing` beside `ShowBackstage` and `CloseTab`
  (`show_ext_backstage_page`): `open_backstage` first (a typed Info
  property applied, every page flag and `bs_ext` cleared, the scroll reset,
  the recent files and drafts re-read, even when File is already up), then
  `select_ext_backstage_page`, the rail click's own setter, only when
  `active_ext_page` finds the id. That lookup is the rail's filter (the
  first page with a non-empty id equal to it), shared with
  `shown_ext_page`. So an unknown or empty id, or a tab that is not an
  extension's, leaves `bs_ext` `None` and File on its default page, as
  `ShowBackstage`; a late dispatch acts on whichever tab is active then, as
  `CloseTab` does. `select_ext_backstage_page` stays unvalidated: the rail
  offers only listed ids.
- Both actions' listeners then call `focus_suite_for_file`: the suite root
  takes the focus, as a click in File gives it. Else the focus stays in the
  view File hides, and gpui sends a key or an action dispatched from a
  focus it did not draw (`focus_node_id_in_rendered_frame`) to the
  window's root node, gpui-component's `Root`, above the suite's
  listeners: every key under File, a page's late `CloseTab` or a second
  `ShowBackstagePage` would be dropped. When File was down before the
  action (`was_up`, read by the listener before it opens File), what had
  the focus (the view or a field of the extension's beside it) is kept in
  `ext_focus_back` and gets it back when File closes (`focus_ext_surface`,
  owner-filtered). When File was up, the focus is the suite's or in a File
  page (a page control that takes its own focus on a click, as a
  gpui-component Button does), which the next page or File's close stops
  drawing, so it is not kept and an earlier `ext_focus_back` stays (r1).
  The fixture's Show buttons track a focus of their own for this. `open_backstage`
  itself moves no focus (the File button and the harness keep their
  paths).
- Fixture: each `FixturePage` has a "Show <other page>" button
  (`FixturePage::show`; Account shows Options and Options Account) that
  dispatches the action from inside File, recording `show_bounds`.
- Harness: `ext-show-page {"id"}` dispatches the action from the focused
  element, as `ext-close-tab` does: refused under a dialog, on the
  fixture's tab with File down unless the focus is in its view, and with
  File up while it still is (it would be dropped, above). Only the
  harness's own `backstage open` leaves that state (it moves no focus, as
  `open_backstage` does not); the actions and a click in File focus the
  suite. On another tab any focus. `from` is `view` or `suite`. `ext-page-read` adds `show_bounds`, and
  the region `ext-page-show:<id>` is that page's Show button.
  `ext-backstage.uit`'s `issue 2204` tests drive it: from the view (then a
  second dispatch with no click, and the focus back in the view after
  File), an unknown and an empty id, File already up (from Account and
  from a page's own button, both ways), and a document tab. No case types
  a key under File after the action: none has an effect a case can read
  on these pages (an extension's page skips File's scroll keys).

## Imported mail as Word draws it (#2249)

- While formatting marks are off, `paragraph_el` draws no hidden run, tab
  or break (`vanish`; `skip_hidden_run`: no width or wrap, its offsets
  counted), except a hidden run the caret is in or at either edge of,
  which draws, in any paragraph, so typing in hidden props is seen.
- A paragraph whose flattened pieces (`flat_inlines`, so a link's runs
  too) are all hidden or take no offset, and whose mark is hidden,
  collapses (no height, spacing or margin) while marks are off and the
  caret is not in it, as Word draws an imported preheader. The caret in it
  shows it, and the hidden run holding the caret draws, so typing there
  (in the hidden run's props) is seen; a document
  tab that opens with its caret there shows the preheader until the caret
  moves.
- `hidden_piece` says what is hidden. Hidden pieces count 0 in `run_w`
  and `inline_w`, and a hidden tab or break ends no centre or right tab's
  segment (`seg_width`).
- Run shading (`w:shd` fill, `run_shading`) paints the highlight band
  (`run_highlight(props, is_link, pal)`; a highlight wins). On a light
  page a run with its own colour keeps it, a link without one keeps the
  link colour (`run_ink`, so the inks record and the dump agree), and an
  automatic one takes a dark or light ink by the fill's luminance; on a
  dark page the highlight rule applies. The layout dump lists it under
  `highlights`.
- A link run with an explicit `<w:u w:val="none"/>` (`underline_off`)
  draws without the link underline.
- Tests: `link_colour_tests::run_shading_paints_a_band_2249`,
  `an_explicit_no_underline_is_read_2249`, and
  `uiharness/cases/ext-doc-mail-fidelity.uit`.

## Further extension tab kinds (#2253)

- `ext::Extensions::kinds` is a list of `ext::ExtKind` (`#[non_exhaustive]`,
  built with `ExtKind::new(id, name, sub, title, factory)` and `.icon`,
  `.accent(light, dark)`): a stable id, a File > New card (name, subtitle),
  a tab title the surface's `title()` overrides, an icon (a `RibbonIcon`,
  drawn as a mask, registered as `ext/<hash>` by `ext_ribbon::register_icon`)
  and an accent (`0xRRGGBB` light and dark; `None` is the brand, as Mail).
  `Extensions` gained a field without `#[non_exhaustive]`: an outside
  struct literal names `kinds` or `..Default::default()`.
- `ext::install` validates (`ext_kinds::validate`): an id that is empty,
  not `[a-z0-9._-]+`, one of the suite's own (`docx`, `xlsx`, `project`,
  `mail`, `look`, `help`, `pdf`) or a repeat is left out, said on stderr
  and in the crash log (`crashlog::startup`), as a plugin that does not
  load.
- A tab of one is `Kind::Ext(ExtId)`: `ExtId` is the id interned
  (`plugin_ui::intern`), so `Kind` stays `Copy` and compares with no lock.
  The interner is the only process-wide state. Which kinds are registered
  (name, label, sub, title, icon, accent, factory) is `ext::Installed`, a
  gpui global per App (`ext_kinds::registered`, `find`): parallel tests
  never see each other's kinds. Everything that names an Ext kind's look
  takes `cx`: `accent::for_tab` and `label_for` (the name lowercased; the
  id when not registered; their cores `for_tab_in`/`label_in` take the
  lookup, for tests), `Docxy::accent_now(cx)`, the chip and the card.
  `accent::for_kind` and `label` stay for the built-ins (Ext: brand, id).
- An Ext tab behaves as a Mail tab everywhere but the places named here: no
  file, no content (`hot_bytes` none), no Save As, Word's manual, the same
  ribbon fallbacks. Every `kind ==`/`!=` comparison in the suite is against
  a built-in other than Look, so Ext takes Look's branch with no change;
  the explicit `Kind::Look` sites got an `Ext` arm.
- Session: `PersistTab::ext_kind` (skipped when `None`). An Ext tab is
  written as `kind: Look` with its id, never as a new enum variant
  (`#[serde(skip)]` on `Kind::Ext`): an older build parses the session (an
  unknown variant would set the whole session aside), and one with a Mail
  extension turns the tab into a Mail tab and drops `ext_kind` on its next
  save. `restore_tab_content` reads `ext_kind` only on a `Look` row; on any
  other it is a hand edit, the row restores by its `kind` and the id is
  dropped, so no document becomes a placeholder. A restored Ext tab is a
  placeholder with its saved title. Since #2328 a row of a kind the build
  does not register, or has switched off, is held at restore instead
  (`ext_settings::split_held`, below) and written back with its id.
- `attach_ext_surfaces` (every render) asks `attach_step`, a pure fn: a
  placeholder Look tab asks the Mail factory (refusal prefix `Mail: `), a
  registered Ext tab its kind's (prefix `<name>: `, matched without
  building a string), an unregistered one is never asked. A missing
  factory goes on to the next tab (it was a `return` with one kind).
  Since #2328 a session row of a kind the build lacks is held at restore,
  not made a tab (below), so `mark_unavailable_kinds` and its "not
  available in this build" status went; the placeholder body still says it
  for such a tab, which nothing makes now. The
  theme a surface is told is its tab's kind's
  (`ext_ribbon::suite_theme_for_tab`), at attach and in `tell_ext_theme`;
  `ext::suite_theme` stays Mail's, `ext::suite_theme_for(id, cx)` is a
  kind's.
- File > New: `new_cards(cx)` (`new_cards_of(mail, kinds)`, pure) is the
  three suite `NEW_CARDS`, Mail's when Mail is registered and on (#2328),
  then one card per registered kind that is on, id `new-ext-card:<id>`;
  the row wraps (`flex_wrap`). A kind's icon on the card sits in an
  `h_flex` with a zero-width space so its row has the text glyphs' line
  height and every card's name lines up; on the tab chip it replaces the
  text glyph. The unregistered placeholder body names the id and "not
  available in this build".
- Harness: the `ext fixture` lines also register the fixture surface as
  kind `fixture` (`ext_fixture::kind`: "Fixture", "Test tab kind", a square
  icon, accent `KIND_ACCENT` #6b3fa0 / #8250c4, held by an `accent.rs`
  contrast test) unless the build has one. `backstage read`'s `cards` add
  `kind` and `icon`; `new-card` takes `new-ext-card:<id>`; `tab-list`'s
  `kind` is the id. `ext-kinds.uit` drives the card, the tab's accent in
  the chrome and in the theme its surface is told beside a Mail tab (and
  after a theme switch), its File pages and `CloseTab`, and New Window
  (the surface moved, `theme_calls` 2, not made again). The session round
  trip, an unregistered kind and the cards of `Extensions::default()` (three
  since #2328: no Mail card without a Mail extension) are unit tests in
  `session_union_tests`. A new window follows the OS
  appearance under Auto, so the New Window test sets Light.

## A tab refusing its close (#2260)

- `TabSurface::may_close(&self, window, cx) -> bool` (default `true`) is
  asked before the suite closes an extension tab for a reason the user
  started. `false` keeps the tab; the extension asks its question in its
  own view, and the user closes again once it is answered. The suite draws
  no prompt and sets no status line for it.
- Where it is asked:
  - The single-tab entry `close_tab_with` (`close.rs`): the chip's ×, Ctrl+W,
    File > Close (`backstage_close`, the rail's Close) and the harness
    `close-tab`. It is asked after the dialog check (`refuse_close_under_dialog`
    stays first) and before `commit_dialog_buffers_for_exit`. A future
    single-tab close gets it too.
  - `window_should_close`: every Ext tab in tab order, right after the
    stale-quit check and before the commits and the persist, whatever
    `ask_on_close` says. Hot exit keeps a document's unsaved work but saves
    an extension tab as nothing, so a silent close would lose it. Not on
    `CloseAsk::HarnessQuit`.
  - `quit_ask` (macOS Quit): every Ext tab, after the "already asking" return
    and before the `holds` shortcut. `resume_quit` re-walks the windows after
    each window's questions, and an Ext tab may have taken work meanwhile.
    A refusal clears `quit_agreed`, cancels a stale question and defers
    `cancel_quit`, as a Cancel does. Quit has no harness verb; review covers
    it.
- Asking before the commits matters: `commit_dialog_buffers_for_exit` drops
  the half-typed rule bars, so a refusal that came after it would lose them
  for nothing. A refusal drops nothing typed and commits no tab's pending
  work into a save. It leaves File, KeyTips and menus, and brings the tab to
  the front; switching from another tab commits what a leave commits, below.
- The extension's question comes before its own window's document questions.
  After answering it, the user closes again and then gets them. A Quit with
  several windows walks them newest first (`resume_quit`), each asking only
  its own Ext tabs, so a newer window's documents may already have been asked
  about (and saved) when an older window's Ext tab refuses. The quit then
  applies none of their answers, and a save stays saved.
- Not asked: `ext::CloseTab` (`close_ext_tab` → `backstage_close_asking(false)`:
  the extension has decided), moving a tab to another window (`new_window_at`
  and tear-off use `remove_tab` directly), session restore, `apply_quit` and
  `forget_on_quit`, and the harness `quit`.
- `ext_close_refused`:
  - It leaves File as File > Close does (Info edit applied). `focus_ext_surface`
    returns early while File is up, so a question under File could never be
    seen or take the keys.
  - It turns KeyTips off and closes a ribbon menu, which would also take the
    keys.
  - When the tab was not the active one, it first commits a cell note and a
    sheet rename being typed, as a leave does (`sheet_comment_bar_leave`,
    `sheet_rename_commit`): `select_tab`'s `drop_grid_state` would drop them,
    where a window close commits them. Then it switches with `select_tab`
    (menus, pointer modes, persist, refocus).
  - The keys go where the extension put them. `ext_ask` notes the focus
    before `may_close`, and after a refusal it takes a focus that changed as
    the extension's (one held before may be another tab's). From another tab,
    `select_tab` focuses the suite root, so that focus is given back right
    after it, not left to a render: a window under another may draw no frame
    before the next harness verb (#2260 r1). `focus_ext_surface` leaves a
    focus that is not the suite root's alone. With the tab already active
    there is no refocus, and the focus stays. A suite root left focused by File, with
    no focus moved, goes to the view as usual.
- Fixture: `FixtureView::hold` (off when made) and `may_close_calls`. Both
  belong to one fixture tab, and a closed tab takes them with it. Refusing,
  the fixture focuses its header line (`ext-ribbon-read`'s `header_focused`). Harness
  `ext-hold {"on"?}` sets or reads them and replies `hold` and
  `may_close_calls`. Region `tab-close:<i>` is a chip's × (its probe is
  inside the button, which stops the click's propagation).
  `uiharness/cases/ext-close.uit` drives it:
  - the ×, active and not;
  - File > Close by the verb and the rail;
  - Ctrl+W;
  - `CloseTab` with the hold on;
  - a non-last window, with File up on another tab;
  - the last window with "ask before closing" off;
  - a sheet rename being typed when a background Ext tab refuses the window
    close (committed);
  - the header keeping the keys after a refusal from another tab.

  `ext_doc_view_api.rs` holds the method to the public API.
- Not done: asking the Ext tabs again after a window close's document
  questions (an extension's own window could take work while they are up).

## Extension settings and the Enabled switch (#2328)

- File's Settings (the default Open page; the suite has no separate Options)
  shows, after `bs-agent-control`, an "Extensions" heading and one section
  per registered extension, in registration order: Mail (with a Mail
  factory), each `ExtKind`, each loaded `yppx_*` format plugin. No
  extension draws no heading (`Extensions::default()`, `start-screen.uit`).
  `ext_settings.rs` holds it all; `rows_of` composes the sections (pure).
- Ids: `mail`, a kind's id, `plugin:<key>`, the key being
  `projcore::formats::plugin::plugin_key` (the file name lower-cased, no
  library extension). `bad_id` refuses `:` in a kind's id, so they never
  meet. `ext::enabled(id, cx)`: registered and not switched off; false for
  an id the build does not register. A host skips an off extension's own
  pieces with it, its `ControlNamespace` among them: the suite does not.
- API: `ext::SettingsSection::new(label, factory).icon(..)`
  (`#[non_exhaustive]`; factory `Fn(&mut Window, &mut App) -> AnyView`),
  on `ExtKind::settings` and `Extensions::mail_settings` (read only with
  `mail`). It has no id of its own, unlike the issue's sketch: the
  extension's id keys the switch. Without one a section is the switch
  alone, titled with the kind's name or "Mail"; a section's icon falls back
  to the kind's. `install` registers the icon (`Section::from_ext`).
- Each section: a title row, the Enabled switch (probe and region
  `bs-ext-enabled:<id>`, click handler `toggle_extension`), then the body at
  half opacity while off. A Rust extension's view is made once per window
  (`Docxy::ext_setting_views`) by `ensure_ext_setting_views` in `render`
  while File draws its default page, the one with Settings
  (`shows_settings_page`: not New, the Start screen among them, Account, an
  extension's page, or an Info or Export page with a tab of its own;
  `backstage_view`'s last branch `debug_assert`s it; the factory needs the
  window), whether or not it is on. `apply_theme` notifies them (`notify_ext_setting_views`), and they
  read `ext::suite_theme`.
- Saved: `session.json`'s `extensions_off` (ids, an unregistered one kept)
  and `plugin_settings` (key, then field, to value), both left out while
  empty. `ext_settings::State` (a gpui global, per App) holds them and the
  held rows; `run` installs it from `saved_in(config_root())` before the
  first window; `Prefs` carries it into every `write_session_with`.
- Off or unregistered, a Rust extension has no File > New card (`new_cards`
  filters; the built-in Mail card goes too, so the public build shows
  three), `add_tab` refuses its kind (so does the control verb `new`),
  `attach_step`'s `name_of` gives `None`, `ext::new_mail` returns `None`.
  Its session rows are split off before `restore_session_noting`
  (`split_held`, by `ext_kind` first, then `look` as Mail), so Document
  Recovery's indices and the active index name the tabs made (a held
  active row gives the kept row before it). They live in the App global,
  not a window (a window closing would lose them), and every window's write
  appends them once after the other windows' tabs. Turning the extension on
  restores them into the window that toggled it (`restore_tab_content`,
  then attach). A held row of an id this build does not register stays in
  the session for good.
- Turning a Rust extension off with no tab of it open in any window applies
  at once. Otherwise the catalogued question `EXT_OFF` ("Turn off <label>?
  Its N open tabs will close.", unreachable in the typing cases) comes
  first. OK asks every tab of it, this window's then each other's
  (`ext_tabs_may_close`, through `ext_ask`). Only if all agree are they
  closed (`close_ext_tabs`: `close_tab_asking` without asking again) and
  the extension switched off. A refusal changes nothing and brings that tab
  forward as #2260 does, activating its window. Turning one on is at once.
  Live, not after a restart.
- A format plugin's switch saves and takes effect when the suite next
  starts (the formats are a process `OnceLock` shared by every window and
  open plan). "Takes effect when the suite next starts." shows under it
  while the switch differs from how it loaded (`restart_needed`). There is
  no Restart now button. `project_formats::global` reads `saved_in` itself
  (before the App), loads through `load_plugins_with` (an off library is
  loaded and its schema read, nothing registered; `app-info` says
  `enabled`), and applies each loaded-on library's values (`apply_saved`)
  before any tab reads a plan. A refusal or an unreadable schema is in
  `Formats::settings_errors`, said on stderr and in the crash log as
  `plugin settings:`.
- The suite draws a plugin's schema (`plugin_fields`): a group's title, then
  a check row, a choice that cycles on a click, a number with − and +
  within its range (`:down`, `:up`), a text row whose click opens the
  catalogued `PLUGIN_SETTING` dialog (one field, `value`; unreachable in the
  typing cases). Rows are probes `bs-plugset:<key>:<field>`. A change saves
  and calls `yppx_settings_apply` with every value at once (`plugin_values`:
  saved where valid, else the default). A refusal goes on the status line as
  `<label>: settings not applied: <why>`, and the value stays saved.
- Harness: `ext-settings` reads the sections (`id`, `label`, `kind` mail,
  ext or plugin, `enabled`, `restart_needed`, `has_section`, `view_made`,
  `icon`, a plugin's `fields` with `value` and `shown`), `off`, `held`, and
  the fixture's own view (`renders`, `sample`, `themes`); `toggle` and
  `field` run the click handlers. The fixture kind's section is
  `ext_fixture::FixtureSettings` ("Fixture Options"). Cases:
  - `ext-settings.uit`: the order, the theme redraw, the card going and
    coming, the question, a refusal in another window, OK closing every
    window's tabs;
  - `ext-settings-plugin.uit`: the fields reaching the plugin (the Fixture
    group's launcher status), a refusal, the plugin's switch;
  - `start-screen.uit`: no section, no Mail card.

  Restarts are the ignored `uiharness/tests/ext_settings_restart.rs`. Unit
  tests are `ext_settings::tests`; `tests/ext_doc_view_api.rs` holds the API.
- One library per plugin key (`load_plugins_with`, every loader, yppxy's
  too): of two with the same file name (in any case) in two directories,
  the later directory's loads, falling back to the earlier one when it does
  not load; an earlier one never tried is only in `skipped` (app-info's
  skipped list), not an error, as shadowing is the directories' precedence.
  Those that load register in the order found (`choose_by_key`, pure).
- Not done: a Restart now button for a plugin's switch; yppxy drawing or
  applying plugin settings (it loads plugins as the suite does, one per key,
  and never calls apply); macOS menu-bar entries for the sections.

## Activation handed over by another process (#2325)

- What it is for: a single-instance app on the suite (or on gpui directly)
  whose second launch hands its activation to the running instance
  (`org.freedesktop.Application.Activate` or `Open`). The launcher's token is
  in `platform_data`: `activation-token` on Wayland, `desktop-startup-id` on
  X11. GIO launchers on Wayland often fill both keys, so under Wayland prefer
  `activation-token`.
- The call is `gpui_linux::set_activation_token(token)`, in the patched
  vendored gpui_linux (`suite/vendor/README.md`). The caller links gpui_linux
  through the same `[patch]` as the suite; the suite has no wrapper.
  - It can be called on the bus thread: it only stores the token.
  - Then call `Window::activate_window()` on the main thread.
  - An empty token stores nothing. A newer token replaces an unused one.
- The token is used once, by the next activate or the next new window,
  whichever comes first (`src/linux/activation.rs`):
  - Wayland `activate`: `xdg_activation_v1.activate(token, surface)`, with no
    token of its own requested. Without the activation global the token is
    dropped.
  - Wayland, a new toplevel (`PopUp` included): taken after the process's own
    `XDG_ACTIVATION_TOKEN`, which keeps the first window.
  - X11 `activate` (`src/linux/x11/startup.rs`): `_NET_ACTIVE_WINDOW` at the
    id's `_TIME<n>` (the last `_TIME`, then only ASCII digits, a `u32`), else
    at `CurrentTime` as before. Then the startup-notification `remove:`
    (`_NET_STARTUP_INFO_BEGIN` and `_NET_STARTUP_INFO`, 20-byte chunks, NUL
    ended) ends the launcher's busy cursor. `set_input_focus` is unchanged.
  - X11, a new `Normal`, `Floating` or `Dialog` window: the token is taken
    in `X11Window::new` after its last step that can fail, so a window that
    fails leaves it for the next. `_NET_STARTUP_ID` is set then, before the
    map. `remove:` is sent by `map_window`, after the MapWindow, as GTK does.
    Mutter and KWin match the id to a live startup sequence on the
    MapRequest, so a `remove:` sent first would leave the window no launch
    time (#2325 r1). The override-redirect `PopUp` never takes it.
  - Without a token, the requests are gpui's own. The three startup atoms are
    interned with the others at start.
- Tests:
  - `linux::activation::` is the store.
  - `linux::x11::startup::` covers the time parse, the `remove:` chunks, and
    the requests on a private Xvfb (`x11/xvfb.rs`, shared with the clipboard
    tests): a stand-in window manager takes the root's redirect and property
    events.
  - The Wayland paths have no automated test (no compositor in CI).

## Extension plugins: the suite as a Rust dylib (#2330)

- **The library.** `docxy-suite`'s lib (`docxy_suite`) is `crate-type =
  ["dylib"]`. The `suite` exe and every extension plugin link it
  dynamically, so they share one gpui, one App, its globals and every
  `TypeId`. A dylib needs `-C prefer-dynamic` workspace-wide, which
  `suite/.cargo/config.toml` sets. **cargo reads that file only when it
  runs in `suite/`**, never through `--manifest-path`: every suite build
  (CI, `release.yml`, CLAUDE.md, the harness docs) runs from there. A root
  run of the suite workspace links std statically. That is how the one-file
  `docxy-pdf` ships (`--target-dir suite/target/standalone`, Linux `ldd`
  checks it has no libstd). It is also why a root build of the suite exe fails to link.
- **The runtime.** The exe needs the suite library (cargo leaves it in
  `target/<profile>/`) and the toolchain's shared std beside it.
  - `scripts/stage-suite-runtime.py <target/profile>` copies std there.
    The Linux tarball, the Windows installer (`suite.iss`: `docxy_suite.dll`,
    its pdb, `std-*.dll`) and the macOS app (`Contents/Frameworks`,
    `make-dmg.sh`) ship both, and the UI sweep stages std before it starts
    `target/release/suite`.
  - The exe finds both beside itself:
    - Linux: `$ORIGIN`;
    - macOS: `@executable_path` and `@executable_path/../Frameworks`, both
      from `build.rs`. They apply only because the suite library's install
      name is `@rpath/libdocxy_suite.dylib`: rustc gives a dylib that name
      only under `-C rpath` (otherwise ld64 records its output path, a
      folder of the build under `target/`), which `suite/.cargo/config.toml` sets for
      macOS. `release.yml` checks the exe with `otool -L`. Untested here; the
      macOS jobs are the check;
    - Windows: the exe's folder first.
  - `docxy-pdf` built from `suite/` gets `$ORIGIN` too (`pdfpages/build.rs`).
  - Under `cargo run`/`cargo test` the sysroot's lib folder is on the loader
    path, so tests need no staging.
- **The export cap.** A Windows DLL exports at most 65,535 symbols
  (LNK1189). At opt-level 0, 1, `s` and `z` rustc shares generic
  instantiations (`share-generics`): each crate exports its instantiations
  of upstream generics, and the dylib re-exports them all.
  - The measured counts (the PDF engine out: CI run 47107299148 on
    47e4ed0e, Linux and Windows from the same run; the rest local):

    | build | Linux | Windows DLL |
    |---|---|---|
    | old dev profile | 535,485 | |
    | dev, every crate at opt-level 2 | 52,691 | about 58,500 (58,460) |
    | the suite crate alone at 0 | 94,563 | |
    | release | 50,817 | 51,448 |
    | dev, the PDF engine out (#2337) | 37,000 | 39,835 |
    | release, the PDF engine out | 35,995 | 33,730 |

    A local Linux build counts about 800 more (37,808 and 36,055 here), so
    a ratio takes both counts from one CI run.

  - So `[profile.dev]` and `[profile.dev.package."*"]` are at 2 in
    `suite/Cargo.toml`, which covers gpui and the PDF renderer. A crate gets
    an entry of its own only to go higher, because a named entry at 0 or 1
    would share again.
  - `[profile.test]` cannot stay at 0 for the unit-test harness alone:
    `cargo test` builds the dylib with the test profile too.
  - **Every workspace that builds `docxy_suite`** needs the same two lines
    in its root `Cargo.toml`, with no per-package entry below 2: Cargo reads
    profiles from the root workspace only (#2337; a dependent at gpui 1, the
    rest 0, hit LNK1189 on Windows). `docxy/build.rs` panics, naming the
    fix, when the suite crate itself is built at 0, 1, `s` or `z`
    (`docxy/build/opt_level.rs`). It cannot see the other crates' levels;
    the guard below counts what they export.
  - The PDF engine is out of the dylib (#2337, `docs/claude/pdf-view.md`):
    PdfCraft's crates were about 14,700 exports on every OS. The host exe
    links `docxy-pdf-engine` and passes it as `Extensions::pdf`.
  - The guard, `scripts/check-dylib-exports.py` (#2337):
    - It takes a library, its profile folder, or a target dir (its
      `debug/` and `release/`, never `deps/`).
    - A `.dll` is counted from its PE export directory (the larger of
      `NumberOfFunctions` and `NumberOfNames`, as `dumpbin /exports`).
    - A `.so` or `.dylib` count is multiplied by its profile's ratio
      (`RATIOS`: debug 1.09, release 1.00) to estimate Windows. The estimate must stay
      within 62,000. Linux debug is not a safe proxy without the ratio: the
      Windows debug DLL exports 1.11 to 1.12 times the Linux count (58,460
      against 52,691), so the old 60,000 Linux limit passed builds Windows
      could not link.
    - The ratios hold only for the dependency set measured. They come from
      the run above: debug 39,835 / 37,000 = 1.077, rounded up to 0.01 plus
      0.01 = 1.09; release 33,730 / 35,995 = 0.937, floored at 1.00, as a
      ratio under 1 would let the Linux count itself pass the budget. With
      the PDF stack inside they were 1.110 to 1.119 and 1.012, so they are
      measured again when a large dependency moves in or out.
    - It fails a library that exports a name from a crate in
      `DEFAULT_FORBID` (PdfCraft and what only it links, held in the script
      alone); `--forbid a,b` replaces that list, `--forbid ''` checks none.
    - CI runs it on the debug and release DLLs (`suite` and
      `ui-sweep-windows`, the authoritative check) and on the Linux debug
      and release libraries (`suite-linux`, `ui-sweep-linux`,
      `release.yml`).
    - A dependent workspace runs it from cargo's checkout of its pinned
      docxy rev (the docstring has the one-liner) on its own `target/`.
  - A clean dev build takes about three times as long as before; a
    one-line rebuild of the suite crate takes about the same.
- **A plugin.** A plugin is a `dylib` crate in the suite's workspace that
  depends on `docxy-suite` (and on gpui with no features of its own) and
  says `docxy_suite::export_plugin!(register)`.
  - The macro exports `docxy_ext_build_id_v1` (C ABI) and
    `docxy_ext_register_v1(&mut ext::Registrar)`.
  - `Registrar` takes what `Extensions` takes but the PDF engine (the
    host exe's, #2337):
    - `mail` and `mail_settings`;
    - `kind` (with its `settings`);
    - `control`.
  - `suite/ext_fixture_plugin` is the fixture: kind `plugin-fixture` with a
    settings section, and namespace `pluginfixture`, whose `read` on its tab
    answers the line it draws and its render count.
- **The folder and the names.** Plugins are read from `<exe dir>/plugins/`,
  or in a harness instance from `$DOCXY_EXT_PLUGIN_DIR`, a harness-only
  variable.
  - A plugin's file is `docxy_ext_*`, or off Windows `libdocxy_ext_*`
    (cargo's own name), with the platform's library extension.
  - Plugins load in file-name order. Each file is read first:
    - one with the same bytes as an earlier file (`libdocxy_ext_x` beside
      `docxy_ext_x`, a renamed copy) is skipped as "the same library as
      <earlier>";
    - one whose bytes do not hold the suite's build id is refused (below);
    - one whose package name (kept after the id) an earlier file that was
      opened already had is refused as "the same plugin (<package>) as
      <earlier>" (an earlier file that failed to open ran no initialisers
      and blocks nothing): two
      builds of one plugin (a rebuild, a stripped copy, an old
      `docxy_ext_x` beside a new `libdocxy_ext_x`) would submit its gpui
      actions twice, and gpui panics at App start on a repeated action
      name.

    Only then is it opened, on Unix `RTLD_NOW | RTLD_LOCAL`. A library once
    opened is never closed, even when refused after the open: its
    initialisers may have linked its code into the suite's lists (gpui's
    `inventory` of actions), which a `dlclose` would leave pointing at
    unmapped memory.
  - `ext_plugins.rs` is the loader. It is a `#[doc(hidden)] pub mod`, for
    the fixture package's tests only.
- **The build id.** `ext::BUILD_ID_PARTS` is made of:
  - the package version and `rustc -V` (`DOCXY_EXT_BUILD_BASE` from
    `build.rs`);
  - `buildinfo::COMMIT`;
  - `buildinfo::DIRTY`.

  `ext::BUILD_ID_BYTES` is one run of bytes built from them at compile
  time: `ext::BUILD_ID_MARKER` (`docxy-ext-build-id:`), the parts joined
  with `"; "`, a NUL. It is a `const`, so `export_plugin!` names it in the
  plugin, and the plugin's file holds its own id: the macro keeps
  `ext::plugin_run(CARGO_PKG_NAME)` as a `#[used]` static, that run
  followed by the plugin's package name and a NUL (`env!` there reads the
  plugin's own package).
  - **Before the open:** `ext_plugins::check_file_id` looks for the marker
    in the file's bytes, and the file passes when one marker is followed by
    the suite's id (`ext::build_id()`), a NUL, a package name and a NUL; it
    answers the package. With only other ids it is
    refused, both ids said; with no marker it is no extension plugin. Every
    plugin file holds the run twice, in `.rodata` and in the `.rustc` crate
    metadata, debug and release, stripped or not.
  - **After the open:** `docxy_ext_build_id_v1` answers the static's id,
    compared again. Only a file that holds the suite's id besides its own
    reaches this; `load.rs` makes one by appending the run.
  - **What it catches:** the same crate hashes with different source (the
    suite at commit Y, a plugin built against X). A difference in features,
    dependencies (a gpui bump) or toolchain changes the crate hashes every
    v0 symbol carries, so such a plugin already fails at `dlopen`
    (`undefined symbol`), before its id is read. A TypeId hash would see no
    more: it comes from the crate hash and the path, not the layout.
  - **What it misses:** a tree with changes keeps its commit, so two
    development builds from different dirty states compare equal. A plugin
    built against docxy as a git dependency outside a git work tree reads
    `unknown` on both sides. Both are accepted.
  - **The ctor caveat:** on Unix a library's initialisers (gpui's
    `actions!` inventory, any `#[ctor]`) run at `dlopen`. A stale or
    foreign build, an identical copy and another build of an opened
    plugin's package are refused before that. The remaining case: two
    different plugins that declare gpui actions with the same names
    collide, and the App panics at start ("Action with name ... already
    registered"). Action namespaces are each plugin's own business.
- **Order in `run`.**
  1. The child modes.
  2. `--version`.
  3. `want_harness`, computed early. The harness gate still runs later.
  4. The loader. Lines go to stderr at once, since `--mcp` speaks on
     stdout.
  5. `mounted` from the merged namespaces, then `agent_mode`, so
     `suite --mcp` and `install skill` see a plugin's namespaces.
  6. `crashlog::install`, then the loader's refusals into crash.log.

  `ext_plugins::merge` adds the plugins' registrations after `main`'s, and
  `ext::install` validates them with their origins
  (`ext_kinds::validate_from`, `control_tools::validate_namespaces_from`).
- **The skips.** Each is one line naming the file; nothing aborts:
  - a refused file:
    - before the open: unreadable (a dangling link), the same bytes as an
      earlier file, no build id in its bytes, only another build id (both
      ids said), or the package of an earlier file;
    - after it: not a library, another exported id, no register function,
      or a register that panicked (`catch_unwind`);
  - a second Mail (when `main` or an earlier plugin has one);
  - a repeated kind id or namespace (`... from plugin <file> ...`).
- **app-info.** app-info's `extensions` has one entry per plugin file:
  - loaded: `{file, kinds, sections, mail, namespaces, left_out}`, where
    `left_out` is the lines for what the suite did not take of it. `mail`
    is true only when `merge` took its Mail;
  - not loaded: `{file, reason}`.

  The files are kept in a `OnceLock` set before the App. A second Mail's
  line goes into its `PluginFile::left_out` (from `merge`), a repeated
  kind's or namespace's into `ext::Installed`.
- **Tests:**
  - `suite/ext_fixture_plugin/tests/load.rs` runs against the real fixture
    dylib, which cargo builds before the package's integration tests. It
    takes the nearest folder above the test exe that holds it: `deps/` in
    cargo's old build-dir layout, the copy cargo makes of every dylib in
    `target/<profile>/` in the new one (CI's). On Linux it reads `/proc/self/maps` to
    tell a file never opened from one opened. Cases:
    - the fixture loaded;
    - a stale build (one byte of every id run changed) refused and never
      mapped;
    - one refused after the open and still mapped;
    - an identical copy skipped and never mapped;
    - another build of the same plugin (a copy a byte longer, still
      loadable) refused as the same plugin and never mapped;
    - a file with the fixture's run that fails to open (no library)
      blocking nothing: the fixture after it loads;
    - another plugin with the same kind (the package name's last letter
      changed in every run) loaded, its kind left out naming its file
      (`ext_plugins::kinds_left_out`: `merge`, then `validate_from`, as
      `install` does);
    - a dangling file.
  - Unit tests: `ext_plugins` (names, missing folder, garbage file, the id
    found in a file's bytes, merge and a second Mail with its app-info
    entry), `ext_kinds` and `control_tools_tests` (a plugin's repeat named),
    `uiharness` (`ext-plugin` lines and the variable).
  - UI cases: `ext-plugin.uit` (card, tab drawn by the plugin, section,
    app-info) and `ext-plugin-none.uit` (none of it).
- **Not done:** a register that panics has no test of its own: it needs a
  second fixture crate, and only `catch_unwind` stands behind it.

# PDF view

Notes for the suite's PDF view: opening a PDF as it looks; its links,
comments and form, the only thing it writes back (#2255); encrypted,
updated and damaged files (#2256); converting it to an editable document
with its layout (#2257); printing and exporting it as drawn (#2258); and
the same renderer for terminal docxy and the VS Code extension (#2259).

## PDF view: the renderer and its patch table (#2245)

- The view draws, reads and searches pages with PdfCraft's `pdfcraft-render`
  (storytold/pdfcraft, `MIT OR Apache-2.0`), a git dependency of
  `suite/pdf_engine` (#2337, below) pinned by `rev`. It is in the **suite workspace only**: hayro
  needs Rust 1.92 and PdfCraft 1.95, the root workspace's MSRV is 1.88.
- `pdfcraft-render` is built against PdfCraft's own patched copies of hayro,
  hayro-interpret, hayro-syntax, hayro-cmap, hayro-jbig2, lopdf, vello_common
  and vello_cpu (its `vendor/`), and hayro-postscript at a craft-libs rev.
  Cargo never applies a dependency's `[patch]`, so `suite/Cargo.toml`
  repeats PdfCraft's root `[patch.crates-io]` (minus its egui/winit entries)
  as git sources at the same rev. **A bump of the rev moves every entry**:
  compare the two tables, and keep lopdf's (its fuzz fixes are what the
  worker's hostile inputs need). Those crates are at `opt-level = 2` in dev
  builds (as every crate is since #2330, `suite/Cargo.toml`): unoptimized, a
  page draws 25-40x slower and the corpus tests crawl.
- Slice 2 (#2255) adds `-cos` (the working document, `write_incremental`),
  `-annot` (appearances for comments without one), `-forms` (fields,
  `set_value`, field appearances, password values) and `-model` (a page's
  `/Annots`, for Hidden flags), same rev; they bring `-content`, nothing to
  patch. `stream_limited` is `pub(crate)` in craft-pdf, so `incremental` in
  `info` reads the public `reconstructed`, `encryption_changed` and
  `full_save_required` only. Not used yet: `-crypt` (`-print`: #2258).
- Slice 4 (#2257) adds `-edit`, `-create` and `-export`, same rev, for the
  conversion; no patch entry (their craft-libs crates are git
  dependencies, PdfCraft's root patches crates.io only). `-edit`'s
  `icu_segmenter` 2.3 moved the lock's icu family from 2.2 to 2.4 (gpui's
  `url` shares it); `-create` brings `jpeg-encoder` (IJG, credited in
  NOTICE).

## PDF view: the engine, out of the suite's dylib (#2337)

- PdfCraft is about 14,700 of the suite dylib's exports, against a Windows
  DLL's 65,535 (`docs/claude/suite-extensions.md`, the export cap). So the
  suite library never names it. Two crates of the suite workspace:
  - `suite/pdf_wire` (`docxy-pdf-wire`, in the dylib, no PdfCraft): the
    protocol's types and constants, `Secret`, `limit_memory`/`first_to_go`,
    `MEMORY_LIMIT` and `TIMEOUT` (the suite's `convert_child` ones are
    these), `ConvertedDoc`, `quad_contains` (copied from pdfcraft-render's
    `link_area.rs`), `hf::style_id`/`empty_content`, and the traits
    `PdfEngine` and `PdfText`.
  - `suite/pdf_engine` (`docxy-pdf-engine`, linked into the host exe): the
    child (`child_main`, `run`, `serve`, the watchdog, `doc.rs`), the
    conversion (`convert.rs` and `convert/`), the printers, papers and page
    ranges, and `PdfText` over PdfCraft's own `PageText`, so search, hit
    tests and reading order are PdfCraft's, never a copy.
- The host exe passes `docxy_pdf_engine::engine()` as
  `ext::Extensions::pdf`; `run` keeps it (`pdf_view::install_engine`) before
  the children's dispatch, and the suite reaches PdfCraft only through
  `pdf_view::engine()`. The `suite` bin does; **a dependent's host exe must
  too**, with `docxy-pdf-engine` at the same rev as `docxy-suite`. One that
  passes none still runs: `run` says so once on stderr (after the children's
  dispatch, `--version`, `--mcp` and `install skill`, so a child never
  prints it), a PDF tab is a failed
  tab saying "this build has no PDF engine" (`NO_ENGINE`), no worker starts,
  a `--pdf-worker` child asked for anyway exits 2 (never a window), and a
  PDF conversion is the text importer's.
- The library names `docxy_pdf_engine` only under `cfg(test)`
  (`pdf_view::engine()` answers the real one in unit tests;
  `without_engine` turns it off). rustc links a crate into the dylib only
  when it is named, and `check-dylib-exports.py` fails a library that
  exports a name from one of the crates in its `DEFAULT_FORBID` (PdfCraft
  and what only it links). The suite's tests reach PdfCraft through dev-only
  dependencies.
- `pdf_view/convert_tests.rs` stays in the suite: it checks the corpus
  conversions as the tab saves them (`doc_to_docx_styled`), through the
  engine's public `convert::layout`. The conversion's own checks (fallbacks,
  code colours, text-box twins) are the engine's (`convert/tests.rs`). Only
  `run` (the worker tests' child) and `straight_bgra` (the form tests'
  reference pixels) are public for the suite's tests beyond that.
- Windows: `suite/docxy/build.rs`'s `/DELAYLOAD` of the print DLLs (#2258,
  below) is a link arg of the suite package, so it reaches the `suite` exe
  that now links winprint. A dependent's own host exe needs the same two
  args in its build script to start on a Windows without those DLLs.
  The dylib's link gets them too and warns `LNK4199 ... no imports found`,
  which is harmless. They stay package-wide (`rustc-link-arg`): Cargo's
  `-arg-bins` and `-arg-tests` miss the library's own unit-test exe, which
  links winprint through the engine under `cfg(test)` (checked with
  `cargo test -v` on a scratch crate).

## PDF view: the worker child (#2245)

- Nothing of a PDF is parsed in the suite's process: `suite --pdf-worker
  <file> [<ms>]` (the engine's `child_main`, dispatched at the top of `run`
  beside `convert_child`; the parent's side is `pdf_view/worker.rs`) serves one PDF, one child per view, under
  `convert_child::spawn_limited` (no console; the Windows Job's memory
  limit). One JSON line per request (`info`, `pixels {page, scale}`,
  `text {page}`) and per answer; a raster's straight-BGRA bytes follow its
  line (`len`). The child writes a hello line first and the parent skips
  anything before it: a test binary run as the child prints its own words.
- The parent (`Worker`) asks one question at a time and waits at most the
  timeout (`convert_child::TIMEOUT`); past it, or when the child dies or
  answers nonsense, the child is killed and the next question starts
  another. The page that cost it is failed with the reason and never asked
  again in that view. The child ends at the end of its stdin (the suite
  closed it or died), and by its own watchdog when one request runs past
  twice its timeout; on Linux it writes 1000 to its `oom_score_adj`.
- `Engine` runs the worker on its own thread; the view's scheduler
  (`PdfView::next_job`) sends the next question when the last is answered:
  pages showing at this zoom, their text, the page after, then the text Find
  or Ctrl+A needs. A page scrolled past or an old zoom is never asked for.
- Unit tests and `DOCXY_CONVERT_IN_PROCESS=1` serve in process over a pipe
  pair (`Spawn::InProcess`), the same `serve`. The worker's own tests run the
  test binary as the child (`worker::tests::child_entry`, misbehaving by
  `DOCXY_PDF_WORKER_TEST_MODE`).

## PDF view: links, comments and forms (#2255)

- The child draws from a **display copy** (`pdf_engine/src/doc.rs`), as PdfCraft's
  own app does (`pdfcraft-engine`'s `display_bytes`): the working document
  (`pdfcraft_cos::Document`, opened lazily) plus
  `with_missing_appearances_cached` and `with_field_appearances_cached`,
  written with `write_incremental`; the bytes as they are when neither adds
  anything. A fill marks it stale and it is built again before the next
  `pixels`/`text`, so ten fills build it once. hayro already draws `/AP`
  appearances, and a Highlight without one by itself; every other kind
  without `/AP` is blank but for PdfCraft's appearance.
- Protocol 2: `info` adds `links` (view space, quads too: `LinkGo::Uri`,
  `Page` with an optional point (none for `/Fit`, a bare page or `/FitH
  null`: the page's displayed top on any `/Rotate`), `/XYZ` zoom and
  `/FitH`, `Other` for a
  script, launch, layers, another file), `notes` (comments with text, not
  replies, free text or Hidden/NoView ones; `shown_rect`) and `form`
  (`FieldMeta`s with widgets in view space, `signed`, `incremental`). Every
  geometry is turned into view space in the child (`PageInfo::user_to_view`,
  `dest_fraction`). `set-field` / `set-fields` (`set_value` / `set_values`)
  answer the fields and the pages whose fields changed; `save` hands the
  bytes over after the line (`bytes`), password values cleared on a copy
  (ISO 32000-2 Table 231; `restore_password_values` after `saved`), and the
  child rebases only on `saved`. A form op runs in `catch_unwind`; a panic
  answers `fatal` and the child ends (its working copy may be half changed).
- The parent's `Worker` writes the file (`Op::SaveTo`, on the engine
  thread, `opccore::fsio::write_atomic`), then sends `saved`, follows Save
  As and clears its edit list. It keeps the fills since the last save and
  gives a new child them as one `set-fields` before anything else; a replay
  that fails in any way, or a file whose length or time changed (`Stamp`),
  drops them for good (`take_lost`, `Done::lost`: the view reads `fields`
  again, every page with a field is drawn again, `VALUES_LOST`). A save in
  place onto a changed file refuses (`CHANGED`); Save As still works.
- The view (`pdf_view/form.rs`): hit order widget, comment, link, text;
  a press on a link follows it on release unless the pointer moved past
  `DRAG_SLOP` (then the text drag selects). Only `http`, `https`, `mailto`
  open (`cx.open_url`). Form ops (`form_ops`) go before any page. Each page
  has a revision: a raster or text older than it is kept and asked again;
  a page's text read again replaces its Find hits and drops a selection on
  it. `form_rev` / `saved_rev` say unsaved; the host mirrors them into
  `DocTab.dirty` each frame (`pdf_settle_tabs`, after the active view took
  its answers in, also finishes saves; `pdf_pump_behind` pumps the tabs
  behind it), and a close or the window's close reads them at once
  (`commit_pdf_tab`). Tab order is the widgets' `tab`, one stop per widget
  (found by field and widget), a radio group one stop, read-only and hidden
  ones skipped. A field's editor starts from, and commits against, the
  value of its last fill still on its way (`expected_text`), so entering it
  again before the answer neither shows nor sends a stale value. The
  focused text field is drawn as an editor over the raster (bullets for a
  password); MaxLen refuses what does not fit. A combo box's open list shows
  `LIST_ROWS` (12) at a time, following the keys' cursor and the wheel.
  Up/Down between a multi-line field's lines is not done.
- Save (`pdf_save_step`): commits the typed text; nothing filled since the
  last read or save writes nothing (`PDF_NO_CHANGES`) but Save As writes the
  copy; a signed PDF asks `PDF_SIGNED_SAVE` first (`SIGNED_LOST_QUESTION`
  when the file would be written anew). `after` runs when the worker's
  answer comes, written or not (#2194). Save As: the native dialog, PDF
  only (`pdf_save_as_target`: `.pdf` added to a name without an extension,
  any other refused); refused in a harness (`PDF_SAVE_AS_HARNESS`), whose
  `save-as` verb queues it; `close-tab {"answer":"save"}` closes a PDF tab
  from its save's `after`. The close prompt is `PDF_SAVE_ON_CLOSE` (plain, in place). Hot
  exit cannot keep the values: with "ask before closing" off, a window close
  or Quit with a dirty PDF tab stays and opens that tab's close prompt
  (`pdf_refusal`, as #2260's extension tabs).
- Harness: `pdf-read` adds `links`, `notes`, `popup`, `popup_pinned`,
  `tooltip`, `fields`, `values` (by name), `focus`, `focus_open`,
  `unsaved`, `saving`, `signed`, `incremental`;
  regions `pdf-field:<name>[:<widget>]`, `pdf-link:<page>:<n>`,
  `pdf-annot:<page>:<n>`, `pdf-option:<n>`; input `pdf-form-field`.
  `uiharness/cases/pdf-forms.uit` drives them.

## PDF view: the tab (#2245)

- `Kind::Pdf` / `Surface::Pdf(PdfView)`. A File-only ribbon, as a Help tab.
  `pdf_view::host::pdf_view_tab` is called where a fresh document tab is
  built (`doc_tab_from_path_mode`, `tab_from_path`, session restore), never
  in `load_doc_file`: a restored `Converted::Pdf` tab, Protected View's
  rollback and Recover Text keep converting. A file named `.pdf` that does
  not sniff as one (or cannot be read) opens as a document would.
- Only form values are written (#2255, above); no other key edits. Protected View is ignored (nothing to hold back);
  `converted_pdf_tab` (Convert to editable document) opens today's
  converted tab after the view, protected when the file's zone says so. A
  second open of the PDF focuses its PDF tab (open, failed or pending), not
  its converted or recovered tab (`open_tab_index`).
- Session: a document row (`kind: "Docx"`) with `pdf_view: {page, zoom}`, so
  an older build still reads `session.json` (and converts the PDF). A row
  without it (`converted: "pdf"`) restores converted.
  A restored PDF row is `Surface::PdfPending(PdfAt)` until it is first in
  front (`finish_pending_conversion`, also run by `pdf_tick`), as a pending
  conversion is (#633): a startup starts no worker for a tab behind, and a
  pending tab persists its `PdfAt` unchanged. When it comes in front a file
  that cannot be read keeps it pending with `load_failed` and a `read
  error` (the session keeps its place; the next activation tries again,
  never each frame), and so does a worker that cannot read it; a file that
  reads but is no PDF any more opens as a document. Every way a tab comes
  in front (`select_tab`, a reopen's focus, a close, a failed New Window)
  goes through `activate_pending`. Every `Kind::Pdf` tab (open,
  failed, pending) has the File-only ribbon (`ribbon_tab_set`), the PDF
  status hint and the Save refusals.
- Find searches a page when its text comes in and splices its hits in page
  order (the current hit stays the same); only a query or option change
  searches every page again.
- Each frame (`Docxy::pdf_tick`, on whichever window holds the tab, so a
  torn-off tab goes on drawing) frees the GPU images views let go of
  (`cx.drop_image`; the raster cache's LRU budget and a dropped view queue
  them), lays the view out from the body's last bounds, takes the answers in
  and sends the next question; a poll runs only while an answer is due.
- Rasters are capped at 4096 px a side and 16 MP (the page is drawn
  stretched past them; tiles are a later slice). Pages stay white in the
  dark theme. 100 % is the printed size (96/72 px a point).
- The Find box and page box are one-line fields on `field_edit::field_key`
  (#2116), registered inputs (`pdf-find`, `pdf-page-box`) typed into by
  `uiharness/cases/pdf-view.uit`. The outline pane is drawn as the
  Navigation pane (`pane:navigation`).
- Harness: `pdf-read` (pages and their state, outline, selection, Find,
  `busy`) asks again for `until_drawn`, `until_text` (page numbers) or
  `until_idle`, up to 5 s. `pdf-<part>` is any of the view's probes
  (`pdf-zoom-in`, `pdf-bookmark:<n>`, `pdf-convert`, `pdf-find-case`, …) and
  `pdf-text:<page>:<start|end>:<text>` a glyph, for `pointer-click` and
  `pointer-drag`.

## PDF view: the corpus and its tolerance (#2245)

- `corpus/pdf-view/` (README there): generated PDFs and `pdftoppm -r 72`
  references, made by `scripts/make-pdf-view-corpus.py` (pycairo for Unicode,
  pictures and bookmarks; Ghostscript with embedded fonts for CMYK and
  `/Rotate`). Tests never run the tools.
- The reference test compares 3 x 3 pixel blocks' means (a block differs
  when a channel differs by more than 48; at most 1 % of blocks may), and
  checks a blank page fails against every reference. Single pixels do not
  separate a good render from a blank one: anti-aliasing and fractional
  text positions differ between hayro and poppler on every edge. The
  measured numbers are in the test's comment; raise the bound only with new
  measurements there.
- `worker::tests::no_corpus_file_or_mutation_crashes_or_hangs_the_parent`
  runs every corpus file and 21 seeded mutations of each (truncated, bytes
  flipped, a span zeroed) through a real child: `info`, then three pages'
  pixels and text, each an answer or a failure with a reason, in time; a
  file with a form also gets a `set-field` and a `save` (#2255).
- Slice 2's files (#2255) are written object by object by the generator's
  `RawPdf` (deterministic): `links`, `annots` (every kind with `/AP`; its
  reference is in the reference test), `annots-noap` (the same without, on a
  blank page), `forms`, `signed` (a placeholder signature). Run
  `python3 scripts/make-pdf-view-corpus.py links annots annots-noap forms
  signed` to write only them; the slice 1 files are not written byte for
  byte again by cairo and gs.

## PDF view: encrypted, incremental and damaged files (#2256)

- Protocol 3: `unlock {password}` (`Op::Unlock`, `Worker::unlock`); `info`
  or `unlock` answers `locked: needs|wrong` (`Answer::Locked`) only for
  PdfCraft's `NeedsPassword`/`WrongPassword`; anything else (an
  unsupported handler) is a failure with its reason, never the prompt.
  `DocMeta.security` (`SecurityMeta`: cipher, owner, the permissions) for
  an encrypted file.
- The child opens the working copy first with the typed password (user or
  owner), then gives the renderer `recovered_user_password()` when there is
  one (`doc.rs` `render_password`): hayro authenticates only the user
  password of revisions 2-4 (RC4, AES-128), so an owner password typed for
  one of those is refused by `inspect` without it (PdfCraft's engine does
  the same, `render_password_for`). The display copy is written with the
  file's own encryption, so the renderer takes the same password for it.
  `saved` reopens with `open_with_same_credentials` (the key, no password).
- `Secret` (`zeroize::Zeroizing<String>`): `Debug` is `Secret(..)`, cleared
  on drop; the request line holding it is cleared after its write. It goes
  on stdin only. The parent holds it only in that view's `Worker`, which
  sends `unlock` first in `connect` to every new child, before the form
  replay (so the clean child after a failed replay is unlocked too).
  The prompt's typed text moves into the `Secret` on a try, is cleared when
  the `PdfLock` drops, is never cloned to draw (bullets from its length),
  and a pasted line is cleared after its insert. Not cleared: the freed
  buffers typing leaves behind as the field's `String` grows
  (`field_edit`'s inserts reallocate), the clipboard's own copy, and
  PdfCraft's copies (`LoadOptions`, `RenderConfig`'s `Arc<str>`).
- Permissions: shown (status `; restricted: printing, copying, changes`,
  `pdf-read` `permissions`), not enforced, but for filling: a file whose
  password does not allow `fill_forms` has every field read-only, and the
  child refuses `set-field(s)` (`NO_FILLING`) whatever sends it.
- The view: a locked file is a `Surface::Pdf` whose `PdfView::lock`
  (`PdfLock`: the `Worker`, the masked `Field`, `wrong`) is set and that
  has no pages and no `Engine` (not a `Surface` of its own: every PDF arm
  already handles it). Its body is the prompt (`pdf-password`, `pdf-unlock`
  probes); `try_unlock` is synchronous, as the open is; the field is
  emptied each try. `pdf_tick` skips a locked view, so `restore_page` and
  `zoom` (the session's `PdfAt`) wait for the pages; Save refuses
  (`PDF_NOT_OPEN`); the harness's `open` takes a locked view as opened.
  `field-read {"input":"pdf-password"}` says only `focused` and `empty`.
- On Linux the child's `run` (never `serve`, the in-process path) sets
  `RLIMIT_DATA` to `MEMORY_LIMIT` and `RLIMIT_CORE` to 0 (`limit_memory`):
  an allocation past it aborts the child, and the parent fails the page.
  The `limits` test child reads them back from `/proc/self/limits`.
- A failed PDF tab draws "This PDF can't be opened" and its reason
  (`pdf_failed_reason`: the status line, so Save and Save As refusals,
  `note_save_refusal`, leave a failed PDF tab's status alone; `main.rs`
  `pdf_failed_body`); `pdf-read` gives it as `failed`. A try the reader
  cannot answer leaves the tab `PdfPending` with `load_failed` where the
  view was (`unlock_tab`), as a restored tab whose file cannot be read. The
  harness's `open` refuses a failed load by design, so no case opens
  `damaged-unreadable.pdf`.
- PdfCraft finds the objects of a file whose xref offsets are only wrong
  without a rebuild (no repair log): its save appends. One with no xref or
  trailer is rebuilt from its object headers and saved in full.
- Corpus: `enc-*`, `incremental`, `objstm`, `damaged-*` (README there);
  every one but `damaged-unreadable` has a reference, the damaged ones drawn
  from the file before its damage. The mutation test adds them (encrypted
  ones unlocked) and `structural` mutations; `a_flate_bomb_answers_in_time`
  makes its bombs in the test (`zero_bomb`).

## PDF view: convert to an editable document with the layout (#2257)

- `pdf_engine/src/convert.rs` (#2337), run by the converting child's `What::Pdf`
  (`convert_child::convert_bytes`; the child sets the worker's
  `limit_memory` for a PDF): `read_pages` builds `pdfcraft_export::Page`s
  as `pdfcraft-engine`'s `export_pages_within` does (the engine crate is
  not used: it brings JS, OCR and signing), copying the engine's
  `pub(crate)` `weight_and_slant` and `display_unit`; pictures through
  one `ImageBudget`, within `docxcore::import::html_image`'s
  `MAX_IMAGE_BYTES`/`MAX_MEDIA_BYTES` (the suite loads the result).
  `docx_with_language` writes the document; it is loaded with
  `load_package` and becomes `ConvertedDoc { doc, base: Some(pkg) }`.
- `convert_with` runs that step in `catch_unwind`: an error, a panic or a
  file that keeps nothing (no text, no picture: a blank PDF stays a `load
  error`) goes to the text importer (`import_pdf`, #951), whose encrypted
  message covers a file that needs its password (the convert child has
  none; an owner-only file converts). Tests inject the step.
- Time and memory (r1, r2): the layout step's `Limits` from its start.
  Reading (after `inspect`, each page, each picture, before the export)
  stops at `READ_TIME` (8 s); the export and its loading are checked after
  each against `DONE_TIME` (12 s); more than `MAX_LAYOUT_BLOCKS` (20,000)
  text blocks stops it at once. Each gives an `Err` and the text importer
  runs in the same child. Measured in release on this laptop: 300 pages of
  text read in 0.5 s, 600 in 1.6 s (reading grows faster than the pages;
  the export, load and save of those under 0.2 s); 300 pages of table
  cells (86,700 blocks) export in 0.3 s, load in 7.0 s, save in 0.6 s,
  about 0.1 ms a block, so the cap keeps that to about 2.3 s; the text
  importer took 0.2 s on each. Not bounded: one page or one `inspect` that
  alone runs past the 20 s (PdfCraft's own decode budgets bound them), and
  the work after `DONE_TIME`'s last check (the passes and the child's
  save, about 0.1 s for 20,000 blocks). Then the parent kills the child,
  and the tab says it took too long; that is not retried, as the suite
  waits on its UI thread. An abort (an allocation past `limit_memory`'s
  `RLIMIT_DATA`, which `catch_unwind` cannot reach) kills the child: the
  parent (`convert_child::convert`, `retrying`) tries a PDF whose child
  died (`DIED`) once more as `What::PdfText` (`--convert-import
  pdf-text`, `import_pdf` alone, no limit set), within what is left of
  the same `TIMEOUT` (none under `RETRY_MIN`, 1 s).
- Running headers and footers (`convert/running.rs`), on the pages before
  the export: an unrotated block wholly in the top or bottom 12 % whose
  text, with digit runs as `#`, repeats on at least 2 and more than half
  the pages, middles within 6 pt and an edge (left, centre, right) within
  12 pt, and each digit run the same on every page, each page's number or
  the page count (a date cell, an amount or a count not starting at 1
  stays in the body). Removed from every page; the first page's pieces
  become a header and a footer part (Header/Footer style, centre and
  right tab stops of the text width, hand-written run XML in schema
  order), referenced from
  the first section only; digit runs that are each page's number are
  `PAGE`, the page count `NUMPAGES`. No running piece on page 1 of 3 or
  more pages: `w:titlePg` with empty first-page parts. `pgMar
  w:header/w:footer` from the pieces' positions.
- Columns (`convert/columns.rs`): PdfCraft flows every page as one column,
  and takes lines side by side at shared baselines for a table (its
  `tables()` clusters short blocks' left edges). So a page in 2 or 3
  equal columns (gutters at least `max(12 pt, body)` in the middle 80 %;
  each band a fifth of the text height and half filled; no rule in the
  region) is split before the export into **virtual pages**: the band
  above (the real page's size), then the region with its columns stacked
  on a page whose PdfCraft text area (`min(w/8, 1 in)` margins) is one
  column wide. One section per virtual page comes out; the region's gets
  `w:cols`, a continuous start and the real page's `pgSz`/`pgMar` back.
  Where a column begins is its highest block or picture; a block above
  where every column has begun is lifted into the band (a heading over
  the first column; from another column only when the band's own text is
  over it), never a column's last block.
  The export sizes headings against each virtual page, so a band's
  paragraphs get their level again against the real page's body
  (`heading_level`, PdfCraft's `level` rule). A positioned page
  (`positioned`, copied: rotated text, overlaps), text between column
  runs, unequal or more columns stay as PdfCraft flows them. The section
  break is PdfCraft's own 1 pt paragraph.
- Fonts and colours: `pdfcraft_export::Block` has no font. Each block's
  colour is replaced by a unique code (`code_color`, 1 to 2^24 - 1, never
  black) before the export, which only copies colours (`chr`, a cell's
  colour); after loading, every coded run (body, cells, text boxes,
  hyperlinks) gets its block's real colour (none for black) and
  `fonts::family` (PdfCraft's `font_family`, then the base 14 as Word's
  Arial/Times New Roman/Courier New, DejaVu's installed names). A text
  box is written twice (DrawingML and a VML `mc:Fallback`) and docxcore
  saves edited blocks into the first copy only, so `twin_copies` rewrites
  every identical copy with `blocks_to_xml`. The tests check the saved
  file's every part for a code colour.
- Corpus: `convert.pdf` (RawPdf, README there), checked by what it
  converts to, before and after a save and reload; `columns.pdf`,
  `scanned.pdf` and `rotated.pdf` (a positioned page) too, and every corpus
  file converts or says why in time. It is in the worker's mutation test
  (`UNREFERENCED`).
- Not done: links as hyperlinks, form values as text, footnotes,
  even/odd headers, floating pictures, unequal or more than 3 columns,
  text below columns, fonts by metrics, page numbers that do not start at
  1 as a field; a page whose forms run past PdfCraft's reading limits, or
  a picture past the budgets, converts without it and says nothing
  (`export_pages_within`'s `truncated` is not carried across the child);
  converting in terminal docxy or VS Code (#2259 views only).

## PDF view: print and export (#2258)

- Crates (same rev, no patch entry): `pdfcraft-print` (`impose`, `layout`,
  `select_pages`, `PAPERS`, `matching_paper`, `paper_media_option`,
  `add_cups_orientation`, `spool::{printers, submit, lp_args}`,
  `printer_default_paper`; through craft-print and craft-cms at craft-libs
  `e2dc681a3`) and `pdfcraft-organize` (`extract_pages`). craft-print has
  an **unconditional** git dependency on storytold/winprint.rs
  (`craft-winprint-gdi`, a source of its own in the lock even on Linux);
  `winprint` (twice: craft-print's rev and pdfcraft-print's) and its
  build-dependencies (reqwest, sigstore, aws-lc) are Windows only.
  `suite/docxy/build.rs` delay-loads `windows.data.pdf.dll` and
  `prntvpt.dll` (`rustc-link-arg`, every executable: the tests link
  winprint too), as PdfCraft's apps do; not buildable on Linux.
- Protocol 4 (`docxy-pdf-wire`): `print {job}` (`PrintJob`, our serde mirror of
  `Settings` and `spool::Job`: pages 0-based, paper name and size,
  `Sizing`, `Orient`, `PrintContent`, printer, copies, title, `Spool`),
  `png {page, dpi}` and `extract-pages {pages}` (bytes after the line);
  the parent's `Op::ExportTo {export, path}` asks the child per page
  (each PNG its own request and timeout) and writes every file or none
  (r2: one file, a PDF or a page's PNG, through `fsio::export_atomic`;
  several through `Staged`, by fsio's rules (`write_destination`: a
  symlink writes its target, a read-only file is refused up front, the
  replaced file's permissions kept; `temp_sibling`: exclusive temporary
  names never shared between writers). Each page is written and synced
  as it comes, so the suite holds paths, not pictures. `commit` renames
  in order, a file already at a name moved aside first but at the last
  name, whose rename replaces it atomically; on a failure it puts every
  done name back, best effort, and the error says where a file it could
  not put back is; a file moved aside that cannot be removed after is
  named in the status (`Exported::left`). The temporary files go on drop;
  the same file twice is refused.) A page named twice is one picture
  (`distinct`, where the export is built). No export replaces the PDF the
  view reads (`EXPORT_OVER_ITSELF`, `fsio::same_file`).
  `Op::timeout`: print and extract get `JOB_FACTOR` (3) × the child's
  timeout, in the parent's `exchange` and in the child's watchdog
  (`Busy` holds each request's limit, twice it). A print or export goes
  in `form_ops` (after the fills before it, before any page); the view's
  pages wait while it runs (one question at a time).
- The child (`pdf_engine/src/doc.rs` `output`): refuses pages past its own count;
  then the permissions, as PdfCraft's engine (`NO_PRINTING` `print()`,
  `NO_COPYING` `copy()` for a PNG, `NO_EXTRACTING` `extract_pages()`, which
  is assembly and copying); a file only the renderer reads (no working
  copy) refuses too (`NOT_READ`), never the raw bytes. `shown()` is the
  display document (`with_field_appearances_cached(
  with_missing_appearances_cached(cos))`, or `cos`): the display copy's
  bytes are written from it, and print and extract take it, so unsaved
  values and PdfCraft's appearances print. Print: `impose`, `layout` (the
  pages' `display_size`, as `impose` reads them) for
  `add_cups_orientation` (CUPS only: nothing on Windows, whose print
  ticket turns each sheet), the job's options `paper_media_option` (as
  PdfCraft's Print dialog), `Scaling::Exact`, duplex left to the printer.
  PNG: dpi clamped 18–1200 and capped by `effective_scale` (the answer
  says the dpi drawn; the status says so when lower). `extract_pages`
  output is never encrypted (`Document::new_empty`).
- The parent (`print.rs`, `output.rs`): Ctrl+P (`is_print_chord`, before
  the PDF keys, on any `Kind::Pdf` tab) and File > Print (`bs-pdf-print`)
  list the printers on a thread of their own (`discover`: `lpstat` and the
  PPD take seconds), then open `pdf-print`; never on the view's worker
  thread. The range is parsed in the parent (`select_pages` with `info`'s
  labels, `PrintError::said(in_english)`); typing a range picks Pages, a
  percent Custom scale (`react`, which reads the control's new value: the
  dialog hands it the old one). Paper: the printer's default paper, else
  the first page's `matching_paper`, else US Letter. File > Export
  (`bs-pdf-export`, the `bs_export` page drawn by `pdf_export_page` on a
  PDF tab) has tiles `pdf-export-png` / `pdf-export-pdf` (probes), each a
  dialog (`pdf-export-png`: pages, 72/150/300/600 dpi; `pdf-export-pdf`)
  then the native Save dialog (`with_extension`, shared with Save As's
  `pdf_save_as_target`: the extension added, any other refused;
  `picked_export_target` refuses a name the extension was added to that
  is a file already). PNG names: one page the name picked, several
  `<stem>_Page_<n>.png` zero-padded to the highest page's digits
  (`png_names`); one of those taken (but the picked one) refuses all.
  The rail filter has `pdf_only` (`backstage_rail_items(project, doc,
  pdf)`); a PDF tab not open refuses with `PDF_NOT_OPEN_OUTPUT`.
- Harness: never spools. Its printers are `harness_printers` (Test
  Printer, the default, and Second Printer), its jobs `Spool::Dir`
  `<config root>/print-jobs` (`job-<n>.pdf`, `job-<n>.json` with the job,
  `options` and `lp_args`); `pdf-read` adds `printed` (the last job's
  JSON and `jobs`), `export_waiting` and `exported` (the last export's
  file names). An export's Save dialog is the `save-as` verb: Save… keeps
  the export on the view (`export_waiting`), and `save-as` on that tab
  writes it instead of a Save As (one queued export, one path); a name it
  refuses keeps the export waiting. `printers_arrived` opens the dialog
  only on the tab in front and clears "Looking for printers…" either way.
  `uiharness/cases/pdf-print.uit`.
- Tests (`pdf_view/print_tests.rs`): sheets' size per paper and
  orientation, the order chosen, sizing measured on the sheet as drawn
  (ink width), Actual size on paper the page's size against the corpus's
  `ref/` (the block test, `text` and `rotated`), unsaved values in the
  print and the PDF, Form fields only and Document, permissions on
  `enc-owner-only` and `enc-aes-128` (user and owner), PNG sizes and the
  72-dpi PNG against `ref/`, export names and all-or-none, the job file;
  `worker/tests.rs`: a print past a page's timeout answered, a hung one
  given up at its own deadline; the mutation test prints and exports the
  originals and the first `OUTPUT_MUTATIONS` (7) mutations of each file.
- Not done: print preview, pages per sheet, booklet, poster, print as
  image, grayscale, duplex choice, printer properties; lifting an
  owner-only file's restrictions (no UI takes its owner password);
  printing documents, sheets or projects; printing from terminal docxy
  or VS Code (#2259 views only).

## Terminal docxy and the wasm editors (#2259)

- `suite/pdfpages`, a suite-workspace member (the PdfCraft rev, lock and
  patch table are the suite's; no new lock entry but its own), is the one
  core: `Doc` answers `info` (pages' displayed size and label, the outline
  flattened, the title), `pixels(page, scale)` (straight RGBA over white,
  within the suite's 4096 px / 16 MP caps by `capped_scale`) and
  `text(page)` (`PageText::plain_text`, reading order), from
  `pdfcraft-render` alone. No password, link, form, annotation (but what
  hayro draws), Find, select or print: those are the suite's.
- Terminal docxy cannot link PdfCraft: the root workspace's MSRV is 1.88,
  and docxy is published to crates.io, which refuses a git dependency even
  optional. So **`docxy-pdf <file> [<ms>]`** (`pdfpages/src/bin`,
  `pdfpages::child`) serves it, protocol 1: a hello line
  `{"hello":"docxy-pdf","protocol":1}`, then one JSON line per request
  (`info`, `pixels {page, scale}`, `text {page}`) and per answer
  (`{"ok":false,"error","locked"}` for a failure; RGBA after a pixels line,
  `len` bytes). It is the suite worker's rules without its code (the suite
  crate is gpui): the watchdog at twice the timeout, `RLIMIT_DATA` 2 GiB
  and `RLIMIT_CORE` 0 and `oom_score_adj` 1000 on Linux. Its protocol is
  its own, not the suite's `--pdf-worker` (forms, print, protocol 4).
- Terminal docxy (`docxy/src/pdf_view.rs`, `pdf_view/child.rs`): `main`
  sends a PDF by its bytes (`opens_as_pdf`: `%PDF-` in the first 1 KB,
  never a `.md` or web page by `format_for`, a `.pdf` without it goes the
  old way) to `pdf_view::run`, its own loop beside `App`; `--pdf|--md|
  --docx|--html` with a PDF input exit 2 (`headless_refusal`). `Child`
  finds `docxy-pdf` as `$DOCXY_PDF`, beside `current_exe` as
  `<its name>-pdf` (less `EXE_SUFFIX`, `child::own_child_name`) then as
  `docxy-pdf` (`child::beside`: a brand's
  `example-docs` finds `example-docs-pdf`, #2334; `current_exe` resolves a
  `~/.local/bin` link on Linux), or on `PATH` as `docxy-pdf`
  (`find_child_in`); stderr is null (it would draw over the viewer), lines
  before the hello are skipped, one question at a time on `Engine`'s
  thread, `recv_timeout` 20 s; a timeout, death or nonsense kills it, the
  question answers why, the next starts a new child. A page that failed is
  never asked again (`failed`). No child (none found, or `Ans::NoChild`: it
  cannot be started) or a reasoned `Failed` on `info` (`Next::TextOnly`):
  `TextOnly` runs `import_pdf` (#951) on the engine thread and shows its
  text as one stream; the status gives why, and `HOW_TO_GET_PAGES` only
  when there is no child (`t` repeats it). A child that died (`DIED`) or
  ran out of time (`TOO_LONG`) opening the file: the reason, no text (the
  file is not read again in docxy's process). A locked file says `LOCKED`
  (no prompt). A panic in a source answers `DIED` (`Engine` catches it; the
  panic hook leaves the engine thread's alone). Quitting, or dropping the
  `Engine`, kills the child through its shared `Killer`, mid-question too.
  The hello wait has one deadline. Every text drawn (a page's, a reason,
  the file name) goes through `clean_text`/`clean_line`: C0/C1 controls and
  DEL become U+FFFD, `\r` is a line break, tabs expand to 8, bidi controls
  and invisible format characters are dropped.
- The viewer: Image mode when the `Picker` has a protocol (not
  Halfblocks), Text otherwise; `t` toggles (Halfblocks pages too), `w` fit
  page / fit width (Up/Down scroll; a fit-width raster is cropped to the
  viewport per step, never asked again), PgDn/Space/n/Right,
  PgUp/p/Left, Home/End, `g` + digits + Enter (`docxy-pdf-page`, #2259 in
  `suite/docxy/src/inputs.rs`), q/Esc/Ctrl+Q. A raster is asked at the
  body's pixel size (`font_size` x cells), keyed by `Want` (page, fit,
  box); 4 kept. The shown page is asked first, then the next. No F1, theme
  or prefs.
- Its control server (`control::control_dir`/`instance_name`, as `App`)
  answers `field-read` (`ctlcore::field` counters; every key counted, a
  frame after each) and `pdf-read` (`pages`, `page`, `label`, `mode`,
  `fit`, `scroll`, `source` child|text-only, `status`, `unopened`,
  `failed`, `drawn`, `busy`, `outline`, `lines`: the body's text rows);
  `{"until_idle":true}` replies once nothing is pending, at most 5 s. Any
  other verb is refused. The harness's terminal `open` of a `.pdf` in docxy
  waits on it (`term::waits_for_pdf`), so a case's first key finds the
  pages read.
- VS Code: `offxy.pdfViewer` (`src/pdfviewer.ts`, a
  `CustomReadonlyEditorProvider`, `*.pdf` at priority `default`) posts the
  bytes to `media/pdf.js`. **wasm32 has no unwinding**: a panic, the memory
  cap or a stack overflow traps and leaves the instance unusable, and a
  slow page would block the webview. So the engine runs in one blob Worker
  per view (`pdfengine.js` + `pdfworker.js`; the main thread compiles the
  module and posts it; CSP `worker-src blob:`), behind `pdfhost.js`: one
  request at a time, 20 s each (the open too); past it, or on a trap or a
  dead worker, the worker is ended, the page shows why and is not asked
  again, and a new worker opens the same bytes. A worker that dies opening
  the file is not started again. Pages are stacked at their size, drawn
  near the viewport (IntersectionObserver, `100%` margin; far pages give
  their canvas back) at zoom x devicePixelRatio; fit width follows the
  view's width (ResizeObserver: the scrollbar's arrival too).
- `pdfpages.wasm`: the hand-written ABI (`abi.rs`, docxwasm's style,
  length-prefixed answers; `pdf_render` is `[u32 w][u32 h][RGBA]` or zeros
  and why) is built on every target, so native clippy and tests cover it.
  `build.rs` caps linear memory at 1 GiB (`--max-memory`).
  `[profile.wasm]` (opt-level `s`, LTO, one codegen unit, stripped, abort)
  leaves the suite's release alone; `build:wasm` builds it and
  `copy-wasm.mjs` copies `suite/target/wasm32-unknown-unknown/wasm/`.
  PdfCraft builds for wasm32 as it is (its `Stopwatch` and getrandom's
  `wasm_js` are there for it). Its only imports are getrandom's
  wasm-bindgen placeholders (lopdf's `rand`, for writing encrypted files);
  getrandom 0.4 cannot switch backend with `wasm_js` on, so each import is
  a throwing stub (`stubImports`), and the module carries js-sys's 1,366
  unused `__wbindgen_describe_*` exports (the wasm-bindgen CLI would strip
  them; not used, to keep the ABI hand-written).
- Measured (this laptop, 22 cores): `docxy-pdf` clean release build 70 s,
  10.1 MB stripped (the release step strips it: the suite profile's line
  tables make it 79 MB); `pdfpages.wasm` 6.90 MB, 2.39 MB gzipped at `s`
  (`z`: 6.73 / 2.33 MB, 30 % slower on the corpus); the VSIX 2.94 MB to
  5.36 MB.
- Tests: `pdfpages` (page 1 of each referenced corpus file against
  `ref/` in the suite's block tolerance, text order, sizes and outline,
  locked and unreadable files, the ABI natively; `tests/child.rs` the built
  child end to end, its Linux limits read from `/proc`, every corpus file
  and 21 mutations of each); docxy's `pdf_view::tests` (state, keys,
  drawing, verbs on fake answers; the client against the test binary as a
  fake child; `real_child_*`, ignored unless `DOCXY_PDF`, which CI's
  `suite-linux` runs, the only place both halves of the protocol meet);
  `offxy-vscode/media/pdf.test.mjs` (the import list, the corpus with no
  stub called, a trap past the cap and a fresh instance, `pdfhost.js` with
  fake workers); `uiharness/cases/terminal-docxy-pdf.uit` and the
  `docxy-pdf-page` cases in `terminal-docxy-inputs-typing.uit` through the
  real child (the sweep sets `DOCXY_PDF` to the `docxy-pdf` beside
  `--suite`, `pdf_child`).
- Shipping: the release `build` matrix builds `docxy-pdf` stripped and
  ships `docxy-pdf-<suffix>` beside `docxy-<suffix>` (renamed `docxy-pdf`
  to be found); `tui.iss` installs it (`PdfSrcDir`); the macOS CLI tarball
  has it. `cargo install docxy` users build it from `suite/`.
- Not done: a password prompt, links, select/copy, Find, outline
  navigation, print and convert in the terminal and VS Code; the
  JetBrains plugin (Chicory runs wasm in the JVM, Swing draws: the same
  module would load, the viewer is its own work); the editable-HTML page;
  tiles past the caps; `NOTICE` is not bundled in the VSIX or the CLI
  downloads (nor in the suite's installers).

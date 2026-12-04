# Offxy for VS Code

Open, read, and **edit** Microsoft Word `.docx` **and** Excel `.xlsx` files right
in a VS Code editor tab — one extension, two faithful editors that use the
editor's own font, size, and theme colors instead of embedding a Word/Excel
canvas. **No ribbon**: the keyboard and command palette drive everything,
exactly like editing code.

It's powered by [`docxwasm`](../docxwasm) and [`gridwasm`](../gridwasm) —
WebAssembly builds of the dependency-free [`docxcore`](../docxcore) and
[`gridcore`](../gridcore) engines that also back the `docxy` and `xlsxy`
terminal apps. For each format, the *entire* pipeline — parse → render → edit
→ **lossless save** — runs in the webview as a small `.wasm`. There is no
JavaScript docx/xlsx library, no server, and no external process.

Bidi note: terminal `docxy` applies Unicode bidi projection for DOCX lines. The
wasm-backed Offxy editor currently uses `docxcore`'s identity render path, so
Hebrew, Arabic, and mixed-direction DOCX text remains logical-order until a wasm
projector is added.

## Why it's different

Most `.docx`/`.xlsx` extensions either only *view* (read-only preview) or
*edit through a lossy intermediate* (open → convert → re-serialize), which
quietly degrades formatting, formulas, and unmodeled parts on save. Offxy
edits the **real OOXML model** for both formats and preserves every
unmodeled part of the original package byte-for-faithful — so a document or
workbook you open, edit, and save comes back structurally intact. That
lossless round-trip is `docxcore`'s and `gridcore`'s core guarantee, carried
straight into the editor tab.

## Build

Prerequisites: a Rust toolchain with the wasm target, and Node ≥ 18.

```sh
rustup target add wasm32-unknown-unknown
cd offxy-vscode
npm install
npm run build          # builds both wasm bridges, copies them into media/, bundles the extension
```

`npm run build` runs two steps you can also invoke separately:

- `npm run build:wasm` — `cargo build -p docxwasm -p gridwasm --target
  wasm32-unknown-unknown --release` and copies the artifacts to
  `media/docxwasm.wasm` and `media/gridwasm.wasm`.
- `npm run build:ext` — bundles `src/extension.ts` to `out/extension.js` with
  esbuild.

Then press <kbd>F5</kbd> in VS Code (Run ▸ Start Debugging) to launch an Extension
Development Host, and open any `.docx` or `.xlsx` file.

## Word — what works

- **Faithful rendering** — paragraphs, runs (bold / italic / underline / strike /
  color), headings, lists, tables (with borders), hyperlinks, and **embedded
  images** (PNG/JPEG/GIF/BMP/SVG painted over their placeholder boxes; vector
  WMF/EMF fall back to a labeled box), laid out on a character grid at the
  editor's text size, honoring the active color theme.
- **Editing** — type, Enter/Backspace/Delete, arrow / word / document navigation,
  click to place the caret and drag to select, <kbd>Ctrl/Cmd</kbd>+
  <kbd>B</kbd>/<kbd>I</kbd>/<kbd>U</kbd> formatting, <kbd>Ctrl/Cmd</kbd>+
  <kbd>A</kbd> select-all, and copy/cut/paste mediated through the OS clipboard.
- **Formatting surface** — a slim, no-ribbon toolbar (bold / italic / underline /
  strike, Heading 1–2 / Normal, bulleted & numbered lists, alignment, font
  size), with every action also on the command palette (`Docxy: …`). Headings,
  lists, and alignment apply to the selected paragraphs.
- **Find & replace** — <kbd>Ctrl/Cmd</kbd>+<kbd>F</kbd> searches the rendered
  document with VS Code's own find widget; **Docxy: Replace…** runs a
  replace-all through the engine.
- **Markdown ⇄ Word** — right-click a `.md` file → **Convert Markdown to Word
  (.docx)** (opens the result in Docxy), and **Docxy: Export to Markdown (.md)**
  from an open document. Both run the wasm engine in the extension host — no
  open editor required for the conversion.
- **Native integration** — the VS Code **dirty indicator**, **undo/redo**
  (<kbd>Ctrl/Cmd</kbd>+<kbd>Z</kbd>/<kbd>Y</kbd>), **Save**, **Save As**, and
  **hot-exit backup** all work, driven through the standard `CustomEditor` edit
  events. Edits stay lockstep with the wasm engine's own undo stack.
- **Lossless save** — the original package is preserved; only the document part
  is re-serialized from the edited model.
- **Empty-file create flow** — opening a 0-byte `.docx` offers to create a new
  Word document in its place.

## Spreadsheet — what works

- **Virtualized grid** — a sticky-header, virtualized HTML grid renders only
  the visible viewport (rows/columns are fetched from the engine as you
  scroll), so large workbooks stay responsive, at the editor's font and size,
  honoring the active color theme.
- **Formula bar** — shows the selected cell's formula or literal, editable in
  place; `=` starts a formula, <kbd>Enter</kbd>/<kbd>Tab</kbd> commits and
  advances the selection.
- **Recalculation via `gridcore`** — the same dependency-graph recalc engine
  behind `xlsxy` runs in the webview: editing a cell recalculates every
  formula that depends on it, with Excel-faithful semantics. A formula the
  engine can't parse or evaluate keeps Excel's cached value untouched instead
  of guessing — Excel-faithful for what it computes, conservative for what it
  can't.
- **Cell editing** — type-to-replace, <kbd>F2</kbd> to edit in place,
  navigation (arrows, <kbd>Tab</kbd>, <kbd>Enter</kbd>), range selection by
  click-drag or <kbd>Shift</kbd>+move, and clear/delete.
- **Clipboard** — copy/cut/paste as TSV mediated through the OS clipboard,
  round-tripping each cell's raw content (including formula source) so
  ranges are interoperable with Excel and other spreadsheet apps. There is
  no fill handle, and paste re-enters formula text verbatim — it does not
  translate relative references the way Excel's paste does.
- **Structural edits** — insert/delete rows and columns, rewriting every
  affected formula in the workbook.
- **Sheets** — sheet tabs to switch, add, and rename worksheets.
- **Native integration** — the VS Code **dirty indicator**, **undo/redo**,
  **Save**, **Save As**, and **hot-exit backup**, driven through the standard
  `CustomEditor` edit events, in lockstep with the wasm engine's own undo
  stack.
- **Lossless save** — anything the engine doesn't model (charts, pivots,
  conditional formatting…) is preserved byte-for-byte; only touched parts are
  re-serialized.
- **Empty-file create flow** — opening a 0-byte `.xlsx` offers to create a new
  workbook in its place.

## Edit Markdown files (WYSIWYG)

Alongside `.docx` and `.xlsx`, offxy can open a `.md` file in the same
no-ribbon document editor: right-click the editor tab (or open the command
palette) and choose **Reopen Editor With → Docxy Markdown**. This is
**opt-in** — `.md` files still open as plain text by default; nothing
changes for markdown editing until you explicitly reopen a file this way.

- **Saves back as markdown, never `.docx`.** The file loads via
  `markdownToDocx` (in-memory docx bytes, so the same rendering/editing
  engine as the Word editor can be reused) and saves via `docxToMarkdown`
  back to the `.md` file. No `.docx` is ever written next to it.
- **One-time reflow, then stable.** The first save re-emits the document as
  docxy's canonical markdown — hard-wrapped prose is unwrapped to one line
  per paragraph, since the editor's model has no memory of the source's line
  breaks. After that first save the file is stable: further open/edit/save
  cycles don't touch unrelated content. Task lists (`- [ ]` / `- [x]`),
  nested bullet/ordered lists, and soft-wrapped list-item continuations
  round-trip byte-faithfully.
- **Markdown-mode formatting.** The toolbar (and its command-palette/
  keyboard-shortcut equivalents) hides and disables formatting Markdown
  can't represent — underline, paragraph alignment, font size — so you can't
  create formatting that would silently disappear on save. Bold, italic,
  strikethrough, headings, and bulleted/numbered lists all remain, since
  Markdown expresses each of them directly.
- **Task-list checkboxes.** A list item whose text starts with `[ ] ` or
  `[x] ` renders as a ☐ / ☑ glyph instead of the literal brackets. This is
  display-only — the underlying text (and what gets saved) is still the
  literal `[ ]` / `[x]` markdown.

## Architecture

| Layer | Where | Role |
|-------|-------|------|
| `docxcore` / `gridcore` | Rust crates | the DOCX/XLSX engines (parse/model/render/edit/save) |
| `docxwasm` / `gridwasm` | Rust `cdylib` → `.wasm` | hand-written C-ABI seams (no wasm-bindgen) over each engine, over length-prefixed buffers |
| `src/extension.ts` | extension host | a registration table of binary `CustomEditorProvider`s: opens files, relays undo/redo & save, writes bytes; owns dirty state |
| `media/webview.js` | webview (Word) | loads `docxwasm`, paints the document grid, captures keyboard/mouse, and serializes on save |
| `media/grid.js` | webview (Excel) | loads `gridwasm`, paints the virtualized spreadsheet grid + formula bar + sheet tabs, and serializes on save |

The webview owns the live editing session (low latency, no host round-trip per
keystroke); the host owns the file lifecycle. They talk over a small
`postMessage` protocol — the webview reports each mutating edit so VS Code can
light the dirty dot and route undo/redo back into the wasm editor.

See [../VSCODE.md](../VSCODE.md) for the full design.

## AI assistants

Every open `.docx`/`.xlsx` tab exposes the same agent [control surface](../docs/agent-control.md)
as the `docxy`/`xlsxy` terminal apps — an AI assistant can read and edit the
**live, in-memory** document (including unsaved changes), with the edit
landing on VS Code's own undo stack and repainting the tab instantly, exactly
like driving a terminal pane. See ["VS Code tabs"](../docs/agent-control.md#vs-code-tabs)
for the two ways a tab's semantics differ from a terminal instance.

- **GitHub Copilot (agent mode)** — automatic. This extension registers
  `mcp/server.mjs`, its bundled dependency-free MCP bridge, as an MCP server
  provider on activation (`contributes.mcpServerDefinitionProviders` +
  `vscode.lm.registerMcpServerDefinitionProvider`, VS Code ≥ 1.101).
  Copilot's agent mode discovers the tools with no configuration.
- **Claude Code** — one-liner:

  ```sh
  claude mcp add offxy -- node <extension-path>/mcp/server.mjs
  ```

  `<extension-path>` is wherever VS Code installed this extension — typically
  `~/.vscode/extensions/yeroo.offxy-<version>` (Windows:
  `%USERPROFILE%\.vscode\extensions\yeroo.offxy-<version>`). **Caveat:** that path
  is *versioned* — it changes on every extension update, so the registration
  silently goes stale after an upgrade until you re-run `claude mcp add` with
  the new path. If you already have the `docxy`/`xlsxy` terminal binaries on
  `PATH`, `claude mcp add docxy -- docxy --mcp` (and the `xlsxy` equivalent)
  sidesteps the versioned-path problem entirely — see
  [docs/agent-control.md](../docs/agent-control.md#mcp-native-tools-in-claude-code).
- **Tools** — the bundled server (`serverInfo.name` `"offxy"`) exposes exactly
  the tool surface the terminal apps' own `docxy --mcp`/`xlsxy --mcp` do (88
  tools total): `docxy_list`, `docxy_new`, `docxy_status`, `docxy_outline`,
  `docxy_read`, `docxy_find`, `docxy_replace_range`, `docxy_insert`,
  `docxy_append`, `docxy_save`, `docxy_export`, `docxy_export_pdf`,
  `docxy_comments`, `docxy_notes`, `docxy_header`, `docxy_footer`,
  `docxy_metadata`, `docxy_stats`, `docxy_replace_all`, `docxy_undo`,
  `docxy_redo`, `docxy_format`, `docxy_set_style`, `docxy_revisions`,
  `docxy_revision_current`, `docxy_revision_next`, `docxy_revision_previous`,
  `docxy_revision_accept`, `docxy_revision_reject`,
  `docxy_revisions_accept_all`, `docxy_revisions_reject_all`,
  `docxy_compare`, `docxy_page_color`, `docxy_watermark`, `docxy_page_borders`,
  `docxy_comment_resolve`, `docxy_comments_delete_all`, `docxy_display_mode`,
  `docxy_track_changes`, `docxy_track_changes_set` (40) —
  `docxy_replace_range`/`docxy_insert`/`docxy_append` each take an optional
  `markdown` flag to splice formatted Markdown (headings, bold, lists,
  tables, links) into the document instead of plain text, and
  `docxy_format`/`docxy_set_style` apply direct run-level formatting (bold,
  color, highlight, font, size) and paragraph styles/alignment to a block
  range; the revision tools navigate imported changes and accept/reject one or
  all supported records as undoable edits; `docxy_page_color`,
  `docxy_watermark`, `docxy_page_borders`, `docxy_comment_resolve`,
  `docxy_comments_delete_all`, `docxy_display_mode`, `docxy_track_changes` and
  `docxy_track_changes_set` act only on a terminal docxy
  (a VS Code tab answers `unknown verb`) — and
  `xlsxy_list`, `xlsxy_new`, `xlsxy_status`, `xlsxy_sheets`, `xlsxy_read`,
  `xlsxy_get`, `xlsxy_set`, `xlsxy_clear`,
  `xlsxy_find`, `xlsxy_recalc`, `xlsxy_save`, `xlsxy_comments`,
  `xlsxy_comment_add`, `xlsxy_comment_remove`, `xlsxy_range_set`,
  `xlsxy_export_csv`, `xlsxy_import_csv`, `xlsxy_pivot`, `xlsxy_replace_all`,
  `xlsxy_sheet_add`, `xlsxy_sheet_remove`, `xlsxy_sheet_rename`,
  `xlsxy_row_insert`, `xlsxy_row_delete`, `xlsxy_col_insert`,
  `xlsxy_col_delete`, `xlsxy_eval`, `xlsxy_stats`, `xlsxy_charts`,
  `xlsxy_pivots`, `xlsxy_format`, `xlsxy_col_width`, `xlsxy_pivot_create`,
  `xlsxy_properties`, `xlsxy_set_properties`, `xlsxy_page_setup`,
  `xlsxy_page_header`, `xlsxy_print_area_set`, `xlsxy_print_area_add`,
  `xlsxy_print_area_clear`, `xlsxy_print_titles`, `xlsxy_page_break_insert`,
  `xlsxy_page_break_remove`, `xlsxy_page_break_reset`, `xlsxy_print_pages`,
  `xlsxy_export_pdf`, `xlsxy_flash_fill`, `xlsxy_autocorrect`,
  `xlsxy_import_text`, `xlsxy_text_to_columns`, `xlsxy_options`
  (51) — `xlsxy_flash_fill` runs Flash Fill on a column and
  `xlsxy_autocorrect` reads and edits AutoCorrect's switches, list and
  exceptions, `xlsxy_import_text` imports text as the Text Import Wizard
  reads it, `xlsxy_text_to_columns` runs Data › Text to Columns and
  `xlsxy_options` reads and sets File › Options' data conversion and
  editing options (all on a terminal `xlsxy`), `xlsxy_pivot_create` builds a REAL, persistent workbook pivot table
  on a new sheet (unlike the read-only, ad-hoc `xlsxy_pivot`),
  `xlsxy_properties`/`xlsxy_set_properties` read and set the document
  properties (File › Info), and the page-layout tools edit page setup,
  headers/footers, print areas, titles and page breaks, list the printed
  pages and print to PDF — all of a terminal `xlsxy` (a VS Code tab answers
  them with "unknown verb" for now). It's
  a thin bridge — it opens no document itself, only forwards to whichever
  `docxy`/`xlsxy` instance (a VS Code tab or a terminal pane) is already
  running (the `_new` tools are the exception: they create the file on disk
  themselves, then hand off to an instance via the same open forwarding);
  pass `target` (a substring of the instance/pane id) to disambiguate
  when several are open, or call `docxy_list`/`xlsxy_list` to see what's
  running.

## Install

Grab the `offxy-*.vsix` from the [latest release](https://github.com/yeroo/docxy/releases/latest)
and install it:

```sh
code --install-extension offxy-<version>.vsix
```

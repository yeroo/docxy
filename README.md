# Docxy

[![CI](https://github.com/yeroo/docxy/actions/workflows/ci.yml/badge.svg)](https://github.com/yeroo/docxy/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/yeroo/docxy/graph/badge.svg)](https://codecov.io/gh/yeroo/docxy)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/yeroo/docxy/badge)](https://scorecard.dev/viewer/?uri=github.com/yeroo/docxy)
[![crates.io](https://img.shields.io/crates/v/docxy.svg)](https://crates.io/crates/docxy)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**An office suite for Word documents, Excel workbooks, project schedules and
PDFs: a desktop app, terminal apps and editor extensions, built on small
engines with no third-party dependencies.**

The **docxy suite** is a desktop app that opens `.docx`, `.xlsx`, Microsoft
Project schedules and `.pdf` files side by side in tabs, with a ribbon, a File
backstage and light and dark themes, on Windows, Linux and macOS. The same
engines run the terminal apps (`docxy`, `xlsxy`, `yppxy` and `lookxy`), the VS
Code and JetBrains extensions, an editable HTML page and a set of Office COM
automation servers. The editors save losslessly: what one doesn't model is
written back byte for byte.

<p align="center">
  <img src="assets/suite-document.png" alt="The docxy suite with a Word document open, beside a workbook and a project schedule in tabs" width="860">
</p>

## Contents

- [The desktop suite](#the-desktop-suite)
- [Terminal apps](#terminal-apps)
- [IDE extensions](#ide-extensions)
- [Web and WebAssembly](#web-and-webassembly)
- [Office COM shims](#office-com-shims)
- [Zero-dependency core crates](#zero-dependency-core-crates)
- [Install](#install)
- [Building from source](#building-from-source)
- [Contributing, security and licence](#contributing-security-and-licence)

## The desktop suite

The suite (`suite/`, built on Zed's
[gpui](https://github.com/zed-industries/zed/tree/main/crates/gpui)) is one
window with a tab per open file. Each tab gets the ribbon its kind needs:

- **Word documents**: Home, Insert, Design, Layout, Mailings, Review and View.
  It edits text, styles, lists, tables, pictures, headers and footers,
  sections and columns, fields, comments and tracked changes (accept, reject,
  Compare). The Mailings tab runs a mail merge from a CSV list. Print Layout
  and Web Layout are available, and Word's dark mode for the page.
- **Workbooks**: Home, Insert, Page Layout, Formulas, Data, Review and View,
  over `gridcore`'s recalculation engine. That includes dynamic arrays and
  `LAMBDA`, pivot tables, charts, conditional formats, data validation, sort and
  filter, and sheet protection.

<p align="center">
  <img src="assets/suite-sheet.png" alt="A workbook in the docxy suite" width="860">
</p>

- **Projects**: Microsoft Project's Task, Resource, Report, Project and View
  tabs, over a Gantt chart that reschedules on every edit (Critical Path
  Method, resource leveling, baselines). Task Information and the timescale
  and zoom dialogs work as in Project.

<p align="center">
  <img src="assets/suite-project.png" alt="A project schedule with its Gantt chart in the docxy suite" width="860">
</p>

- **PDFs**: the pages as they look. You can follow links, read comments and
  fill in forms, then save, print or export them. Convert to editable document
  turns a PDF into a Word document, keeping the layout.

Every tab has a **File** backstage (New, Open, Info, Save As, Export, Account,
Options); a PDF tab has that ribbon tab only. Document, workbook and project
tabs also have a **Help** tab (F1, also on a hovered ribbon command), undo and
redo, find, and copy and paste in the formats other apps use (RTF and HTML).
A tab can be torn off into a window of its own. The theme is light, dark
or follows the system.

**File formats**

| Tab | Opens | Saves |
|---|---|---|
| Document | `.docx` `.docm` `.dotx` `.dotm`, `.doc` (Word 97-2003), `.rtf`, `.md`, `.html` `.htm` `.mht` `.mhtml`, editable `*.docx.html` | `.docx` `.dotx` `.dotm`, `.md`, `.html`, `.rtf`, `.txt`; export to PDF |
| Workbook | `.xlsx` `.xlsm` `.xltx` `.xltm` | the same; export to PDF |
| Project | `.yppx`, MSPDI `.xml`, `.mpx`, `.mpp` (read-only import) | `.yppx`, MSPDI `.xml` |
| PDF | `.pdf` | `.pdf` (form values, as an incremental update), PNG pages |

**Plugins.** Three kinds of shared library extend the suite, and none ships
with it:

- **Format and UI plugins** (a C ABI, `yppx_*` libraries) add project file
  types to Open and Save As. They can also add ribbon groups, dialogs, Task
  Information pages and Gantt overlays: see
  [Format plugins](PROJECT.md#format-plugins) and
  [UI plugins](PROJECT.md#ui-plugins-1532).
- **Integration plugins** give the suite an organisation's product names and
  icons, its Microsoft 365 sign-in settings and a silent token source: see
  [docs/integration-plugins.md](docs/integration-plugins.md).
- **Extensions** are Rust libraries in a `plugins/` folder beside the
  executable. They add their own tab kinds, settings sections and control verbs.

**Agents.** The running suite serves its open tabs to an agent over MCP: the
suite's executable with `--mcp` is the stdio server (`claude mcp add suite --
<suite executable> --mcp`). The executable is `suite.exe` on Windows,
`docxy-suite/docxy-suite` in the Linux tarball, `docxy.app/Contents/MacOS/suite`
on macOS, and `suite` in a build from source. A tool edits through the same code paths as the ribbon, so each edit
shows at once and is one step on the tab's undo stack. File › Options ›
General › *Allow control by agents* turns it off. See
[docs/suite-control.md](docs/suite-control.md).

**Platforms.** Windows x86_64, Linux x86_64 (X11 and Wayland) and macOS on
Apple silicon: see [Install](#install).

## Terminal apps

The terminal apps run where a desktop doesn't: over SSH, in tmux, in an
editor's shell. Each has the same ribbon and File backstage drawn in
characters, mouse support, a light and a dark theme, and a Help tab (F1).

<p align="center">
  <img src="assets/screenshot.png" alt="Terminal docxy editing a Word document" width="760">
</p>

### docxy: Word documents and Markdown

`docxy` edits `.docx` and Markdown in a character grid. It doesn't reproduce
Word's page layout; it shows a faithful, readable view of the document and
saves it losslessly. It also does the following:

- **Formatting.** Styles, lists, tables with merged cells, headers and footers,
  sections, a page view, and find and replace.
- **Review.** Tracked-change review, Compare, and mail merge.
- **Protection.** Document protection is honoured: read-only and
  comments-only restrictions are enforced, and a mode it can't enforce fails
  closed.
- **Markdown.** It opens and edits `.md` files, and Save As converts between
  `.md` and `.docx`. `$…$` math becomes Word equations and `mermaid` blocks
  become Word drawings, and both convert back.
- **Pictures** are drawn as real pixels in terminals that support the kitty,
  iTerm2 or Sixel protocol (WezTerm, Windows Terminal 1.22+). Other terminals
  show a labelled box.
- **PDFs** open read-only (`docxy file.pdf`). Their pages are drawn by
  `docxy-pdf`, which ships beside `docxy` in the release downloads. Save it as
  `docxy-pdf` (`docxy-pdf.exe` on Windows) next to `docxy` or on your `PATH`, or
  point `DOCXY_PDF` at it, whatever its name. Without it, docxy shows the PDF's
  text only.
- **Right-to-left text** in Hebrew, Arabic and mixed text is laid out in
  visual order, while copy, export and save stay in logical order.
- **Vim mode**: `--vim`.

```sh
docxy report.docx               # open a Word document (or .md, .pdf)
docxy                           # start screen: a new .docx/.md, or open one
docxy in.docx --pdf  out.pdf    # headless: export to PDF (embeds system fonts)
docxy in.docx --md   out.md     # convert Word → Markdown
docxy in.md   --docx out.docx   # convert Markdown → Word
docxy in.docx --html in.docx.html                 # editable HTML (see Web and WebAssembly)
docxy compare orig.docx rev.docx -o diff.docx     # tracked-changes comparison
docxy merge main.docx list.csv -o letters.docx    # mail merge, one copy per row
```

| Keys | Action |
|---|---|
| Ctrl-B · Ctrl-I · Ctrl-U | bold · italic · underline |
| Shift + arrows | select (Esc clears) |
| Ctrl-C · Ctrl-X · Ctrl-V | copy · cut · paste (the system clipboard) |
| Ctrl-F | find and replace |
| Ctrl-S · Ctrl-Z · Ctrl-Y | save · undo · redo |
| F1 | help for the current ribbon tab |
| F2 · F3 | page view · show marks |
| Alt-Shift-←/→ · Alt-Shift-A/R | previous/next tracked change · accept/reject it |
| Ctrl-Q · Esc | quit |

Every key, and the design, are in [ARCHITECTURE.md](ARCHITECTURE.md#15-keys).

### xlsxy: spreadsheets

`xlsxy` edits `.xlsx` workbooks over `gridcore`, a recalculation engine that
covers:

- a dependency graph over about 170 Excel functions, with Excel's semantics;
- defined names, structured table references and 3D references;
- dynamic arrays that spill, and `LAMBDA`;
- pivot-table refresh and editing, and a data model with relationships.

Inserting and deleting rows rewrites every formula and chart reference.
`.xls` opens in Compatibility Mode and saves back; `.xlsb` and `.ods` are
imported.

```sh
xlsxy book.xlsx                   # open a workbook (also .xls, .xlsb, .ods, .csv)
xlsxy book.xlsx --read-only       # (-r) never write the file
xlsxy in.xlsx --recalc out.xlsx   # headless: recalculate everything and save
xlsxy in.xlsx --csv out.csv       # headless: the active sheet as CSV
xlsxy corpus/xlsx/*.xlsx --verify # conformance: recalculate and diff against the cached values
```

The engine and its conformance scoreboard are in
[SPREADSHEET.md](SPREADSHEET.md).

### yppxy: project schedules

`yppxy` edits Microsoft Project schedules (MSPDI `.xml`, the native `.yppx`
package) as a task outline beside a terminal Gantt chart. It schedules with
`projcore`'s Critical Path Method engine (calendars, links with lag, constraints,
slack and the critical path) and levels resources. Binary `.mpp` files are
imported read-only through `mppread`.

```sh
yppxy plan.xml                                 # open MSPDI XML or a .yppx package
yppxy plan.yppx --gantt-md out.md              # headless: a Markdown/Mermaid Gantt chart
yppxy plan.xml  --report-md late-tasks out.md  # headless: a View Report
yppxy plan.xml  --save out.yppx                # headless: convert to .yppx
```

Its keys, the scheduling engine and the formats are in
[PROJECT.md](PROJECT.md#yppxy-keys).

### lookxy: Outlook and Exchange mail

`lookxy` is a three-pane mail client (folders, message list, reading pane) for
Exchange Online over Microsoft Graph, on the `mailcore` engine. It covers:

- browser sign-in with PKCE, so no password reaches lookxy;
- a local store with full-text search;
- background sync, with every change written locally first so the screen never
  waits for the network;
- the calendar, attachments, and agent control.

Run `lookxy`. Sign-in, keys and the security model are in [LOOKXY.md](LOOKXY.md).

## IDE extensions

- **VS Code** (`offxy-vscode`): `.docx` and `.xlsx` open in an editor tab, on the
  same engines compiled to WebAssembly. They follow the editor's font and
  colour theme, with VS Code's own undo, dirty state and hot exit. A `.pdf`
  opens read-only. See [VSCODE.md](VSCODE.md) and
  [offxy-vscode/README.md](offxy-vscode/README.md).
- **JetBrains IDEs** (`offxy-jetbrains`, IntelliJ platform 2024.2+): the same
  wasm engines run on the JVM through Chicory, with no webview. A `.docx` opens
  in a native editor and an `.xlsx` in a native grid. See
  [offxy-jetbrains/README.md](offxy-jetbrains/README.md).

Both extensions offer their open tabs to agents on the same
[control surface](docs/agent-control.md) as the terminal apps. Right-to-left
text in a `.docx` stays in logical order there for now.

## Web and WebAssembly

- **Editable HTML.** `docxy doc.docx --html doc.docx.html` writes one HTML
  file that is a docxy editor offline in any browser. It has the suite's ribbon
  and page view, and holds the original `.docx` and the engine. Its
  Content-Security-Policy is `default-src 'none'`, so the page makes no network
  requests. Save in the browser writes the edits back. docxy and the suite open
  the page like a `.docx`, and when nobody edited it they return the embedded
  file byte for byte.
- **The engines as `.wasm`.** [`docxwasm`](docxwasm) and [`gridwasm`](gridwasm)
  are hand-written C-ABI bridges, without `wasm-bindgen`, and the PDF renderer
  builds too ([`suite/pdfpages`](suite/pdfpages)). The browser tests are in
  [`webapp/`](webapp).

## Office COM shims

[`wordcomshim`](wordcomshim/README.md) and [`xlcomshim`](xlcomshim/README.md)
are Windows COM servers that answer as `Word.Application` and
`Excel.Application`, on `comshimcore`. Software that automates Office to write
a `.docx` or `.xlsx` keeps working on a machine without Office, with docxcore
and gridcore producing the files. They register per user. They ship as
`docxy-comshim-setup.exe` and a zip (see [Install](#install)).

## Zero-dependency core crates

The engines are pure `std` Rust, with no third-party crates, so they can be
audited, embedded and compiled to WebAssembly:

| Crate | What it is |
|---|---|
| `opccore` | ZIP and DEFLATE, an XML parser, and the OLE2 compound-file reader of `.doc`, `.xls` and `.mpp` |
| `docxcore` | the WordprocessingML engine: document model, rendering, editing, PDF export |
| `gridcore` | the SpreadsheetML engine: workbook model, formula parser and evaluator, recalculation, lossless `.xlsx` |
| `projcore` | project scheduling: task and calendar model, MSPDI, the CPM scheduler, `.yppx` |
| `mppread` | the reader of Microsoft Project's binary `.mpp` |
| `htmlbundle` | packs and unpacks editable HTML (`*.docx.html`) |
| `helpdocs` | the help manuals' reader, search and context help |
| `buildinfo` | the build stamp every program reports |

`docxcore` embedders that build `RenderOptions` themselves set `bidi: None` for
logical order, or pass a `BidiProjector`. The rest of the workspace is listed
in [CONTRIBUTING.md](CONTRIBUTING.md).

## Install

Every download is on the [latest release](https://github.com/yeroo/docxy/releases/latest).
The terminal apps' single files come with a `.sha256` checksum and a keyless
cosign signature (`.sig` and `.pem`), and carry a GitHub build-provenance
attestation. Every other download, except the IDE extensions, comes with a
`.sha256`. The installers are not yet code-signed. [SIGNING.md](SIGNING.md)
says how to verify each download and where signing stands.

**Windows x86_64**

| Download | What it installs | Verify |
|---|---|---|
| `docxy-suite-setup.exe` | the desktop suite (per user) | `.sha256` |
| `docxy-suite-windows-x86_64.zip` | the desktop suite, as a folder | `.sha256` |
| `docxy-tui-setup.exe` | `docxy`, `xlsxy` and `docxy-pdf` | `.sha256` |
| `docxy-windows-x86_64.exe`, `xlsxy-windows-x86_64.exe`, `docxy-pdf-windows-x86_64.exe` | one terminal app each | `.sha256`, cosign, attestation |
| `docxy-comshim-setup.exe`, `docxy-office-shims-windows-x86_64.zip` | the Office COM shims | `.sha256` |

**Linux x86_64**

| Download | What it installs | Verify |
|---|---|---|
| `docxy-suite-linux-x86_64.tar.gz` | the desktop suite: `docxy-suite/` with the `docxy-suite` program and its two libraries | `.sha256` |
| `docxy-linux-x86_64`, `xlsxy-linux-x86_64`, `docxy-pdf-linux-x86_64` | one terminal app each | `.sha256`, cosign, attestation |

Run `docxy-suite/docxy-suite` where you unpacked it. A launcher and icon for the
desktop come from [packaging/linux](packaging/linux/README.md). Install the
fonts metric-compatible with Office's (Calibri, Cambria, Arial, Times New Roman,
Courier New), so documents break lines where Word does:

```sh
sudo apt install fonts-crosextra-carlito fonts-crosextra-caladea fonts-liberation
```

**macOS (Apple silicon)**

| Download | What it installs | Verify |
|---|---|---|
| `docxy-suite-macos-aarch64.dmg` | `docxy.app`, the desktop suite | `.sha256` |
| `docxy-cli-macos-aarch64.tar.gz` | `docxy`, `xlsxy` and `docxy-pdf` | `.sha256` |
| `docxy-macos-aarch64`, `xlsxy-macos-aarch64`, `docxy-pdf-macos-aarch64` | one terminal app each | `.sha256`, cosign, attestation |

**IDE extensions**: `offxy-<version>.vsix` (`code --install-extension
offxy-<version>.vsix`) and `offxy-jetbrains-<version>.zip` (Settings › Plugins ›
Install Plugin from Disk).

**From source with cargo.** `yppxy` and `lookxy` ship as source only. Each
terminal app installs from this repository:

```sh
cargo install --locked --git https://github.com/yeroo/docxy docxy
cargo install --locked --git https://github.com/yeroo/docxy xlsxy
cargo install --locked --git https://github.com/yeroo/docxy yppxy
cargo install --locked --git https://github.com/yeroo/docxy lookxy
```

This `docxy` has no `docxy-pdf` beside it, so it shows a PDF's text only. To get
the pages, take `docxy-pdf` from a release and save it as `docxy-pdf`
(`docxy-pdf.exe` on Windows) next to `docxy` or on your `PATH`, or build it as in
[Building from source](#building-from-source). The suite can't be installed with
`cargo install`, because it needs its workspace's build settings.

### Installers: custom branding

A company can ship docxy under its own name. A brand is a packaging project
over a docxy release, and the released programs stay byte for byte as they
are. It does the following:

- pins the release;
- holds every name the user sees in one file;
- writes the Linux tarball and the Windows installer, with their shortcuts,
  icons, install folder and file associations.

The Office automation ProgIDs and CLSIDs stay docxy's. The worked example is
[examples/branding/example-corp](examples/branding/example-corp/README.md).

## Building from source

```sh
git clone https://github.com/yeroo/docxy
cd docxy
cargo build --release          # the engines, the terminal apps, the COM shims
(cd suite && cargo build --release)   # the desktop suite
python3 scripts/stage-suite-runtime.py suite/target/release   # put the shared std beside it
```

The suite is its own workspace and must be built from `suite/`, where cargo
reads `suite/.cargo/config.toml`. It links Rust's standard library as a shared
library, which the staging script copies beside the executable, so
`suite/target/release/suite` then runs as shipped. Terminal docxy's PDF renderer, run from the
repository root, is
`cargo build --release --manifest-path suite/Cargo.toml -p pdfpages --bin docxy-pdf`.
Building `docxy --html` pages needs the `html-export` feature
(`cargo build -p docxy --features html-export`) and
`rustup target add wasm32-unknown-unknown`. On Linux the clipboard needs the
`libxcb` development packages (`libxcb1-dev libxcb-render0-dev
libxcb-shape0-dev libxcb-xfixes0-dev`). Tests, the two workspaces and the UI
harness are covered in [CONTRIBUTING.md](CONTRIBUTING.md).

Sample files to try:

```sh
cargo run -p docxcore --example gen_sample        # writes assets/sample.docx
cargo run -p gridcore --example gen_sample_xlsx   # writes assets/sample.xlsx
yppxy assets/sample-plan.xml                      # a small synthetic schedule
```

## Contributing, security and licence

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[code of conduct](CODE_OF_CONDUCT.md). Report a vulnerability privately as
[SECURITY.md](SECURITY.md) describes.

MIT © yeroo. See [LICENSE](LICENSE).

The desktop suite's PDF view, terminal docxy's `docxy-pdf` and the VS Code
extension's PDF viewer use PdfCraft, hayro, Vello and lopdf, and the fonts,
character maps and colour profile they embed, under their own licences: see
[NOTICE](NOTICE).

# xlsxy — Spreadsheets in the terminal: architecture & build plan

A terminal editor for Microsoft Excel `.xlsx` workbooks, built on a headless,
near-complete Excel **calculation engine**. Sibling of `docxy` (same repo, same
philosophy: dependency-free cores, thin TUI shells, lossless round-trips).

> **Name / crate / binary:** `xlsxy` (so `cargo install --git
> https://github.com/yeroo/docxy xlsxy` installs the `xlsxy` command). The
> engine lives in the `gridcore` library crate, which also runs the desktop
> suite's workbook tabs (see the [README](README.md#the-desktop-suite)).

Unlike docxy — where the terminal view is deliberately a *reduced* rendering —
xlsxy's ambition is **calculation fidelity**: the goal is near-100% of Excel as
a calculation engine. Formatting is display-level only (number formats,
bold/italic/color); reproducing Excel's visual styling is a non-goal.

---

## 1. Goals / non-goals

**Goals**
- Open, view, edit, create, and save `.xlsx` without corrupting them.
- A **headless-first calculation engine** (`gridcore`): dependency-graph
  recalculation, Excel-compatible semantics, embeddable as a library.
- **Measured conformance**: recalculate real workbooks and diff against Excel's
  own cached values — a scoreboard, not a claim (§8).
- Grid editing UX with Excel muscle memory: formula bar, A1 navigation, range
  selection, fill-down semantics, ref-translating copy/paste.
- Lossless save: everything unmodeled (pivots, conditional formatting, …)
  preserved byte-for-byte. Page setup (#612) is modeled and patched back one
  attribute at a time, so an untouched sheet's print setup is still
  byte-identical. Charts are now modeled (§4a), so an *edited*
  chart is regenerated and a moved/deleted drawing has its anchor rewritten;
  untouched ones still round-trip verbatim.
- Headless CLI: `xlsxy in.xlsx --recalc out.xlsx`, `xlsxy in.xlsx --csv out.csv`,
  `xlsxy in.xlsx --pdf out.pdf`.
- Printing (#612): `gridcore::print` paginates sheets as Excel does (print
  areas, titles, breaks, fit-to, page order, hidden rows/sheets) and writes
  them as PDF; xlsxy edits page setup, print areas, titles and breaks through
  its control verbs and exports PDF from File › Export and `--pdf`.
- Legacy formats (#603): `xlsxy book.xlsb` (also `.ods`) imports the
  values, formulas, number formats, date system and defined names through
  `gridcore::legacy`; other formatting is not imported, and Ctrl+S writes
  `book.xlsx` beside the original (`book1.xlsx`, ... if that exists); the
  status line names the target.
- Excel 97-2003 Compatibility Mode (#874): `xlsxy book.xls` opens the
  workbook bound to itself, with a 65,536 x 256 grid and `[Compatibility
  Mode]` in the title; the import also reads the cell formatting the model
  holds. Ctrl+S writes it back as BIFF8 (`gridcore::legacy::write_xls`),
  first asking about anything the file can't hold (charts the import
  dropped, tables, conditional formatting, ...). Save As Excel 97-2003
  Workbook enters the mode; File > Info > Convert (`wb.convert`) replaces
  the `.xls` with an `.xlsx`. A BIFF8 file under another name (an `.xlt`)
  is still an import.
- Protected View (#894): on Windows, a workbook whose `Zone.Identifier`
  says it was downloaded (ZoneId 3 or 4; `opccore::zone`, shared with the
  suite) opens in Protected View: a bar under the ribbon and
  `[Protected View]` in the title. Navigation, Find, Go To, copying and
  page counts (`print.pages`) work; every key, ribbon command, vim command,
  click and control verb that would edit is refused, and nothing is
  written, Save As and printing to PDF included, until Enable Editing (the bar's button, File › Info, or
  `wb.enable-editing`). Enable Editing trusts the unchanged file for the
  session. XLSTART is a trusted location, as in Excel.

**Non-goals (at least initially)**
- Full visual formatting *editing* (fonts, fills, borders); v1 renders what the
  file specifies, it doesn't restyle.
- VBA/macros (preserved, never executed).
- Excel's pixel layout, embedded objects, form controls (preserved, not shown).

**Long-range direction** (details in §9): pivot tables as a real aggregation
engine, then a multi-table data model with relationships and measures — the
seed of a BI product with `gridcore` as its core.

---

## 2. Workspace layout

```
opc/        shared OPC/container plumbing: zip, inflate, zipwrite, xml
            (extracted from docxcore; std-only, zero deps)
docxcore/   WordprocessingML engine (unchanged; re-exports opc modules so its
            public API stays stable)
gridcore/   SpreadsheetML engine: model, xlsx I/O, formulas, recalc, numfmt
            (std-only, zero deps beyond opc)
docxy/      document TUI (existing binary)
xlsxy/      spreadsheet TUI + headless CLI (ratatui + arboard, like docxy)
```

Versioning: `docxcore`/`docxy` keep the shared workspace version; `opc`,
`gridcore`, and `xlsxy` version independently (young crates move fast, docxy
releases must not be forced by them).

Why one repo: atomic cross-crate refactors while the shared layer stabilizes,
one CI/release/corpus infrastructure. A future split (e.g. if `gridcore` grows
its own community) is cheap with `git filter-repo`; the reverse is not.

---

## 3. gridcore: the model

```
Workbook
  sheets: Vec<Sheet>
  styles: Styles            # xf table → number format + bold/italic/color
  shared: SharedStrings
  date1904: bool
Sheet
  name: String
  cells: BTreeMap<(row, col), Cell>    # sparse; (0-based row, col)
  col_defs: Vec<ColDef>                # widths etc., preserved + editable width
  row_attrs: BTreeMap<row, RawAttrs>   # heights etc., preserved verbatim
  merges: Vec<Range>                   # rendered read-only, preserved on save
Cell
  value: CellValue           # Empty | Number(f64) | Text | Bool | Error
  formula: Option<Formula>   # source text + parsed AST
  style: u32                 # xf index, preserved
```

**Outline.** Row and column outline levels, `hidden` and `collapsed` stay
where the file keeps them, in `row_attrs` and `ColDef.attrs`, read and
edited by whole attribute name. `Sheet.outline` holds `<outlinePr
summaryBelow summaryRight>`. `gridcore::outline` derives the groups from the
levels: maximal runs at a level or deeper, each with a summary row after it
(or before it, with summaries above). It provides Group/Ungroup (up to level
7), collapse/expand, the level buttons, Show/Hide Detail, Clear Outline and
Auto Outline. `gridcore::edit::subtotal` inserts its totals through
`insert_rows`, one group at a time from the bottom up, so formulas and row
attributes move as they would for a hand insert, and `remove_subtotals`
deletes them through `delete_rows`. The save writes `outlinePr` only when
the settings changed, and `sheetFormatPr outlineLevelRow/Col` from the live
levels.

Numbers are `f64` (as in Excel); dates are serial numbers plus the workbook's
1900/1904 flag, interpreted at display/function level. Text cells remember
whether they came from a shared string so unedited rich-text cells keep their
original `si` entry.

---

## 4. Load & save — the round-trip strategy

Same strategy that keeps docx files safe, adapted to SpreadsheetML:

**On load:** unzip; parse `xl/workbook.xml` (sheet list, 1904 flag),
`xl/_rels/workbook.xml.rels`, `xl/sharedStrings.xml`, `xl/styles.xml`
(display subset), and each worksheet's `<sheetData>` (+ `<cols>`,
`<mergeCells>`). Keep **every part byte-for-byte**, including the original
worksheet XML sources.

**On save:**
- Regenerate only `<sheetData>` (and `<cols>`/`<dimension>` when touched) and
  **splice** it into the original worksheet XML — sheet-level features we don't
  model (conditional formatting, sheet views) ride
  along untouched. This is the spreadsheet analogue of docxy's `sectPr` splice.
- Data validation is modelled (`gridcore::validation`): typed entries are
  checked against the cell's rule (Stop/Warning/Information alerts), a paste
  carries the source's rules, and the Data Validation dialog edits them. A save
  leaves an untouched `<dataValidation>` byte for byte and rewrites only the
  attributes of an edited one (`DataValidation::orig`); new rules are appended.
  x14 (`extLst`) validations are preserved, not edited. A cut-paste moves the
  cut cells' rules with them and replaces the destination's, and every rule
  cell on any sheet keeps checking what it checked, a reference to a cut cell
  following it (`validation::cut_rules`, #1050): a rule is split into parts
  in which each reference is wholly in or out of the cut, since its formula
  is written once for its anchor. A name that binds otherwise on the
  destination sheet is replaced by its definition (one absolute range), else
  those cells keep the rule where they were. Moving to a sheet that can't
  hold rules leaves them on the cut cells, and the status says so.
- Rewrite the drawing part's anchors in place (`drawing::rewrite_anchors`) so a
  moved or deleted drawing persists. Every other byte of that part survives —
  including whole anchors for shapes and text boxes we don't model, which is
  what `Drawing::anchor_ix` (an index over ALL anchors, not just parsed ones)
  exists to get right. A chart this session authored carries its own new part
  and is marked `ANCHOR_AUTHORED`, so it never claims an index in the old one.
- Regenerate a chart part only when its `ChartData::edited` is set; an untouched
  chart's `xl/charts/chartN.xml` is copied verbatim, keeping the formatting the
  model doesn't carry.
- Append new strings to `sharedStrings.xml` (existing entries untouched, so
  unedited rich-text strings survive), update its counts.
- Drop `xl/calcChain.xml` (its content-type override and relationship too) and
  set `<calcPr fullCalcOnLoad="1"/>` — Excel rebuilds the chain and recalcs,
  so a stale chain can never corrupt the file.
- Shared formulas: cells that belonged to a shared-formula group are written as
  ordinary per-cell formulas (expanded via ref translation, §5).
- Write a STORED zip via `opc::zipwrite`, all other parts verbatim.

**Fidelity gate:** load → save → reload is semantically identical; saved files
open cleanly in Excel; a corpus round-trip test enforces it (§8).

### 4a. Charts as a live, range-backed model

Charts were "unmodeled, preserved"; they are now read and written as *ranges*
rather than as frozen number caches, which is what lets an editor repoint one.

- **Parsing** (`gridcore::drawing::parse_chart`): each `<c:ser>`'s `<c:f>`
  becomes that series' `values_ref` / `name_ref`, `<c:cat>`'s becomes the
  chart's `categories_ref` *when it is a supported single-level ref naming a
  single line of cells*, and a fill directly on the series gives its `color`.
  The union of those refs is the chart's own box, `ChartData::source`.
- **`ChartSource`** carries `(sheet, range, cat_col)` and knows how to write
  itself back as an absolute `Sheet1!$B$2:$B$5` (`f_ref` / `to_ref` /
  `header_ref`, and `label_ref` for the row reading below) and how to read one
  back (`parse_f_ref`), plus `union`. `cat_col` means the label column only in
  the column reading; on a row chart it holds the column the *series names* come
  from, since labels in a row are not a column index.
- **Building one from cells** (`sheet::chart_from_range`): the header row names
  each series, the first mostly-non-numeric column supplies the category labels,
  and every mostly-numeric column becomes a series. That is the **column**
  reading (`by_row: false`); with `by_row: true` it is the transpose — the first
  column names each series, one row of labels supplies the categories, and every
  mostly-numeric row becomes a series (see *Chart orientation* at the end of
  this section, and
  [`suite/docs/chart-orientation.md`](suite/docs/chart-orientation.md)).
  `range_numbers` / `range_labels` read the cells a field points at.
- **Writing** (`xlsx::chart_space_xml`): an edited chart is written with live
  `numRef` / `strRef` refs *and* their caches, so Excel treats it as a real
  chart bound to the cells and updates it when they change. Each cache is sized
  from its own slot — a series' point count is its own values' — because series
  are re-pointed one at a time and a chart-wide count would pad the short ones
  with zeros the next parse would read back as real points.
- **Only what can be authored is regenerated** (`xlsx::chart_is_writable`):
  `chart_kind_is_writable` accepts bar, column, line and pie, and
  `ChartData::complex` (set by `parse_chart` when the plot area holds more than
  one `*Chart` group, or a `<c:grouping>` that isn't `clustered`/`standard`)
  vetoes the rest. A scatter, doughnut, radar, bubble, stacked or combo chart
  round-trips **verbatim** even when marked edited. A **multi-series pie** does
  NOT, any more: `CT_PieChart` declares `ser` with `maxOccurs="unbounded"`
  (`EG_PieChartShared`, ECMA-376 Part 1 `dml-chart.xsd`), so a `<c:pieChart>`
  holding several `<c:ser>` is schema-valid — Excel merely plots the first — and
  `chart_space_xml`'s pie arm writes every one of them, the same `{sers}` the
  bar and line arms use. It used to emit `series.first()` alone, which is why
  `parse_chart` marked such a chart `complex` and why every panel door refused
  to build one; the writer stopped losing series, so both went
  (`a_pie_that_arrives_with_two_series_stays_editable`,
  `three_series_clicked_to_pie_survive_a_save_and_a_reopen`, and
  [`suite/docs/pie-series.md`](suite/docs/pie-series.md)). The trade is the
  usual one, said here because this change moved a class of chart across it: an
  imported multi-series pie is now REGENERATED on edit rather than copied, so
  its per-slice `<c:dPt>` fills, `<c:dLbls>`, legend placement and
  `<c:firstSliceAng>` go the way they do on every other writable chart, where
  before they round-tripped verbatim. A scatter's and a bubble's
  `<c:xVal>`/`<c:yVal>`/`<c:bubbleSize>` ARE read — each folds into
  `ChartData::source` and is kept on the series as `ChartSeries::point_refs`,
  so the panel's `rebuild_source` sees the same cells the loader did instead of
  rebuilding such a chart's box out of its label cells alone. What the LOADER
  never gives those kinds is a `values_ref` or a cached point: the numbers under
  `<c:xVal>` are not read, so regenerating one would write an EMPTY column
  chart, which is why the kind isn't writable and the part round-trips verbatim.
  (Live, the two slots can coexist — the panel's SERIES VALUES field is offered
  for every kind, so re-pointing a scatter's series installs a `values_ref`
  beside its `point_refs`, and `rebuild_source` folds both. Picking a writable
  TYPE doesn't relabel such a chart into that empty chart either: if ANY of its
  series still carries nothing but points, `chart_set_kind` authors the whole
  chart afresh from its own box, so a half-re-pointed scatter can't keep the
  series the user touched and lose the one nobody did. Points the loader could
  not turn into a ref at all — a literal `<c:numLit>`, or an `<c:f>` too big to
  hold — add nothing to `point_refs` and are recorded as
  `ChartSeries::points_unheld` instead, so that door is shut on them too rather
  than left open by the empty vec. The mark is per point ELEMENT, so a series
  with one readable half and one unreadable one carries both it and a ref.) A
  series `<c:f>` this model can't hold (a whole column, a defined name, a
  multi-area ref) — under `<c:tx>`, `<c:val>` or `<c:cat>`, where `complex` is
  the only place to say it — sets `complex` for the same reason: the slot
  stays empty, and regenerating would write the cached numbers back as
  `<c:numLit>`, freezing a live chart. A **`<c:multiLvlStrRef>` category** is
  refused alongside them, for a reason of its own: that is Excel's MULTI-LEVEL
  category (one `<c:lvl>` per level) where this model holds a single line of
  labels, so regenerating would write a one-level `<c:strRef>` naming *every*
  level's cells beside a cache holding one level's — the ref and its cache in
  different orders. It is the import-side twin of the panel's
  `categories_shape_err`. The **element** is what decides, not the shape of
  its `<c:f>`: the usual multi-level ref is a rectangle, but two levels over
  one category name the *line* `$A$2:$B$2`, which nothing in the range tells
  from an ordinary row of labels. A `<c:cat>` rectangle stays refused on its
  own account whoever wrote it, being a shape neither reading produces. Such a
  chart comes back with `categories_ref = None`, a narrower `source` box and
  its part kept verbatim (`parse_chart`,
  `a_multi_level_category_ref_is_one_this_model_cannot_hold`,
  `a_multi_level_category_over_one_category_is_refused_too`) — so unlike the
  orientation cases the rest of this section describes, the symptom is a
  frozen, shrunk-box chart rather than one that reads the wrong way round.
  (Every kind above fires on a column-oriented chart too: a `<c:val>` of
  `Sheet1!$B:$B` is the commonest of the lot, and it is a column chart's ref
  far more often than a row chart's.)
- **Sparse caches**: Excel omits the `<c:pt>` for a blank or non-numeric source
  cell, so the parse places each point at its `idx` rather than appending.
  Appending would shift everything after a gap one place left, and an edited
  chart would write that shift back.
- **Structural edits follow the refs** (`edit::shift_chart_refs`, called from
  `structural_edit`): inserting or deleting rows and columns re-bases every
  `ChartSource` — a `home` flag distinguishes a chart's own sheet from a
  sheet-qualified ref — and a series whose cells are wholly deleted loses its
  ref rather than being left plotting a stranger's numbers.
- **Anchors are editable**: `Sheet::drawing_part`, `Sheet::drawings_removed` and
  `Drawing::anchor_ix` are what let a save move or delete one drawing without
  touching the rest of the part (see the save bullets above).

Both editors use this: xlsxy's Insert ▸ Chart and the desktop suite's Chart
panel, whose range fields are documented in
[`suite/docs/range-selector.md`](suite/docs/range-selector.md). Those fields
show and accept references the way Excel writes them — `=Budget!$A$1:$D$5`, with
the `$` anchors and the sheet qualifier — and a qualifier naming another sheet is
resolved against the workbook, so a chart can plot a sheet it doesn't float over.

**Chart orientation.** Which way round a chart reads its range — each column a
series (the default, and every chart written before the feature existed) or each
row — is `ChartData::by_row`. Nothing in SpreadsheetML stores it, so the writer emits
whatever rectangle each ref holds and the loader **infers** the flag back from
their shape; the panel's `Switch Row/Column` button flips it by re-deriving the
chart through `chart_from_range`. The inference's ambiguous cases and the
`<c:cat>` fallback a row chart must not take are written up in
[`suite/docs/chart-orientation.md`](suite/docs/chart-orientation.md).

---

## 5. The formula language

`gridcore::formula` — lexer → parser → AST → evaluator, plus a **serializer**
(AST → text), because several features are ref rewriting in disguise:

- **Shared formulas** (`<f t="shared">`): expand the master by shifting
  relative refs.
- **Copy/paste**: Excel translates relative refs by the paste offset.
- **Row/column insert/delete** (shipped): shift every affected ref across
  the whole workbook — absolute or not — and `#REF!` the deleted ones.

AST covers: numbers, strings, booleans, errors; refs with `$` anchoring and
sheet qualifiers (`Sheet1!A1`, `'My Sheet'!A1`); ranges (incl. whole-row/col
`A:A`, `1:1` — phase B); operators `+ - * / ^ % & = <> < <= > >=`, unary `±`,
range/union/intersection; function calls. The node design leaves room for
`LET`/`LAMBDA` closures (phase C) so dynamic arrays are additive, not a rewrite.

**Value semantics** follow Excel: the eight error values (`#DIV/0!`, `#N/A`,
`#NAME?`, `#NULL!`, `#NUM!`, `#REF!`, `#VALUE!`, `#SPILL!`) propagate through
operators; empty cells coerce to `0`/`""` by context; booleans coerce to 1/0;
text→number coercion in arithmetic; 15-significant-digit display.

---

## 6. The recalculation engine

Dependency-graph recalc **from day one** (this is the spine; a full-recalc
placeholder would be painful to retrofit):

- Parse each formula once; extract its reference set (cells + ranges).
- Maintain forward/reverse dependency edges. Editing a cell dirties its
  dependents transitively; only dirty cells re-evaluate, in topological order.
- **Circular references** → as in Excel, without iterative calculation the
  cells on a circle are 0 (cells downstream of it evaluate normally), and the
  engine reports them (`Engine::circular_refs`, also at open); xlsxy shows
  Excel's warning when an edit or an opened file brings a new circle, a
  `Circular References: <ref>` footer segment, and `wb.path.circular`. When
  the workbook enables iterative calculation (`calcPr iterate`), a circle
  iterates up to its count, and a converged circle stays put on recalc.
- **Calculation options** (#674): `Workbook::calc` (`CalcSettings`) holds the
  mode (`calcMode`: Automatic, Automatic except data tables — the same here,
  there are no data tables — and Manual), Set precision as displayed
  (`fullPrecision`), the remembered iteration limits, `concurrentManualCount`,
  `concurrentCalc` and Transition formula evaluation (`sheetPr
  transitionEvaluation`, mirrored on every sheet once the user changes it).
  Save patches only the `calcPr` attributes the model says differently from
  the part, so unknown ones survive; a file's `fullPrecision="0"` is kept but
  never applied until the user turns the setting on. In **manual** mode an
  edit evaluates only the formulas typed; their dependents, the volatile
  formulas, blocked spill anchors and the readers of any spill write are
  *stale* (`Engine::is_stale`, shown as `Calculate`) until `recalc_all`
  (Calculate Now, F9, every sheet) or `recalc_sheet` (Calculate Sheet,
  Shift+F9; other sheets' dependents stay stale). With iteration on, each
  manual Calculate runs one pass per circle. A manual-mode file opens
  with a full calculation (nothing stale; the hosts' open step,
  `calc::load_fresh`); an automatic file keeps its cached values, except
  that a user's Open outside Protected View recalculates its volatile formulas
  (`NOW`, `RAND`, ..., not a D-function) and what reads them and counts as a
  change, as Excel's does (`calc::open_volatile`, #805; the wasm
  bridge calculates every file on open). A save keeps `fullCalcOnLoad="1"`. Set precision as displayed (`gridcore::calc`) rounds
  every constant whose format shows fixed decimals (not General, dates, text,
  fractions or scientific) after "Data will permanently lose accuracy.", then
  rounds typed constants and formula results as they are written; switching it
  on is the one undo step, the mode and other settings are not history.
  The hosts differ on what they rebuild: xlsxy and the wasm bridge
  recalculate everything after a structural edit, as do sort, fill and
  filter in the desktop suite, while the suite's structural edits and its
  undo and redo keep the formulas stale in manual mode (`Engine::inherit_stale`,
  and a flag on each undo snapshot). The control
  surface is `wb.calc`, `wb.calc.set` and `wb.recalc {sheet}`
  (docs/agent-control.md); the desktop suite has Formulas › Calculation
  and F9 / Shift+F9, xlsxy Ctrl+F9 / Shift+F9.
- **Formula auditing** (#675): `gridcore::audit` holds Error Checking's
  rules (`Rule`: error value, number stored as text, inconsistent formula,
  formula omitting adjacent cells, formula referring to empty cells, unlocked
  formula cell), which of them are on (`Workbook::audit_rules`, empty-cell
  references off by default), and `check_cell` / `flags`. Ignore Error is
  `Sheet::ignored_errors` (`<ignoredErrors>`): an untouched element is saved
  byte for byte, an edited one regenerated with the attributes the model does
  not carry kept, and insert and delete of rows and columns move or drop its
  ranges. `Xf::unlocked` reads `<protection locked="0"/>`. The trace arrows
  are data (`precedent_arrows`, `dependent_arrows`, `error_arrows`, over
  `Engine::direct_dependents`), and `gridcore::evalsteps` takes a formula apart
  in calculation order for Evaluate Formula (the part to calculate next is
  marked by `formula::to_string_marked`; `IF`, `IFS`, `IFERROR`, `IFNA` and
  `CHOOSE` calculate only what they pick). The desktop suite draws the green
  corner indicator and smart tag, runs Formulas › Error Checking, the traces,
  Remove Arrows, Evaluate Formula and Ctrl+[ / Ctrl+] (all levels with Shift);
  arrows are view state, never saved, and an edit removes them. xlsxy and the
  wasm bridge have none of it yet.
- **Graceful degradation, never corruption:** a formula the engine can't parse
  or evaluate (unknown function, unsupported construct) keeps Excel's cached
  value, is never re-evaluated, and is saved byte-faithful. With
  `fullCalcOnLoad` set, Excel recalculates on open. Partial coverage can make
  a value *stale*, never *wrong by our hand*.
- Volatile functions (`NOW`, `TODAY`, `RAND`…) and dynamic dependencies
  (`INDIRECT`, `OFFSET`) are phase B: volatile cells dirty on every recalc;
  dynamic refs report their resolved dependencies back to the graph after each
  evaluation.

Phase A ships ~100 core functions (math, aggregation, logic, text, basic
lookup, date display); the registry is a table so growing toward Excel's ~500
is data entry plus semantics tests, not architecture.

---

## 7. xlsxy: the TUI + headless CLI

- **Grid view:** A/B/C column headers, row-number gutter, column widths from
  the file, frozen formula bar (`A1 ▸ =SUM(B1:B9)`), sheet tabs, status bar
  with Sum/Average/Count for the selection (like Excel's status bar).
- **Editing:** type to replace, `F2` to edit in place, Enter/Tab commit and
  move, Esc cancels; `=` starts a formula; Del clears; undo/redo, which keep
  the last 100 steps as Excel does (adding or renaming a sheet keeps them and
  is not a step; deleting a sheet clears them).
- **Navigation:** arrows, PgUp/PgDn, Ctrl-arrows (data-edge jump), Ctrl-Home,
  mouse click/drag/wheel, click sheet tabs.
- **Clipboard:** ranges copy as TSV to the OS clipboard (arboard, like docxy);
  internal paste translates relative refs Excel-style.
- **Display fidelity (read-only in v1):** number formats (General, dates,
  percent), bold/italic/color resolved from `styles.xml`.
- **Outline (Data tab):** Group/Ungroup (Alt+Shift+Right/Left), Show/Hide
  Detail, Subtotal… (Excel's dialog, with Remove All), Auto Outline, Clear
  Outline and Settings…. A row outline gutter sits left of the row numbers,
  and a column outline line above the headers, with clickable level and
  +/- buttons. Every command is one undo step; refusals record none.
- **Data Form (Data tab, Form…):** Excel's data form over the list at the
  cursor, one record at a time: Find Prev/Find Next, field edits (computed
  fields read-only), New (appended below the list, formula fields filled
  down), Delete (asks first; the list's rows below move up) and Criteria
  (DGET's criteria: `>10`, `<>x`, `=abc`, wildcards, plain text begins
  with). The record logic is `gridcore::edit::dataform`.
- **Headless:** `--recalc out.xlsx` (load → full recalc → save) and
  `--csv out.csv` — the engine with no terminal, scriptable and CI-testable.
- Cross-suggestion: `docxy book.xlsx` says "try xlsxy"; `xlsxy report.docx`
  says "try docxy".

---

## 8. Testing & the conformance scoreboard

The strategic piece: **conformance is measured, not claimed.**

- **Oracle harness:** every real `.xlsx` stores Excel's computed value cached
  next to each formula. The harness loads a corpus, recalculates with
  `gridcore`, and diffs against those cached values → a scoreboard
  ("N% of M formula cells match") that drives function priorities and catches
  semantic regressions. Starts in phase B; the phase-A fixture tests are its
  embryo.
- **Round-trip goldens:** load → save → reload, semantically identical; saved
  bytes stay a valid OPC package; unmodeled parts byte-identical.
- **Engine unit/property tests:** ref math (A1 ⇄ (row,col), translation),
  coercion tables, per-function semantics incl. error propagation.
- **Manual gate:** saved workbooks must open cleanly in real Excel.

---

## 9. Phased roadmap

- **Phase A — Foundation (this branch)** ✅ *shipped.* `opc` extraction; `gridcore` model +
  lossless xlsx I/O; formula parser/serializer; dependency-graph recalc;
  ~100 functions; `xlsxy` grid TUI; headless `--recalc`/`--csv`; fixtures +
  round-trip tests. *Acceptance:* real workbooks open/edit/save/reopen cleanly
  in Excel; recalc matches cached values on fixtures; docxy untouched.
- **Phase B — Conformance push** ✅ *shipped: oracle harness (`--verify` + corpus/xlsx CI gate); whole-row/col refs, defined names, INDIRECT/OFFSET, XLOOKUP/*IFS, date/financial/statistical batch; structured table refs; 3D sheet spans; iterative calculation; the full number-format runtime (real format-code rendering behind TEXT() and cell display). Corpus: 17 LibreOffice-oracle workbooks, 461/461 formula cells (100%), plus the round-trip/robustness suite in CI. Remaining (rolls forward): real-Excel corpus files.* Corpus oracle harness + scoreboard; function
  coverage to ~300 (date/time, statistical, financial, text); defined names,
  whole-row/col refs, 3D refs, structured table refs; `INDIRECT`/`OFFSET`
  dynamic deps; volatile functions; iterative calculation; `TEXT()` and the
  full number-format runtime.
- **Phase C — Dynamic arrays** 🔄 *in progress: the spill engine shipped —
  formulas whose results are arrays spill into neighboring cells with
  `#SPILL!` blocking/recovery, ownership tracking (typing into a spill breaks
  it, Excel-style), and spill-aware recalculation; `A1#` spill references
  (stored as `_xlfn.ANCHORARRAY`), `@` implicit intersection (`_xlfn.SINGLE`),
  array constants `{1,2;3,4}`, elementwise operator broadcasting, and `LET`;
  array functions: `SEQUENCE`, `RANDARRAY`, `TRANSPOSE`, `SORT`, `SORTBY`,
  `UNIQUE`, `FILTER`, `CHOOSEROWS`/`CHOOSECOLS`, `TAKE`/`DROP`,
  `HSTACK`/`VSTACK`, `TOCOL`/`TOROW`, `EXPAND`, `WRAPROWS`/`WRAPCOLS`; lookups
  (`INDEX`/`MATCH`/`V·HLOOKUP`/`XLOOKUP`/`SUMPRODUCT`) accept computed arrays.
  Anchors save as `<f t="array" ref="…">` with cached spill values, so other
  engines read the results. `LAMBDA` shipped too: first-class function values
  with lexical `LET` capture, immediate invocation `LAMBDA(x,…)(v)`, named
  custom functions through workbook defined names (with dependency tracking
  into the lambda body), and the functional battery —
  `MAP`/`REDUCE`/`SCAN`/`BYROW`/`BYCOL`/`MAKEARRAY`. Scalar functions lift
  elementwise over array arguments (`ABS(A1:A3)` spills;
  `IF(A1:A3>0,"y","n")` lifts while scalar `IF` stays lazily branched).
  Optional lambda parameters shipped: `LAMBDA(x,[y],…)` with `ISOMITTED`
  (omitted arguments bind as blank). Remaining: dynamic-array oracle
  coverage (needs LibreOffice 24.8+/real Excel — 24.2 predates these
  functions).* Spill semantics + `#SPILL!`; `FILTER`, `SORT`, `UNIQUE`,
  `SEQUENCE`, `XLOOKUP`; `LET`/`LAMBDA` (closures).
- **Phase D — Pivot engine** 🔄 *in progress: the columnar query core
  (`gridcore::frame`) shipped — `Frame` snapshots of ranges/Tables,
  group-by on rows and columns, all eleven pivot aggregations
  (sum/count/countNums/average/max/min/product/stdDev(p)/var(p)), filters,
  grand totals, Excel's case-insensitive grouping and default ascending
  sort. Pivot parts (`pivotTableDefinition` + `pivotCacheDefinition`, wired
  through workbook `pivotCaches`) parse read-only into the model, and
  **refresh** recomputes the output region from current source data:
  `xlsxy --recalc` refreshes headlessly, `F9` refreshes in the TUI; saving
  a refreshed, edited or created pivot patches a moved location ref and sets
  `refreshOnLoad="1"` so real Excel rebuilds its own layout from the same
  definition, while an untouched pivot's parts are saved as loaded. Refresh
  applies page filters and hidden items and evaluates calculated fields;
  pivots we don't model — a non-worksheet cache source, several measures on
  rows next to column fields, a data field or calculated field we can't
  read, a source we can't resolve — are never refreshed (stale-not-wrong). Pivot *editing*
  shipped too: `Ctrl-P` opens a field editor in the TUI (add fields to
  rows/columns/values, remove them, cycle aggregations) with live refresh
  after every change; save rewrites the edited definition part
  (regenerated `pivotFields`/`rowFields`/`colFields`/`dataFields`, stale
  `rowItems`/`colItems` dropped, styles preserved) so the layout round-trips
  and real Excel rebuilds from it. Subtotal rows shipped: outer row-field
  groups get "<value> Total" control-break rows (Excel's default with
  nested row fields, honoring `defaultSubtotal="0"` opt-outs). Creating pivots
  from scratch shipped: `Ctrl-P` on a data selection (or inside a Table)
  writes real pivotCacheDefinition + pivotTableDefinition parts with full
  OPC wiring, lands the pivot on a fresh sheet, and opens the field editor
  — validated externally (openpyxl parses the created pivot; LibreOffice
  opens it as a genuine pivot table and regenerates its own cache records).
  Remaining: real-Excel pivot corpus files.* Pivot parts parsed (already preserved from A);
  a **columnar snapshot + group-by/aggregate query layer**, deliberately
  format-independent; pivot refresh/edit in the TUI. The query layer — not the
  XML — is the point: it is the aggregation core everything later builds on.
- **Phase E — Data model** 🔄 *in progress: the core shipped as
  `gridcore::model`. A `DataModel` holds named `Frame`s (from workbook
  Tables, CSV via the std-only `Frame::from_csv` parser, or built
  programmatically), **many-to-one relationships** (`Sales[ProductID]` →
  `Products[ID]`, one-side uniqueness enforced), and named **measures**
  written in ordinary Excel formula syntax over `Table[Column]` references —
  the whole gridcore function library works inside measures
  (`SUM(Sales[Amount])/SUM(Sales[Qty])`, `SUMIFS`, `SUMPRODUCT`, …), and
  measures compose by name. `expanded_frame` joins related dimension
  columns transitively (star schema, `RELATED`-style blanks for unmatched
  keys); `model_pivot` groups by any related column and evaluates measures
  per group with **filter context** propagated through the relationships.
  xlsxy opens `.csv` files directly (imported as a workbook and, as in
  Excel, saved back to the `.csv` as text; a `.tsv` is saved as `.xlsx`),
  `.xlsb`/`.ods` as imports saved as `.xlsx` (values, formulas, number
  formats and names; not other formatting), and `.xls` in Excel's
  Compatibility Mode, saved back as `.xls`. The TUI surface shipped: `Ctrl-M` opens the model view (tables,
  relationships, measures) with prompt-driven editing — `r` relates
  `Sales[PID] = Products[ID]` (validated against the live tables), `m`
  defines `Total = SUM(Sales[Amount])`, `p` materializes a report
  (`Base; rows; values[; cols]`) into a fresh sheet, `d` deletes.
  Definitions persist across save/load in a custom `xl/gridcoreModel.xml`
  part (a gridcore extension — Excel ignores it; our round-trip keeps it).
  DAX-style row-context iterators shipped: `SUMX`/`AVERAGEX`/`MAXX`/
  `MINX`/`COUNTX`/`COUNTAX` evaluate an expression once per table data row
  with bare `[@Col]` references bound to that row — in sheet formulas over
  Excel Tables (with whole-table dependency tracking) and in model
  measures, where filter context restricts the iterated rows. Delimited
  imports sniff their separator (comma/semicolon/tab; `.tsv` opens
  directly). Remaining: more sources (JSON, databases).* Multiple
  tables, relationships, measures over the phase-D query core; sources
  beyond xlsx (CSV first). Headless-first: by this point `gridcore` is a
  small BI engine that happens to have a terminal frontend.

- **Phase F — Breadth push** ✅ *shipped: a wide worksheet-function
  expansion so real workbooks stop hitting `#NAME?`. Added families across
  the library — financial (`IPMT`/`PPMT`, `SLN`/`SYD`/`DDB`/`DB`,
  `EFFECT`/`NOMINAL`, `MIRR`/`XNPV`/`XIRR`, `CUMIPMT`/`CUMPRINC`,
  `PDURATION`/`RRI`/`ISPMT`/`DOLLARDE`/`DOLLARFR`); statistics
  (`CORREL`/`PEARSON`/`SLOPE`/`INTERCEPT`/`RSQ`/`FORECAST`, `COVARIANCE.*`,
  `DEVSQ`/`AVEDEV`/`GEOMEAN`/`HARMEAN`/`STANDARDIZE`/`TRIMMEAN`,
  `SKEW`/`KURT`/`FISHER`/`FISHERINV`, `PERCENTRANK`/`PERCENTILE.EXC`/
  `QUARTILE.EXC`, the `…A` variants); date/time (`DATEVALUE`/`TIMEVALUE`,
  `YEARFRAC`, `DAYS360`, `WORKDAY`/`NETWORKDAYS` incl. `.INTL`); text
  (`TEXTBEFORE`/`TEXTAFTER`/`TEXTSPLIT`, `DOLLAR`/`FIXED`); lookup/info
  (`XMATCH`, `ADDRESS`, `ERROR.TYPE`, `TYPE`); math (`MROUND`, `ROMAN`/
  `ARABIC`, `BASE`/`DECIMAL`, `SQRTPI`, `SUMX2MY2`-family, `COMBINA`/
  `FACTDOUBLE`, the hyperbolic/reciprocal trig set, matrix `MMULT`/
  `MINVERSE`/`MDETERM`/`MUNIT`); engineering (`BITAND`-family, `DEC2BIN`/
  `HEX2DEC` and all cross-base conversions, `DELTA`/`GESTEP`); and the full
  database family (`DSUM`/`DCOUNT`/`DGET`/…). Each batch lands with
  Microsoft-documented conformance tests; the corpus stays 461/461. Twin
  of docxy's browser, `compare-xlsx/` tiles xlsxy next to Excel over the
  xlsx corpus classified by `corpus/tools/classify_xlsx.py` (search by
  feature tag or worksheet-function name).*

- **Phase G — Review & comments** ✅ *shipped: cell comments, modelled the
  same way docxy handles Word review comments. `gridcore::comments` reads
  both legacy `xl/comments*.xml` notes and modern threaded conversations
  (resolving authors through `xl/persons`), and authors legacy notes with
  the full OPC wiring — comments part, VML note box, worksheet
  `<legacyDrawing>` hook, content types, relationships — so a note written
  in xlsxy opens as a real note in Excel and survives round-trips. xlsxy
  grew a Word/Excel-style **ribbon** (F9 to engage; Home / Insert / Review /
  View tabs, mouse- and keyboard-driven) whose **Review** tab drives the
  comment lifecycle: New, Delete, Prev/Next navigation, and a toggleable
  side panel. Commented cells are underlined in the grid (the terminal
  analogue of Excel's red triangle).*

- **Phase H — UX parity with docxy** ✅ *shipped: xlsxy grew the editor
  chrome docxy already had, translated to a grid. A **File backstage**
  (New / Open / Info / Save As / Export CSV) with a folder browser + live
  workbook preview, and a **welcome screen** on launch with no file.
  **Cell-formatting authoring** — bold/italic, font & fill color,
  horizontal alignment, and number format via the Home ribbon + pickers,
  backed by a new gridcore `styles.xml` *append-writer* (`Styles::intern`
  + `splice_styles`) that adds fonts/fills/numFmts/xfs without disturbing
  a single existing style byte, so it round-trips. **View toggles**:
  Show Formulas (Ctrl+`) and freeze panes, saved per sheet in the
  workbook (`showFormulas`, `<pane>`), and light/dark theme and ribbon
  auto-hide, persisted to `~/.config/xlsxy/view.conf`. **Templates
  and XLSTART** (#614): a workbook started from a template (`.xltx`/`.xltm`)
  asks Save As on its first save; `book.xltx` in `~/.config/xlsxy/XLSTART`
  is the template File › New and Ctrl+N start from; launched with no file,
  xlsxy opens the first workbook in XLSTART, then in the folder named by
  `alt_startup_path=<dir>` in `view.conf`, instead of the welcome screen
  (one workbook per window: the rest are counted, not opened). **Navigation**:
  Find & Replace (Ctrl+H, literal replace across formulas and values) and
  Go To (Ctrl+G) for A1 refs, `Sheet!A1`, and defined names. And a
  **`--vim` modal mode**: Normal/Visual/VisualLine with hjkl, `gg`/`G`/
  `0`/`$`, `w`/`b`, `i`/`a`/`c`, `x`, `v`/`V`, `dd`/`yy`/`p`, `u`/Ctrl-R,
  and a `:` command line (`:w :q :wq :x :q!`).*

Each phase ships independently through the existing signed-release pipeline.

---

## 10. Risks & mitigations

- **Excel semantics are deep** (coercions, date bug, criteria matching,
  floating-point display). Mitigation: the oracle scoreboard makes gaps
  visible and rankable instead of anecdotal.
- **Regenerating `<sheetData>` near unmodeled features** (tables, data
  validation ranges) — mitigated by splicing into the original XML and
  preserving all sibling elements; corpus round-trips guard it.
- **Recalc performance on large sheets** — dirty propagation bounds work to
  the affected subgraph; sparse storage keeps memory proportional to content;
  columnar snapshots (phase D) are the long-term answer for aggregation loads.
- **Two TUIs drift apart** — accepted for now; shared chrome is extracted
  *after* xlsxy exists, when what's actually common is known.

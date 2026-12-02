# The scripted UI test harness

Every visual change in the desktop suite used to be verified by a person
installing a build and looking at it. That is why two regressions — a
drag-to-select that ran auto-fill, and dashes on an ordinary selection —
reached an installer before anyone noticed. Neither was reachable from a unit
test: both live in event handling and rendering, and gpui `#[test]` blows up the
moment a view is constructed.

The harness drives the app by verbs, screenshots it, and asserts on the pixels,
in an instance that **cannot touch the real one**.

```text
test drag-to-select does not fill
  open ../fixtures/basic.xlsx
  click A1
  snapshot A1:C5
  drag A1 -> C5
  assert range is A1:C5
  assert no fill preview
  assert cells unchanged
  shot cell:A1:C5
```

Two halves, in two workspaces:

| Half | Where | What it does |
|---|---|---|
| the app side | `suite/docxy/src/harness.rs` | an opt-in [`ctlcore`](../ctlcore) server: the verbs, the state reply, and the region geometry |
| the driver side | `uiharness/` (root workspace) | the script format, the launcher, `PrintWindow` capture, the pixel probes, the runner |

## Running the committed cases

```bash
(cd suite && cargo build --release)   # the harness drives a built suite; from suite/ (#2330)
cargo run -p uiharness -- run uiharness/cases/sheet-selection.uit
```

That one command starts a sandboxed instance, runs every case in the file
against it, files a PNG per `shot`, and stops it again. It exits non-zero if any
case failed. Name several files and each gets its own instance, the same fresh
state scripts/ui-linux-sweep.py gives every script: cases within one file share
an instance on purpose, but no file inherits another file's tabs or view
settings. Windows needs a desktop session for `PrintWindow`. Linux can run
on a private virtual display, including on CI; see [Capture on Linux](#capture-on-linux).

Output is a line per step, passing or not, because a transcript that mentions
only the failure leaves you guessing whether the setup even worked:

```text
case: drag-to-select does not fill — FAILED
  ok    open ../fixtures/basic.xlsx
  ok    drag A1 -> C5
  FAIL  assert no fill preview
        expected: no fill armed and nothing previewed
        observed: filling=true, fill_preview=A1:C5
```

Useful flags on `run`:

| Flag | Effect |
|---|---|
| `--suite EXE` | drive this binary. Otherwise `$UIHARNESS_SUITE` if it is set (an error if it does not name a file), otherwise the first build found — release before debug, under `suite/target/` then `target/`, relative to the repository this crate was built from and then the working directory. Release wins over debug whatever their dates, so every run prints the binary it drove as its first line — that is what makes a stale release build answering for a fresh debug one visible |
| `--run DIR` | where evidence is filed (default `./uiharness-runs`, which is git-ignored). The path a capture lands on is `<case>/<line>-<region>.png`, so two runs sharing this directory *at the same time* would file over each other's pictures — give them different `--run` directories if you run them in parallel. The instances themselves never share anything: each gets its own sandbox |
| `--sandbox DIR` | the throwaway config root, for one script file only (a multi-file run starts an instance per file and refuses a named sandbox — each needs its own, or the second file reopens the first file's session). Default `<run>/sandbox-<pid>-<timestamp>-<n>`, one per file. Every default is unique and retained for diagnosis; the harness performs no recursive cleanup. A directory you name yourself is also yours to manage and is kept |
| `--keep` | leave the last file's instance running after the run (earlier files' instances are always shut down; run a failing file alone with `--keep` to inspect it) |
| `--desktop NAME` | run the suite on a separate Win32 desktop, never shown — see below |

### On a separate desktop

gpui shows the suite's window and takes the foreground when it starts, which
on a long pass can steal your keyboard mid-sentence. `--desktop NAME` starts
the suite on a Win32 desktop of its own — `WinSta0\NAME`, created if it is not
there, reused if it is — that is never switched in: nothing appears on your
screen and nothing can take the focus. Off Windows the flag is an error.

Captures still work. Window enumeration is per-desktop, so the harness
attaches its own thread to `NAME` before it touches the instance: the run's
`shot`/`window`/`assert` and any later
`uiharness --config <sandbox> --desktop NAME …` see the window exactly as if
it were on yours. `--keep` leaves the instance reachable only this way — a
plain `uiharness --config <sandbox> window` from your desktop reports "no
visible top-level window", which is the truth: the window is not on your
desktop.

The launch retargets the suite's stdout and stderr at
`<sandbox>/suite-output.log` (`STARTF_USESTDHANDLES`) and creates no console
for it (`CREATE_NO_WINDOW`), so its output goes to the log rather than your
terminal; when the instance exits before connecting, `run` quotes that log's
tail, so a refusal from the isolation gate stays visible.

The desktop buys no more than that. The clipboard belongs to the window
station, not the desktop, so a clipboard case on the separate desktop still
reads and writes yours.

### Evidence

Every capture lands under the run directory in a folder named for the test that
took it, so a failing case can be looked at afterwards:

```text
uiharness-runs/drag-to-select-does-not-fill/007-cell-a1-c5.png
```

Names are slugged (`cell:A1:C5` → `cell-a1-c5`) — a colon in a Windows path is a
stream separator, and a capture named straight from a region would silently
write somewhere else. The number is the step's line in the script: two steps may
look at the same region, and without it the later capture would overwrite the
one the failure above it points at.

### Crash log

The suite (harness or not) appends every panic, on any thread, to
`<config root>/docxy/crash.log`: the sandbox for a harness instance, otherwise
`%APPDATA%\docxy\crash.log`. The same file gets the start-up failures `main`
otherwise only prints: the harness control server failing to start and
"control by agents is unavailable". The release build has no console, so this file
is often the only place a panic shows up. An entry has a UTC timestamp, pid,
version, thread, message, `file:line:col` and a backtrace. Past 256 KiB the log
moves to `crash.log.1`. A stack overflow, a native or GPU access violation, an
abort and `taskkill` never reach it, so for those the exit code is the only
evidence. On Windows and Linux a release build carries line tables
(`debug = "line-tables-only"` in `suite/Cargo.toml`), so its backtrace names
each frame's file and line. On Windows they resolve through `suite.pdb` next
to the exe, which the installer ships; without it every frame reads
`<unknown>`. The macOS `.app` ships no dSYM, so its backtraces have no line
numbers.

## Driving one by hand

Working a case out interactively beats guessing at it. Start an instance
yourself, then attach:

```bash
DOCXY_CONFIG_DIR=/tmp/sandbox suite.exe --harness
uiharness --config /tmp/sandbox ping
uiharness --config /tmp/sandbox call drag '{"from":"A1","to":"C5"}'
uiharness --config /tmp/sandbox rect cell:A1:C5
uiharness --config /tmp/sandbox shot grid --test scratch
uiharness --config /tmp/sandbox assert border A1:C5 solid teal
```

`--config` is the sandbox the instance was started with; the control directory
is derived from it exactly as the app derives it, so the two cannot end up
looking in different places. It defaults to `DOCXY_CONFIG_DIR` in your own
environment. `--ctl DIR` names the control directory outright.

`DOCXY_HARNESS=1` is equivalent to `--harness`, for a launcher that cannot add
an argument.

A harness instance takes nothing from the agwinterm pane it was started from
(#697). The runner removes every `AGWINTERM*` variable from the child's
environment, and the suite ignores them anyway in harness mode, for launchers
that pass the whole environment through: a harness instance is always named
`suite-<pid>`, never `suite-<pane id>`, and never runs `agwintermctl` to signal
activity. A normal suite in a pane keeps both.

## Writing a case

A script (`*.uit`) is plain text. `#` starts a comment, with two exceptions:
inside `type` and `call`, whose payloads are taken verbatim, because `#` is a character a
spreadsheet test has every reason to type; and inside a **border** assertion
(`assert border …` / `assert no border …`), where a `#` followed by exactly six
hex digits is a colour (see [Colours](#colours)) rather than a comment — so
there, a comment after the colour needs a space or a non-hex word first. The
exception is that narrow on purpose: a border assertion is the only step that
names a colour, and plenty of ordinary words are six hex digits (`decade`,
`beefed`, `deface`), so `assert range is A1:C5 #decade later` comments cleanly.
A `test <name>` line starts a case and everything under it belongs to that case.
Two cases may not share a name — not in one file and not across the files of one
run; their captures would land on top of each other, and the run refuses before
it launches anything. "Share a name" is judged after the name is folded to its
evidence directory, so `smoke case` and `Smoke-Case` count as the same name.

`parse_script` is a **pure function over the text**, and the runner parses every
file before it launches anything — so a typo costs milliseconds rather than a
cold start, and every accepted and rejected form is a unit test.

### Steps

| Step | Drives |
|---|---|
| `open <path>` | the file, resolved **against the script's own directory** — never the working directory. A file the app could not read is an ERROR, not a silent green step: the loaders substitute an empty document and record the reason in `status`, so the step reads the status back and stops the case there |
| `open copy:<path>` | copy that fixture to `<sandbox>/<case-slug>/<original filename>` and open the copy; refuses an existing destination. Use this for saves and exports so their outputs stay in the run sandbox and the original fixture stays untouched |
| `open copy:"<path>" as <name>` | copy the same fixture under a distinct plain filename (no separators or `..`), so a case can open multiple tabs without the suite focusing an existing path; quotes keep a source path containing ` as ` unambiguous |
| `call <verb> <json-object>` | send a raw control request, including Project verbs such as `call task.set {"uid":2,"duration":"3d"}`. JSON is parsed before launch and retained verbatim, including quoted `#`; trailing comments are not allowed. Non-object/invalid JSON is a script error; a refused request is an `ERROR` with the server message |
| `call-error <verb> <json-object> => <message>` | require the app to refuse the request with a message containing the given text; a successful request or different refusal fails the step |
| `click <cell> [shift] [double] [ctrl]` | the cell's click handler (press, click, release); `ctrl` adds an area |
| `drag <from> -> <to> [ctrl]` | press, one move per cell crossed, release; `ctrl` adds an area. `to` and a bare space read the same. On a Project tab the ends are entry-table cells (drawn rows, as for `click-cell`), `ctrl` is ignored, and the sweep makes the range selection (#560) |
| `type <text>` | one key event per character. The text is taken verbatim between its ends; the whitespace on either side of it is trimmed, so `type   =SUM(` types `=SUM(` |
| `key <k> [k…]` | those keys, in order: `escape`, `enter`, `tab`, `up`, `alt`, `f2`, `ctrl+c`, `shift+down`, … (`tab` and `shift+tab` go through the app's bound *action*, which is where gpui sends them — see below) |
| `select chart <n>` | the press on a chart card, counting from 0 |
| `focus <field>` | the click on a reference field |
| `snapshot <range>` | remembers those cells, for a later `assert cells unchanged` |
| `shot <region>` | files a PNG of the region |
| `assert …` | see below |
| `native-dialog cancel` | Windows only: the suite's native dialog, answered from outside the process (see [Open's real picker on Windows](#opens-real-picker-on-windows-2195)) |
| `native-dialog open <path>` | Windows only: the same, typing the path (written as `open` takes it, `copy:` included) into its File name box and pressing OK |
| `window click <region>` | Windows only: a left click on the region's centre, posted to the suite's window as window messages |

### Tab is the one key that is not a key press

gpui reserves Tab and Shift-Tab for focus traversal: it matches key *bindings*
before it delivers a key-down event, so those two never reach the app's
`on_key`. The app binds them as actions instead (`InsertTabAction` /
`OutdentAction`), which is where its Tab behaviour lives — on a sheet, commit
the open edit and move one cell right or left.

The harness routes them the same way, so `key tab` and a literal tab inside
`type` both reach the real handler. This is worth stating because the obvious
implementation — push every keystroke into `on_key` — makes `key tab` a silent
no-op on a sheet, and a case asserting the selection *did not* move would then
pass against a perfectly correct app. `ACTION_KEYS` in `harness.rs` lists what
gets re-routed, and a test fails if it drifts from what `cx.bind_keys`
registers.

While the File screen is open, every key — Tab and Shift-Tab included — goes
to the File screen (`on_key`: a dialog or the more-tabs list first,
then PageUp/PageDown/Home/End scroll the page), so nothing reaches the tab
hidden under it.

Reference fields, for `focus`: `chart-range`, `chart-title`, `categories`,
`series-name:N`, `series-values:N`, `cond-format`.
Data › Text to Columns is a dialog (`text-to-columns`), driven with the
`dialog-*` verbs like the others, and so is Data › Data Validation
(`data-validation`, with its alert `data-validation-alert`).

**`open` always loads the file from disk.** The cases in a script share one
instance — a process per case would multiply a two-second launch by however
many cases there are — so `open` is the only setup a case has, and it has to
mean the same thing on case 5 as it did on case 1. In a harness instance it
therefore replaces the tab whether or not it has unsaved edits, silently. Not
everything a case leaves behind sets the dirty flag — an uncommitted in-cell
edit, the selection, the scroll position — so reloading only the dirty ones
would carry the rest into the next case, and a case would pass or fail on the
order it ran in. (A normal instance still asks before discarding unsaved work,
and still keeps it if you say no; `open`'s `reopen: "ask"` asks the same
question, as an app dialog — see [Open modes](#open-modes-and-protected-view).)

⚠️ **No modal dialog may sit on a path a verb can reach.** `rfd` runs its own
message loop on the app thread, which stops the control pump dead — the window
keeps answering Windows messages so it *looks* alive, while every verb after it
times out with nothing on stderr to say why. The Save As
dialog a `key ctrl+s` on a never-saved or read-only workbook would raise, and the
unsaved-changes prompt on close are each gated on `harness.is_none()` (the
reopen question is an app dialog now, see [Dialogs](#dialogs)); anything
new in that family needs the same guard, and should refuse in words instead
(`tab.status`), which a case can read. Save As itself is driven with the
[`save-as`](#save-as-the-clipboard-and-the-fill-handle) verb, which hands the
save functions the path the dialog would have answered with. The app's own dialogs are not in that
family: they are app state that never runs a loop of their own (see
[Dialogs](#dialogs)).

### The fixture

Cases run against `uiharness/fixtures/basic.xlsx`: one sheet, a `Region/Q1/Q2`
header and four rows in `A1:C5`, and one bar chart anchored below and right of
`A1:D5` so it never sits under a drag. It is committed — a UI test must not
depend on a build step running first — but generated from literals in
`uiharness/tests/fixture.rs`. Change `build()` there and regenerate, or the
drift check fails:

```bash
UIHARNESS_REGEN_FIXTURE=1 cargo test -p uiharness --test fixture
```

Nothing in the harness reads a user document, which is the point of the fixture
living under the harness's own directory.

`basic.docx` is a copy of the repository's blank Word template
(`offxy-vscode/mcp/templates/blank.docx`) for the cross-kind ribbon smoke case.
`doc-table.docx` has a paragraph before and after a two-cell table; the
`doc-state.uit` case uses it to check that the table tabs show only in a table.
`rulers.docx` has contrasting page margins, first-line and hanging indents,
and four pages of text. `doc-rulers.uit` checks the painted ruler at two zooms.

Every verb goes in through **the same entry point the pointer or keyboard
would**. A verb that reached past a handler into the state it maintains could
pass while the handler under test was broken — the one way this harness could be
worse than nothing.
`selection-set` is a setup exception: it places the caret through the editor API
because the UI cannot place it by document offset, so it does not test clicking
or dragging a selection. `window-size` and `window-zoom` are setup exceptions
that call GPUI window APIs. `title-tab` calls the same handler methods as the
title-bar arrows and dropdown items, and `tab-select` calls `select_tab`, the
tab chip's click handler. `pointer-click`/`pointer-drag`/`pointer-wheel` are the hit-testing
exception (#545, #1028): real `PlatformInput` events dispatched through gpui, for
overlap order a handler call cannot see; `real-key`/`real-type` (#1027) are the
same for the keyboard, for which root handles a key (`key`/`type` call `on_key`).
`backstage-page {"page":"open"}` is a setup exception: it sets the default page
directly, as opening File does. `proj.new` calls `add_tab(Kind::Project)`, the
Backstage › New › Project card's handler; F11 also commits the active plan's
pending cell edit first, and `proj.new` does not.

⚠️ **"The same entry point" usually means the handler, not the hitbox.** A verb calls
the method a handler calls; it does not synthesize a pointer at a coordinate and
let gpui hit-test the element tree. So the harness sees what a handler *does*,
and cannot see **which elements carry handlers at all**. `drag A1 -> C5` runs
`grid_press_cell` → `grid_drag_over` → `grid_release`; it never touches the
deferred fill-handle hitbox that sits over the cells, so a case's `assert cells
unchanged` would stay green if someone put a second handler back on that handle.

The exception is `pointer-click`/`pointer-drag` (#545) and `real-key`/`real-type`
(#1027): they queue real `PlatformInput` mouse and key-down events on the control reply, and the pump dispatches them
through `Window::dispatch_event` once the entity borrow ends — so hit testing
runs through gpui exactly as an OS click would. Before a pointer verb runs, the
pump draws the window (#1121), as gpui itself does before a key-down: the point
the verb aims at and the hitboxes its events land on then both come from the
current state, never from whichever frame the platform's tick last drew. A
whole gesture (press, moves, release) hit-tests that one frame. They exist
precisely for what handler-calling verbs cannot express: hit order between
overlapping elements, like the more-tabs list (deferred, priority 1) over the
sheet's fill handle (deferred, priority 0).

That is exactly how the auto-fill-on-sweep regression arrived, so it is not a
hypothetical gap. It is closed **in the app, not in a case**:
`sheet_fill_start` refuses while a grid gesture is in flight
(`grid_gesture_in_flight`), which makes any mid-sweep handler on that element
inert whatever fires it. The guard's truth table is a unit test in the suite
(`a_press_that_landed_on_the_grid_cannot_arm_a_fill`) — a guard the harness
cannot reach still has to be something a test can, or nothing notices when it
stops guarding. The rule to take from this: when a regression is *an element
wired wrongly* rather than *a handler behaving wrongly*, a case cannot be the
whole guard — put the invariant where the state changes, test it there, and let
the case cover the behaviour around it.

### UI plugins (#1532)

A `yppx_*` library may also contribute user interface (PROJECT.md, "UI
plugins"): the same `plugin <name>` line installs it, and the suite loads
its UI when its version target names this host's version. What it adds is
reported like the built-ins, marked `"plugin": true`: `ribbon-read`'s
commands and gallery tiles (a contributed control with a built-in's id
replaces it in place, so the built-in's slot then reads `plugin: true`; a
group with a contributed dialog launcher reads `launcher: true` and, when the
plugin names them, `launcher_tip` and `launcher_key_tip`, #1669; each
`galleries` entry reads `shown`, `first_shown` and `more`, the model's
in-place window of a swatch gallery whatever its group's fit state: the tile
count, the first tile and whether a More button follows, and `drawn_shown`,
`drawn_first` and `drawn_more`, what the last frame drew in place, null when
the gallery was not drawn in place then (another tab, a collapsed group),
#1823),
`menu-read`'s items (the row, bar, column and chart menus; `menu-open
{"target":"chart"}` opens the chart's own menu beside the bars: Timescale... and
Zoom... are live and open their dialogs, the rest of Project's items are drawn greyed), and `dialog-read`'s controls (a dialog a
plugin command opened is `plugin`; Task Information gains the plugin's
pages). A contributed command runs through `ribbon-click` and `menu-click`
like a built-in, as one undo step with its status on the status line.
`project-overlay {}` reads the shapes the plugins' overlay returned for the
active Project's chart (`{count, shapes:[{kind, ...}]}`, in chart pixels),
the ones the chart paints after its bars. `app-info`'s `plugins` lists the
libraries loaded (`ui: true` for one with user interface, its command ids
under `ui`) and skipped. `project-plugin-ui.uit` drives the fixture's.

### Start screen

A harness instance starts with the sample document as tab 0, which most cases
assume. A script whose first lines (before its first case) say `start screen`
starts without it instead (#806): no tab, the File > New page up, as a product
launch with nothing to restore. The runner puts an empty marker file,
`<config root>/docxy/start-screen`, in the sandbox before the launch; only a
harness instance reads it. `start-screen.uit` drives it.

### Operating systems

A script whose first lines (before its first case) say `os <name>…`
(`windows`, `linux`, `macos`, each once) runs only there (#2195). Elsewhere
`uiharness run` prints `<path>: skipped (os …)` and launches nothing, and the
sweep reports the script `SKIP`, which leaves its exit code at 0.
`open-picker-windows.uit` is `os windows`; `file-keys-open-refused.uit` is
`os linux macos`.

### Format plugins

The suite loads its format plugins (`yppx_*` shared libraries that add
project file types, see [PROJECT.md](../PROJECT.md#format-plugins)) once, at
start, from `<config root>/docxy/plugins`, so a case cannot add one. A script
names the ones its instance starts with in `plugin <name>` lines before its
first case:

```text
plugin yppx_fixture

test save-as writes the plugin's type
  open copy:../fixtures/schedule.xml
  call save-as {"path":"plan","format":"fakeproj"}
```

The runner copies each one, built beside uiharness (`yppx_fixture.dll`,
`libyppx_fixture.so`, `libyppx_fixture.dylib`), into the sandbox's
`docxy/plugins` as `<name>.<dll|so|dylib>`, the name the loader takes, before
it launches the suite; a missing one is an error before anything launches.
`yppx_fixture` is the test fixture `projcore/tests/plugin_fixture` builds
(a fake `.fakeproj` type, MSPDI passed through, declared the default save
type): `cargo build --release -p
uiharness -p plugin_fixture`, which the Linux sweep's build step does. A
harness instance never inherits `$YPPX_PLUGIN_DIR`, so without `plugin`
lines it loads none, whatever the machine has installed.
`project-plugin.uit` is the case; a terminal script takes no `plugin` line.

### Extension plugins

The suite loads its extension plugins (Rust `docxy_ext_*` libraries that add
tab kinds, settings sections, a Mail and control namespaces, #2330) once, at
start. A harness instance reads them from the folder `$DOCXY_EXT_PLUGIN_DIR`
names instead of `<exe dir>/plugins`, and every launch points that at the
sandbox's `ext-plugins/` and never passes the parent's on: without
`ext-plugin` lines the folder is empty and the instance loads none, whatever
is beside the suite. A script names the ones its instance starts with in
`ext-plugin <name>` lines before its first case:

```text
ext-plugin docxy_ext_fixture

test the plugin's card
  call backstage {"action":"open"}
```

The runner copies each one, built beside the suite (`docxy_ext_fixture.dll`,
`libdocxy_ext_fixture.so`, `libdocxy_ext_fixture.dylib`: `suite/ext_fixture_plugin`,
which the suite's own `cargo build --release` builds), into that folder under
its built name; a missing one is an error before anything launches.
`ext-plugin.uit` and `ext-plugin-none.uit` are the cases; a terminal script
takes no `ext-plugin` line.

### Assertions

| Assertion | Reads |
|---|---|
| `border A1:C5 solid teal` | the pixels |
| `border A1 top dashed` | the pixels, one named edge (`top`, `right`, `bottom`, `left`) |
| `no border H20 teal` | the pixels: no such line on any edge |
| `<key> is [not] <value>` | one key of the app's state reply |
| `reply.<path> is [not] <value>` | a field from the last successful driving verb's reply; `open` clears it. A failure prints the whole reply under `reply:`, so a `pointer-click`'s press point (`x`, `y`) and `item` show beside the field. A value `{<verb>.<path>}` is that field of the verb's last reply in the case (cleared by `open`), e.g. `assert reply.active is {pointer-click.item}` after `call title-bar {}`; a verb that has not replied, or a field it lacks, is an error |
| `cell B2 is [not] <text>` | what that cell shows |
| `no fill preview` | `filling` and `fill_preview` together |
| `cells unchanged` | every cell of the last `snapshot` |

State keys, as the app reports them after every driving verb:

| Key | |
|---|---|
| `tab`, `title`, `dirty`, `status`, `sheet_tab` | the active tab |
| `caption`, `read_only`, `protected`, `repaired`, `final` | `final` is a document Word marked as final (#617), locked like Protected View until Edit Anyway and captioned `[Read-Only]`; the active tab's caption as the strip draws it (`book.xlsx [Read-Only]`, or `Report.doc [Compatibility Mode]` for a document imported from Word 97-2003 until Convert, #634) and its open mode; see [Open modes](#open-modes-and-protected-view) |
| `app_state` | the active tab's status-bar state: `Ready`; `Edit` (a Project cell editor or prompt, a sheet editor in Edit mode, or a dialog, the tab's or the app's, over a Ready tab); `Enter` (a sheet editor in Enter mode: typing starts one, F2 toggles it); `Busy` (a Project levelling pass is pending); `null` only on a placeholder tab |
| `dialog` | the top dialog's id (the app's own, #1027, else the active tab's), or `none`, on every surface; `dialog-click`'s reply carries the `dialog-read` object under this key instead |
| `tabs`, `ask_on_close` | open tab count and whether window close asks about unsaved changes |
| `windows`, `window` | how many windows the run has open, and the registry id the harness targets now (#587): every newly opened window becomes the selection (a ribbon New Window, Shift+F11 on a Project tab, or `window-new`), closing the selected window falls back to the most recently opened survivor, and `window-select` switches; a mouse click never moves it; a single-window run reads `1` and its own id |
| `autorecover_minutes` | minutes between AutoRecover writes while a tab is unsaved; `0` is off |
| `keep_drafts` | whether Don't Save keeps a workbook's last AutoRecover copy as a draft |
| `user_name`, `user_initials` | Settings' User name and Initials for new comments (#620); empty falls back to the OS account name and initials derived from it |
| `sheet_editing` | Settings' Sheet editing options (#672), by their `session.json` keys: `edit_fixed_decimal`, `edit_fixed_decimal_places`, `edit_move_after_enter`, `edit_move_direction` (`down`/`right`/`up`/`left`), `edit_in_cell`, `edit_autocomplete`, `edit_fill_handle`, `edit_flash_fill_auto`, `edit_formula_autocomplete` |
| `fx_expanded` | whether Ctrl+Shift+U has expanded the sheet formula bar |
| `menu` | the open menu's `{target}`, or null; `menu-read` has its items |
| `sheet`, `sel`, `anchor`, `range` | the sheet and its selection (`range` is the active area) |
| `areas` | every area of the selection as A1 ranges, the active one last (#670); one entry for a one-area selection |
| `fill_options`, `paste_options` | the Auto Fill Options (#668) or Paste Options (#669) button's current choice (`Auto Fill`, `Copy Cells`, …; `Paste`, `Values`, …), or `null` when no button shows |
| `office_clipboard` | how many items the Office Clipboard holds (#669) |
| `editing`, `edit` | whether a cell edit is open, and its text |
| `flash_preview` | Flash Fill's greyed preview after the second example is typed (#666, ENT-105): `{range, values}`, the cells it covers and the values Enter writes, or null. Any other key, an edit or a selection change (mouse and Tab included) drops it for good: moving back does not revive it. Ctrl+E and Data › Flash Fill fill without one; no pattern opens the `flash-fill` message dialog (`dialog-read`, OK closes it), and the Flash Fill Options menu is `menu-open "flash-fill"` while the last fill stands |
| `completions` | Formula AutoComplete's list under a formula being typed (#686): `{items: [labels], sel}` (`sel` the highlighted index), or null while none shows. Up/Down move `sel`, Tab inserts it, Esc closes the list and leaves the editor open; Alt+Down opens it on demand |
| `comment_edit` | the sheet comment editor's text (`null` when closed) |
| `comment_cell` | the cell the comment editor writes to (`null` when closed) |
| `comment` | the selected cell's note text (`null` when it has none) |
| `chart_sel`, `panel_chart`, `charts` | chart selection and the panel |
| `picture_sel` | the selected floating picture's index among the sheet's pictures in drawing order (#2228), or null |
| `sheet_scroll` | the row list's top item: how far the rows are scrolled, counted past the frozen rows and without the hidden ones (#2228) |
| `spill` | the sheet's text spills as the last frame drew them (#2240): each run of a text wider than its cell over its empty neighbours, from its first to its last column in sheet columns (`A1:E1`; a right-aligned source is the run's last cell), runs separated by spaces, row by row; null when no text runs on. A run reaching into both panes of a frozen split is listed once. It trails a driving verb by a frame, so settle with a `shot` before asserting it |
| `sel_row_px` | the active cell's row as the last frame laid it out: its height in whole px (#2240), so a case can pin that a row's height does not move (a text gives its row a line's height whether it spills or not); null for a frozen row or a row off screen. Settle with a `shot` first |
| `field`, `field_text` | the focused reference field, and its buffer |
| `filling`, `fill_preview`, `dragging` | the auto-fill and the sweep |
| `picking`, `range_preview`, `sel_hidden` | point mode |
| `find_open`, `find_query`, `replace_text` | the find bar (Ctrl+F) and its Find and Replace fields; Down moves to Replace |
| `format_cells_open` | the active tab's top dialog is the sheet's Format Cells (`format-cells`: Home › Cells › Format, Ctrl+1 or ⌘1, or the Home Font, Alignment and Number launchers, #1164, #1165); as a dialog it owns every key, Esc cancels and Return is OK (#1161). False on a non-sheet tab |
| `keytips_up` | the Alt / F10 KeyTips overlay is up, at either level |
| `ime_marked` | the input handler's marked text (a dead key's accent or an IME's provisional text, typed nowhere yet), or null (#1072) |
| `wm_char_owed` | the WM_CHAR characters the Windows input handler is still owed by typed, withheld and waiting keys (#1139, #1277) |
| `selected_task`, `tasks`, `bar_<id>`, `baseline_<id>` | Project: cell cursor's row (zero-based; equals `tasks` on the entry row below the last task), task count, and each task's drawn bar and baseline bar by displayed ID |
| `selected_row` | Project: the cell cursor's drawn row, **one-based** like `rows[].row` (a collapsed summary's hidden subtasks are not counted); the `rows` reply's `count + 1` on the entry row |
| `prompt`, `selected_name`, `exported` | Project: `none` or `<kind>:<buffer>` for the open prompt, selected task name (empty on the entry row), and `none` or the filename of the last successful Gantt export |
| `cell`, `cell_row`, `cell_edit` | Project: active column name, zero-based row index, and open cell editor buffer (`null` when closed) |
| `selection` | Project: the entry-table range selection's cell count, or `null` when none. Shift+arrows, a drag, Shift+click (`click-cell {"shift":true}`), an ID-cell click, Ctrl+A (whole table), Ctrl+Space (the cursor's column), Shift+Space (its row) or a heading's left press (its column) make one; `drag` sweeps it (#560, #1534) |
| `selected_columns`, `selected_rows` | Project (#1534): the column names (array, `["Duration"]`) and the one-based drawn rows (array, `[2,3]`; a collapsed summary's hidden subtasks are not counted) the range, else the cursor cell, covers; the rows' ID cells and the columns' headings are the tinted ones |
| `filled_cells`, `hot_headings`, `cursor_border` | Project (#1534): what the entry table draws as selected, from the same pure look the drawing uses. `filled_cells` is the array of cells filled with the selection colour as `"<row>:<column>"` (`"2:Duration"`, `"entry:Name"` on the entry row); a row selection lists all eight columns of its rows. `hot_headings` is the array of tinted heading names. `cursor_border` is the one cell with the 1 px outline, `"<row>:<column>"`. A cell click fills only that cell, never its row |
| `table_fits` | Project (#1534): `true` when the entry table's columns fit the pane (`table_w`) without horizontal scrolling, as the default columns do at the default window; `false` once the pane is narrowed |
| `cell_drag` | Project: `true` while a cell drag gesture is armed (between a press and its release). The window-level release clears it even where no element listener runs (over the split gutter, outside the window), which a real-pointer case pins |
| `undo_depth`, `redo_depth` | Project: number of available undo and redo steps |
| `table_w`, `gantt_w` | Project: entry-table pane and Gantt chart widths in px. Split-bar drags move them; `table_w + 6 + gantt_w + 16` is the window width |
| `timeline`, `timeline_start`, `timeline_finish` | Project: `shown`/`hidden`, and the Timeline's Start/Finish labels (`Mon 3/2/26`; the displayed span, leveled while leveling is on) |
| `timeline_view_start`, `timeline_view_finish` | Project: the first and last day the Gantt chart shows, which the Timeline's view box highlights, clamped to the Timeline's span (`Mon 3/2/26`) |
| `gantt_day_w`, `gantt_zoom` | Project (#1535): the chart's zoom in px per day (22 at the default Days level) and the level it is at (`Days`, `Weeks`, ...; `Custom (Weeks)` for a width no level has, such as a view-box drag or Entire Project). `gantt_w` does not change with it |
| `timeline_h` | Project (#1535): the Timeline pane's height in px: 84 by default, 60 to half the window once the grip under it is dragged. Window view state, never saved |
| `nonworking` | Project: Timeline's inclusive, merged shaded day runs as `[[first, last], ...]` in Project date form (`Wed 3/4/26`). Empty when each day is narrower than 2 px or the project calendar has no weekly working time. Reported even while the Timeline is hidden |
| `filler_rows` | Project: ruled empty rows visible below the last task, from the last drawn frame's `project-body` height (0 before the first layout). Unlike the other keys it trails a driving verb by a frame, so settle with a `shot` before asserting it |
| `gridlines`, `gridlines_set` | Project (#1575): the plan's gridlines set away from their default, in Project's list order, each `{line, type, color, interval, interval_type, interval_color}` (`gridlines.0.line is Gantt Rows`), and how many there are (0 on a plan with every line at its default) |
| `cell_styles` | Project (#1664): the plan's cell text styles, each `{uid, column, ...style}` with the style's set keys (`bold`, `strikethrough`, `pattern`, ...) (`cell_styles.0.pattern is solid`) |
| `row_categories` | Project (#1665): each shown task row's text style categories as `"<uid>:<cat>\|<cat>..."`, general first (`row_categories.0 is 1:All\|Critical Tasks`); blank rows left out; `Late Tasks` and `Placeholder Tasks` only when a loaded manifest opts them in; `[]` without a UI plugin |
| `ribbon_tab` | current kind-aware ribbon tab name (`Task`, `Resource`, `View`, `Home`, etc.; the contextual table tabs are `Table Design` and `Table Layout`, though the strip draws the second as plain "Layout", as Word does) |

Dotted keys traverse objects, and numeric components index arrays: `assert
sel.start is 1`, `assert reply.tabs.0.name is File`. A later driving verb
replaces the saved reply, and `open` clears it.

### Document tabs

`state()` and `call doc {}` report `text`, `textboxes`, `sel`, `anchor`,
`caret`, `cross_story`, `para`, `run`, `view`, `hf_edit`, `ruler`, `flow`, and `mail` from the active body
editor. `doc` returns only those document fields. `text` is the main story;
each paragraph contributes a final `\n`, including a table cell paragraph.
Tab is `\t`, and line/page/column breaks are `\u000B`/`\u000C`/`\u000E`.
A field that shows a result contributes one U+FFFC (it is edited as one unit);
its cached result text, like revision text, has no editor caret and
contributes no offset. An equation and an inline (not floating) picture
each contribute one U+FFFC too (#1242); a floating picture contributes none.
Text boxes appear in `textboxes` as separate stories.
`run.link` is the target of the hyperlink holding the caret's character (its
URL, else `#` and its bookmark; `null` outside a link, #1950).

`flow` is the view's horizontal scroll and its tables as last painted (#1895,
`docs/claude/docx-editing.md` "Web Layout fits tables to the view"):
`scroll_x` and `max_scroll_x` (logical px), `text_width` (Web Layout's text
column as last painted; `null` before it has drawn) and `tables`, one object
per top-level body table the last frame painted (Print Layout's too):
`block`, `width`, `left` / `right` (from the view's left), `fits_text` (at
most `text_width`, +1 px), `right_in_view` and `place` (#1922): where the
table sits across `text_column`, `left`, `center`, `right` or `other`
(within 2.5 px: Print Layout's band rect is 2 px narrower than the column
its blocks draw in), `null` with no column. `text_column` is that column,
`left` (from the view's left) and `width`: Web Layout's text column, else
Print Layout's first page's first band; `null` before either has drawn
(`docs/claude/suite-document.md` "Table placement by `w:jc`"). `pictures`
(#1926) is one object per body inline picture the last frame built, in
order, cells included (not headers and footers): `width`, `height` and the
clip `radius` (px, to 0.1), `shape` (`rect`, `ellipse`, `roundRect`, its
crop) and `round` (the radius is half the shorter side). A table is
fitted to the
width the frame before measured, so read it after a `shot`, which waits for
the frame after the change. The embedded view's `ext-doc-read` reports
`scroll_x`, `max_scroll_x`, `text_width` and `table_widths` the same way,
and `page_color` and `column_left` (#2003) too
(`docs/claude/suite-extensions.md`).

`table` is the caret's innermost table, or `null` outside one (#705):
`rows`, `columns` (grid columns), the caret's `row` and `cell`, the table's
`style` id, its style options as the `w:tblLook` hex mask (`look`, `04A0` by
default), the caret cell's `shading` (`RRGGBB`, `null` for none) and
`text_direction`, the cell-range selection as `range` `{top, bottom, left,
right}` (grid columns; `null` when the selection is not across cells), and
`cells`: per row, per cell, the cell's paragraphs as text, with a tab shown as
`⇥` so a script can name it (`assert table.cells.0.0.1 is b⇥c`). The table's
shape (#763): `spans`, per row, each cell's grid span; `vmerge`, per row, each
cell's vertical merge (`none`, `restart` or `continue`); and `heights`, each
row's set height (`w:trHeight`, twips) or `null`. Every field
describes that one table: a selection from an outer table's cell into a table
nested in another cell reports the nested table, with `range` `null` (the
range belongs to the outer table, which the table commands act on). `view`
carries `gridlines`, the Table Layout tab's View Gridlines, `display_mode`,
Display for Review (`all`, `simple`, `none` or `original`), and `draw`, the
table pen on in the tab (#763: `pen` for Draw Table, `eraser`, or `null`),
and `field_codes`, whether Alt+F9 shows the tab's field codes (#1241).

`mail` is the tab's mail merge (#628): `doc_type` (`Letters`, `E-mail
Messages`, `Envelopes`, `Labels`, `Directory`, or `null` for a Normal Word
Document), the attached list's `rows` and `columns`, the previewed `record`
(1-based), the `preview` and `highlight` toggles, `pending` (the data source
the document names but has not read), and `text`: the body as it shows, a
merge field as its value or placeholder, paragraphs joined by `¶` (`assert
mail.text is DearJane¶DearJohn`).

Insert > Table's hover grid is a menu item (`menu-read` reports it as
`{"table_grid": {"columns": 10, "rows": 8}}`) and is driven with `table-grid`,
through the handlers the drawn cells call: `{"cols": c, "rows": r}` moves the
pointer over that cell, `{}` moves it off the grid, and `{"cols": c, "rows": r,
"click": true}` inserts a c-column, r-row table and closes the menu. The reply is
`{header, state}`, where `header` reads `Insert Table` or `<c>x<r> Table`. It is
refused unless the Insert > Table menu is open (`ribbon-click
{"tab":"Insert","command":"table"}` opens it). `word-tables.uit` drives it.

Hovering a grid cell or a Table Styles tile draws a live preview (#764): the
document as the click would leave it, drawn in place of the real one, which
is not changed (no undo step, not dirty). `state.preview` is what the last
frame drew in place of the document, or null: `{"kind": "grid", "cols": c,
"rows": r, ...}` or `{"kind": "style", ...}`, with `tables` (the drawn
document's tables, nested ones too), `style` (the drawn caret table's style)
and `pages` (the pages drawn; null in Draft). A verb only marks the view
dirty, so settle a frame with `shot window` before reading it. A preview is
drawn only while it is current: no edit and no caret or selection move since
the hover, the grid's menu open on that cell or the gallery showing, and none
while a header or footer is being edited, in Protected View or a final
document, in Display for Review's No Markup or Original, or with a table pen
on.

`gallery-hover {"gallery": "tablestyles", "item": "<label>"}` moves the
pointer onto that Table Styles tile (the labels `ribbon-click
tablestyles:<label>` takes), and `{"gallery": "tablestyles"}` off the
gallery, through the handler the drawn tiles call. It is refused unless the
gallery shows: the Table Design tab current (`ribbon-layout {"tab": "Table
Design"}` shows it) with the group drawn in place, or its flyout open
(`ribbon-flyout {"action": "open", "group": "Table Styles"}`) in a narrow
window. The reply is `{state}`.

`table-draw {"from": [x, y], "to": [x, y]}` is a table pen gesture (#763): a
press at `from`, a drag to `to` and the release, through the handlers a mouse
gesture runs, with Draw Table or the Eraser on (Insert > Table > Draw Table,
or the Table Layout tab's `draw-table` and `eraser`). With `"in": "page"` (the
default), the points are px from the top-left of page `page`'s text area
(1-based, default 1; in Draft, the text column from the top of the view).
With `"in": "table"` they are px from the top-left of the caret's innermost
table as the frame on screen drew it, or with `"frac": true`, fractions of
its width and height. The pens read the geometry a frame drew with the pen
on, so settle one (`shot window`) after turning a pen on and after each edit.
A rectangle off every table draws a one-cell table after the paragraph it
starts on (or the last one above it on its page; above a page's first
paragraph, before that one), never inside a paragraph or on an earlier page,
and a paragraph always follows the table; a drag inside a table draws a vertical
line, a line across a row or one on a row boundary; the eraser takes the line
nearest the press. The reply is `{status, state}`; a refused gesture (the
outer border, cells that do not line up) is an error with the reason, and a
click that draws nothing replies with an empty `status`. A press the pen does
not take is an error too: `no table pen is on`, `the press is not on the
page`, `a menu, popup or dialog covers the page`, or, with a header or footer
open, `the press is outside the open header/footer` (the pen draws into the
open header or footer only from inside its area). `word-tables-draw.uit` drives it.

`ruler` reports the last painted ruler geometry in logical pixels rounded to
0.1: `first_offset`, `left_offset`, and `right_offset` are marker distances from
the text column edges; `column_inset` is the Draft column's inset from the
viewport; `text_inset`, `vtop_inset`, and `vbottom_inset` are the Print text box's
distances from the page edges. `tracked_page` is the zero-based page index and
`frame` is the frame counter. The object is `null` when the ruler is hidden or
has not painted. Draft reports `text_inset`, both vertical insets, and
`tracked_page` as `null`; Print reports `column_inset` as `null`. `tabs` lists
the tab stops the ruler draws for the caret paragraph of the surface being
typed into (the open header or footer, else the body), as `{pos, align}` in
twips; a paragraph with none of its own shows its style's (#641). Geometry
trails a driving verb by a frame, so settle with `shot window` before asserting
it, as with `filler_rows`.

Offsets count Unicode scalar values, as the editor does. Word counts UTF-16
code units, so offsets after an astral character need conversion for external
comparison. Table row and cell boundaries add no extra marks in this model.
The final paragraph mark is present in `text`, but the offset after it is not
addressable.

`anchor` and `caret` are `{story, offset}`. A story is `main` or
`textbox:<host path>`. On a document tab, `sel` is `{story,start,end}` with
ordered numeric ends when both endpoints are in one story. If a selection
crosses stories, `sel` is `null`, `cross_story` is true, and the two endpoints
still report their stories and offsets. On a sheet, `sel` remains its A1 cell
reference string. `hf_edit` indicates that keys currently reach a header or
footer editor; `selection-set` refuses while it is open.

| Call | Effect |
|---|---|
| `selection-set {"start":5,"end":1}` | set main-story anchor and caret through `Editor`; backward selections keep the larger anchor; an empty range leaves a collapsed caret, the state a click leaves; both offsets are validated before either changes |
| `doc-click {"offset":12}` | press and release on the main story's text at a `selection-set` offset, through the handler a word's mouse-down calls (`begin_select`), a drag to the main-story offset `"drag-to"` when given (`extend_select`), then the release (`end_select`), which ends the drag state but pops no mini toolbar and ends no highlighter drag; `"shift":true` extends the selection. A plain click (no Shift, no drag that moves the caret) inside a content control still showing its placeholder (`w:showingPlcHdr`, inline, block or cell-level) selects the whole placeholder, so typing replaces it (#1102); elsewhere it leaves a collapsed selection at the offset. Refused while a header or footer is being edited |
| `ribbon-read {}` | list File, ribbon tabs and the contextual tabs — Header & Footer while a header or footer is being edited, Table while the caret is in a table, Gantt Chart Format while a Project's Gantt shows — with groups, commands, galleries and Quick Access Toolbar. Every kind's last ribbon tab is Help (#1021); only the contextual tabs come after it. Each group carries its `state` at the window's width now (`full`, `icon-only` or `collapsed`, #1020), every tab fitted as if it were shown under the active ribbon's policy (#1608: a Project tab never reports `icon-only`, and its states are `ribbon-layout`'s). The Header from Top and Footer from Bottom boxes carry the `value` they show (`0.5"`). Each `qat` item carries `enabled` and `menu` (a split button with a drop-down). On a document tab `qat-undo` has `menu: true`, and `qat-redo` reads `Redo` (tip `Redo (Ctrl+Y)`) while there is something to redo, else `Repeat` (#618): tip `Repeat (Ctrl+Y)` when Ctrl+Y / F4 would repeat the last action, or `Can't Repeat` with `enabled: false`. On a sheet tab (#1149) both have `menu: true` and their tips name the step, as Excel's do: `qat-undo` reads `Undo Typing 'abc' in A1 (Ctrl+Z)` (`Can't Undo (Ctrl+Z)`, `enabled: false`, with nothing to undo), and `qat-redo` reads `Redo Fill (Ctrl+Y)` while there is something to redo, `Repeat Bold (Ctrl+Y)` (label `Repeat`) when Ctrl+Y / F4 would repeat the last format, else `Can't Redo (Ctrl+Y)` with `enabled: false` (always so in the cell editor). Under a bar that takes the keys (the sheet-tab rename, comment, conditional-format and row-height bars, Find) both read `Can't Undo (Ctrl+Z)` / `Can't Redo (Ctrl+Y)` with `enabled: false`, as Ctrl+Z and Ctrl+Y never reach the history there. A Project tab's read plain `Undo (Ctrl+Z)` and `Redo (Ctrl+Y)` |
| `ribbon-click {"tab":"Home","command":"Bold"}` | resolve a command on a valid tab, contextual tabs included, by id, else by unique label, else by unique screentip title, and invoke the same action handler as its button. A command of a group the window has collapsed is clicked in the group's flyout, opened first (#1020), so a script works at any width; the command closes the flyout unless it is one of the group's small buttons or check boxes and it flips that button's on state: on a document or Project, a row button, column command or toggle whose checked state the command changes (Bold, Center, Header Row, Ruler); on a sheet, Bold, Italic, Borders, the alignments and the check boxes. A button that opens a picker or a dialog (Font colour, Fill Color, Sort) changes no state and closes it |
| `ribbon-flyout {}` | the open flyout of a collapsed ribbon group (#1020): `{open, group, overflow, inside}`, `inside` saying the flyout the last frame drew lies within the window's width (`null` before it is drawn); a group wider than the window wraps its controls, and a gallery its tiles, to fit. `{"action":"open","group":"Font"}` opens a collapsed group's flyout as a click on its button does (refused for a group drawn in place); `{"action":"open","overflow":true}` the overflow chevron's list; `{"action":"close"}` closes it. Any verb that closes a menu closes it too |
| `ribbon-layout {}` (or `{"tab":"Data"}`) | where each group of the shown ribbon tab drew its content, from the last frame (#1018): per group `title`, `bounds`, `content_bounds` (the union of its button columns and row stacks, `null` for a group of lone large buttons), `clipped_v` (content taller than the group body: it runs past the title row or out of the group) and `clipped_h` (content wider than the group, or the group past the ribbon's left or right edge, off screen); `state` (`full`, `icon-only` or `collapsed`, the fit at the window's width, #1020; Project's ribbon never says `icon-only`: its groups collapse whole, lowest priority first, #1608), `in_overflow` (a collapsed group listed in the overflow chevron instead of drawn: `bounds` is `null`), `estimate` (the width the fit assumed) and `estimate_ok` (the drawn width within 6 px of it); plus `any_clipped` (either), `any_clipped_v`, `any_clipped_h` and `estimates_ok` (every group's). A frame drawn before a resize is not the fit's layout and answers `settled: false` too. Works on document, Project and sheet tabs. With `tab` it shows that tab first; any call whose last frame is not the shown tab's (a tab was just switched, by `tab` or by another verb) answers `settled: false` with no groups, because the groups are drawn a frame later: take a `shot window`, then ask again. A contextual tab that is not active (Table outside a table), Protected View and a final document (no ribbon body is drawn) are refused; `tab` is refused under a dialog, the plain read is not. Like `title-bar` it reads probes, so settle with a `shot` after any verb that changes the ribbon. A debug build also prints a warning once per clipped group |
| `status-read {}` | read the tab's status line as an ordered `items` array of `{id, text}`: `state` (Ready/Enter/Edit/Busy; absent on a placeholder), on a Project tab `new-tasks` (`⚙/📌 New Tasks: …`), then `message`, and on a document tab `stats` (`N pages · M words`). The chips for Track Changes / Display for Review and a sheet's Fixed Decimal are not reported |
| `backstage {"action":"open"}` | enter File; `read` reports its open state (`open`), whether the New page is up (`new`), the rail items (`Info` only while the active tab is a document; an extension tab's own pages in place, #1923), `ext_items` (those pages' `id`, `label`, `group`, `icon`), `ext_page` (the extension page shown, or null) and the New page's `cards` (`id`, `name`, `sub`); `close` returns to the tab; with no tab it shows File's default page (Recent, Settings) and stays in File |
| `new-card {"card":"new-xls-card"}` | click a card of the New page (refused unless it is up): adds that kind of tab and leaves File, as the real click does (#806). Replies like `state` |
| `app-info {}` | the build this suite is (#1023): `{version, commit, short_commit, commit_len, commit_hex, branch, commit_date, dirty, last_pr, last_pr_title, issue, ahead, built_at, profile, target, host, kind, manual, summary, plugins, manuals, integration}`; `kind` is `release`, `ci` or `local`, `manual` is `kind == local \|\| dirty`. `plugins` (#1532) is `{loaded:[{file, formats, ui, built_against}], ui:[{file, commands}], skipped:[{file, reason}]}`: the `yppx_*` libraries this instance loaded (`ui` when one contributes user interface; those again under `ui` with the command ids their manifests name) and the ones it refused, with the reason (a version target for another host version among them). `manuals` (#1857) is `{word, excel, project}`, each `{revision, short, source}` (`revision` and `short` null without a REVISION, `short` a commit cut to 7; `source` `built-in` or `installed`) or null when the editor has no manual: the manual Help shows, so a harness instance sees only its sandbox's. `integration` (#2317) is the integration plugin's state: `{status: "not configured"}`, `{status: "refused", file, reason}`, `{status: "stopped", file, reason}`, or `{status: "loaded", file, version, organization, desktop}`, where `organization` and `desktop` are each `{id, name}` (either null when the plugin does not say) or null (a harness instance loads no plugin, so it reads `not configured`). Served by normal Project control too |
| `account {"action":"open"}` | File > Account while the backstage is open (#1023): `open` is the rail item's handler, `about` the page's About docxy suite button (refused unless the Account page is shown; Help › About docxy suite opens the same dialog from any tab, #1021), `read` only reports. The About dialog is an ordinary dialog (`dialog-read`, `dialog-click {"button":"Copy"}` copies the build text to the private clipboard and leaves it open, `Close` or Escape closes it); its controls are the build's rows, headed by a `manual` row on a manual build, then the `word manual`, `excel manual` and `project manual` rows (#1857; read their values through `app-info`'s `manuals`, as the optional `issue` row shifts their indices). Replies `{open, line, manual, badge}`; `badge` is whether the "Manual build" badge was drawn in the last frame (its own probe), so read it after a settled frame (`shot window`), not in the same call that opened the page |
| `last-url {}` | the page Help › Feedback or Contact Support last opened, or the `help` URL a UI plugin dialog's Help opened (#1609; `has_commit` and `has_host` are false for one) (#1021): `{url, page, has_commit, has_host}`, `url` and `page` `null` before either was pressed. A harness run records the URL instead of starting a browser; `page` is the URL before `?` (`https://github.com/yeroo/docxy/issues/new`), `has_commit` whether the decoded body names this build's commit, `has_host` whether it names the build host (it never should) |
| `convert {}` | File > Info > Convert on the active tab (#634), the same handler as the page's button: an imported Word 97-2003 document leaves Compatibility Mode (`compatibilityMode` 15 on the next save), its caption drops ` [Compatibility Mode]` and it is dirty. Answers `{status, caption, dirty}`; refused, with the tab's status line saying why, on a tab that is not in Compatibility Mode or not a document |
| `inspect {}` | File > Info > Inspect Document on the active document tab (refused for any other tab): `{comments:{found,count}, revisions:{found,count}, hidden:{found,count,unremovable}, properties:{found}}`; hidden's `count` includes the `unremovable` runs inside tracked moves, fields, a group shape's other text boxes or other preserved XML (`w:customXml`, unmodeled blocks), which Remove All leaves in place. With `"remove":"comments"` (or `revisions`, `hidden`, `properties`) it runs that category's Remove All, the same handler as the page's button, and adds the `status` line it left; revisions are accepted. A category not found changes nothing but the tab's status line, which says `<Category>: nothing to remove`; the Info page shows the last Remove All's line under its rows |
| `theme-set {"theme":"dark"}` | set the window theme as the View ribbon's Theme button does (#1473; the title bar has no theme button) (`light`, `dark` or `auto`); replies `{theme, resolved, applied}`, `applied` this window's applied theme (`dark`, `light` or `none`), set by the call itself, not by the next frame (#2095) |
| `appearance-set {"appearance":"dark"}` | play the OS's Light/Dark switch (#1075) through the same handler gpui's window appearance observer calls: `light` or `dark`. Auto follows it at once; Light and Dark ignore it. Replies `{appearance, theme, resolved, applied}`, `applied` the theme the window now draws |
| `title-bar {}` | read the measured title content, active chip, tab strip and drag space; reports tab count, active/first/visible indices, layout mode, `overflow`, `controls_clear`, `active_visible`, `active_dirty_visible` (the active tab is dirty and its bullet lies inside the chip), `drag_reaches_end` (the drag space ends where the content does: nothing right of it), `drag_w`, `drag_ok`, and logical-pixel right edges. `caption_left` comes from a separate probe of Root's inner box minus the pinned caption-control width (102 px on Windows/Linux, zero on macOS) |
| `title-tab {"action":"prev"}` | use the previous/next overflow arrow's tab-selection handler; `more` toggles the dropdown only while its button is shown (overflow or more-only), and `pick` with an `index` selects a tab after `more` has opened the list |
| `tab-list {}` | read every open tab in strip order: `{active, window_title, os_title, tabs:[{index, title, kind, path, dirty, imported, caption, read_only, protected, final, repaired}]}`. `kind` is `docx`, `xlsx`, `project` or `mail`; `path` is `null` for a tab never saved; `imported` is true for a Project read from `.mpp` and for a document whose file is a Word 97-2003 binary it was imported from (#634; a `.doc`, or one renamed), until a save rebinds the tab to the file it wrote. `window_title` is the OS title string for the active tab — `<stem>  -  docxy`, the stem without its extension, or the bare `docxy` when no tab is open (#588) — from `doc_name::window_title`, what render hands to `set_window_title` (compare `os_title`). `title_label` is the word the title bar draws instead, naming the active tab's type (#1473): `doc`, `sheet`, `project` or `mail` (`doc` with no tab); `accent` is that tab's accent as `#rrggbb` on the theme it resolves to, and `drawn_accent` the accent this window's last render set, so a render that stops following the tab shows (settle a frame first). `os_title` is the string the window last handed to `set_window_title` (#1143), or null before the first render. Render updates it, so settle a frame (e.g. `shot window`) before reading it after a change |
| `window-list {}` | read the run's windows (#587): `{count, windows:[{id, tabs, title, selected, width, height}]}`, in creation order. `title` is the window's active tab's title; `selected` marks the window verbs target now |
| `window-new {tab?}` | the View › Window › New Window command: open a new window and move the tab named by `tab` (absent: the active tab) to it; a one-tab source opens the new window on a blank document instead. Refused, naming the reason, for an out-of-range `tab`, the window's only tab, or a tab under a dialog. The new window becomes the selected one; the reply is the state with the new `window` id |
| `window-select {window}` | switch the harness to the window with this registry id; every verb after this acts on that window, and reads like `tab-list` and `state` describe it. EVERY newly opened window becomes the selection — a ribbon New Window, Shift+F11 on a Project tab, or `window-new` — and closing the selected window falls back to the most recently opened survivor. Clicking a window with the mouse never moves the selection. The rich document clip, the grid clip and the Office Clipboard are per window: a paste into another window pastes the clipboard's RTF, else its plain text, like a paste from another application (a harness run shares the private clipboard, text and RTF, run-wide) |
| `window-arrange {}` | the View › Window › Arrange All command: resize every window to an equal vertical strip of the calling window's display, left to right in creation order, and reply `{arranged:N}`. gpui at the suite's pinned revision has no cross-platform way to MOVE a window, so positions stay: Arrange All resizes, it does not tile |
| `tab-select {"tab":"schedule"}` | make a tab active as clicking its chip does, and reply with the state. `tab` is an index or a case-insensitive title/path substring over **all** tabs, the rule the `proj.*` verbs use; a miss (`no tab matches 'x'`), an ambiguous match (`several tabs match 'x' (2, 3)`) and an index past the end (`no tab at index 9`) are refused. The Backstage stays as it was, as it does for a chip click |
| `pointer-click {"region":"tab-chip:1"}` | dispatch a real hover-press-release at the region's centre through gpui's own hit testing (or `{"at":"fill-handle"}`: the active selection's handle point; or `{"at":"user-name-row"}`: Backstage's User name... row, #1027; or `{"at":"theme-row"}`: its Settings Theme row, #1473; or `{"at":"custom-lists-row"}`: its Edit Custom Lists… row, #1029; or `{"at":"sheet-replace-button"}` / `{"at":"sheet-replace-all-button"}`: the sheet Find bar's Replace and All buttons, which Alt+R and Alt+A also press, #1200; or `{"at":"doc-replace-button"}` / `{"at":"doc-replace-all-button"}`: the document Find bar's, #1201); replies `{x, y, item}` where `item` is the more-tabs list index under the point, or -1 off the list. `"button":"right"` (#1207) presses the right button instead, on the `region` form only (`"left"` is the default; any other value, or a right-click on another form, is refused): `{"region":"bar:3","button":"right"}` right-clicks task ID 3's Gantt bar, `{"region":"cell:C2","button":"right"}` a Project table cell, `{"region":"project-heading:Duration","button":"right"}` an entry-table heading (#1208). `"double": true` (left button) is a double-click, e.g. on `project-heading-edge:Duration` for Best Fit (#1533). `project-heading-arrow:<Name>` is a heading's AutoFilter arrow (it opens the `project-filter-menu` dialog) and `project-heading-edge:<Name>` its right-edge resize zone, which `pointer-drag` with an `offset` resizes (#1533). Refuses under a dialog, except the dialog forms, which reply `{x, y}`: `{"dialog-field":"user-name","x":N}` (#1027) clicks the open dialog's text field `N` pixels in from its left edge (its middle without `x`), and `"y":M` (#1609) `M` pixels down from its top (without `y`, mid-height of the box as drawn): a `multiline`'s field probe scrolls with its lines, so `M` counts from the first line and reaches a line of a scrolled box; `{"dialog-tab":"Margins"}`, `{"dialog-button":"Options..."}` and `{"dialog-control":"equal"}` (#1029) click the middle of a tab, a button (by its label as drawn, `&` optional) or a whole control row (a checkbox, a dropdown). `{"input":"formula-bar"}` (#1029) is for the inputs outside the dialogs (`suite/docxy/src/inputs.rs`) and replies `{x, y, clicks}`: the sheet's (#1200) are pressed where they are drawn (`formula-bar`, `name-box`, `sheet-find` and `sheet-replace` with the Find bar open, `sheet-font` and `sheet-font-size` on the Home tab), and `cell-editor` is a double-click on the active cell, which opens its editor as it does for a person (refused while an entry is already open: a click on its cell would commit it); the document's (#1201) are pressed where they are drawn too (`doc-find` and `doc-replace` with the Find bar open, `doc-font` and `doc-font-size` on the Home tab, `comment-editor` while a new comment is being typed), refused while the active tab is not a document; a Find bar field of either surface (`doc-find`, `doc-replace`, `sheet-find`, `sheet-replace`) takes `"x":N` (#2116), a press `N` pixels in from the left edge of its text (of its placeholder when empty), mid-height, where a press on the text puts the caret on the nearest character boundary (without `x`, the field's centre; past the text, the caret goes to the end); `sheet-tab-rename` (#1202) double-clicks the active sheet tab's name, which opens its rename (refused while one is open); Project's (#1203), refused while the active tab is not a Project plan: `project-cell` double-clicks the cursor's cell, resolved and clipped to the table's viewport as `click C<n>` is, which opens its editor (refused while a cell edit is open, where a click commits it, or while a prompt is open, where no cell opens). Task > Information... is the Task Information dialog (#1368), not an input; refused under a dialog. `info-title`, `info-tags` and `info-author` (#1364) are File > Info's Properties fields, pressed where they are drawn with File > Info up on a document (`field-read` reads the value while unfocused too); `save-as-name` answers that it is the OS's file dialog, which the harness cannot reach; and a terminal editor's input (`docxy-find`, `xlsxy-prompt`, …, #1204) names the `terminal-<app>-inputs-typing.uit` case that types into it in a pseudo-terminal. A press reaches an open menu's own item or backdrop, so it does not pre-close menus |
| `field-read {"dialog-field":"top"}` | one field of the open dialog as it is edited and drawn (#1029), on any of its tabs: `{name, kind, value, focused, caret, selection, index, items, tab, on_page, enabled, visible}`. `caret` (a character index) and `selection` (`[from, to]`) come from the state the overlay draws the field from, and are `null` unless the field has the focus; `index` is a dropdown's, radio group's or list's chosen item and `items` how many it has. `{"input":"formula-bar"}` (#1200) reads a sheet input of `inputs.rs` instead (exactly one of the two): `{input, value, focused, caret, selection}`, in characters. The formula bar and the in-cell editor are one entry, so both are `focused` while a cell is edited (nothing records which one it began in), and `selection` is an AutoComplete proposal's suffix, or `[0, len]` while the whole entry is selected (Ctrl+A, or a revert in Enter mode; #1340); idle, the bar's `value` is what it draws (a formula with its `=`, else the cell's text) and the editor's `null`. The sheet Find bar's fields keep a caret and, after Ctrl+A, a `[0, len]` selection (#1342). The Name Box keeps a caret and, after a click or Ctrl+A, a `[0, len]` selection (#1343); the Font boxes keep a caret and, after a click or Ctrl+A, a `[0, len]` selection (#1344), and unfocused read the active cell's font and size. A document input (#1201) reads the same way, only while a document is active: the Find bar's fields (shared with the sheet's text, but not its caret) keep a caret and, after Ctrl+A, a `[0, len]` selection (#1342, #1360), and so does the comment editor (#1362); the Font boxes keep a caret and, after a click or Ctrl+A, a `[0, len]` selection (#1361), reading the caret run's font and size while unfocused. `sheet-tab-rename` (#1202) opens with the whole name selected and keeps a caret and, after that or Ctrl+A, a `[0, len]` selection (#1365); closed, its `value` is the active sheet's name. A Project input (#1203) reads only while a Project plan is active: an open `project-cell` reads its buffer with the caret in characters (the editor keeps bytes) and, after Ctrl+A, a `[0, len]` selection (#1369), else `null`; idle, its `value` is the text the cursor's cell would open with (`null` on the entry row). |
| `dialog-catalog-check {}` | hold the open dialog's editable controls (text, number, date, duration, checkbox, radio, dropdown, check list) on every tab, as name, kind and tab in order, to its entry in `suite/docxy/src/dialog/catalog/entries.rs` (#1029). Replies `{id, key, fields}`; a difference is the error, listing both |
| `fill-handle-into {"probe":"tab-more-item:*","except":["tab-more-item:23"],"inset":4,"within":"A1:T30"}` | select a cell of `within` whose fill-handle point (its bottom-right corner, where `pointer-click {"at":"fill-handle"}` presses) lies inside a probe's drawn bounds inset by `inset` logical pixels on every edge, edges included (#1149). `probe` names one probe, or ends in `*` for every drawn probe it starts, less those in `except`; of several fits, the one nearest its probe's centre. A wildcard lets a case aim at whichever more-tabs item a row line crosses: items and rows differ in height, so one item's inset band can miss every row line. Only cells fully on screen count, and `within` caps the search at 4000 cells, so a case can `snapshot` them all. The selection is set as a click's would be, without a click: an open list stays open and the grid does not scroll. It draws first, like the pointer verbs. Replies `{cell, x, y, probe, item}`, `item` being the more-tabs item under the point as `pointer-click` reports it. With no fit it is refused, giving the probe's bounds raw and inset (a wildcard's: the item nearest a handle) and the nearest cell's handle point and distance |
| `pointer-drag {"from":"tab-chip:0","to":"tab-chip:2","offset":[6,0]}` | dispatch a real press, 9 pressed moves and a release from the `from` region's centre to the `to` region's centre — plus the optional logical-pixel `offset` on the target. The ninth pressed move lands at the destination, so the drag's handlers see the final cell before the release. gpui arms a drag once a pressed move lands more than 2px from the press, so a from→to distance (including `offset`) of 2px or less acts as a click; longer drags (chip reorder) happen exactly as by pointer. Replies `{from:[x,y], to:[x,y]}` |
| `pointer-move {"to":"cell:C2"}` | dispatch a real hover (a move with no button held) at the region's centre through gpui's hit testing, as between gestures. Replies `{to:[x,y]}` |
| `pointer-leave {}` | dispatch a `MouseExited`, as when the pointer crosses the window's edge (#1869): gpui keeps the last position, and F1 then finds no ribbon command under it. Replies `{}` |
| `pointer-wheel {"region":"backstage-content","dy":-600}` | dispatch a real mouse move and wheel notch at the region's centre through gpui's hit testing (#1028); a negative `dy` (logical pixels) scrolls the content down. Replies `{x, y, dy}`. `"ctrl":true` holds Ctrl for the notch (Ctrl+wheel zooms the Project chart, #1535; a positive `dy` is wheel up). `"shift":true` makes the notch horizontal, `point(dy, 0)` with Shift held, as the X11 and Wayland clients deliver a shifted wheel (#1895; a negative `dy` scrolls the content right; `docs/claude/docx-editing.md`). Refuses under a dialog; does not pre-close menus |
| `backstage-layout {}` | read the File screen's scroll state (refused while it is closed): `page` (`open`, `new`, `info`, `account`, `export`, or `ext` while an extension tab's own File page shows, #1923), `ext_page` (that page's id, or null), the content pane's `viewport_h`, `content_h`, `scroll_y`, `scrollable`, `at_top`, `scrolled`, `last_item_visible` (true when the page fits or has been scrolled to its end), and the rail's `rail_viewport_h`, `rail_content_h`, `rail_scrollable`, `rail_last_item_visible` (while an extension page shows, the pane's fields are as the suite's page last drew them: that page scrolls itself). Settle with `shot window` first; regions `backstage-content` and `backstage-rail` name the two columns |
| `backstage-page {"page":"new"}` | switch the File screen's page: `new`, `info` (a document tab only), `export` (a document tab: Change File Type, #635; a PDF tab: its own Export page, pages as PNG pictures or as a PDF, #2258; refused elsewhere with `the Export page is for a document or PDF tab`) and `account` call the rail's handler; `close` presses the rail's Close item (with no tab it does nothing, #806); `open` (the default page) is a setup shortcut with no rail counterpart (the user closes and reopens File; the rail's Open… opens a file picker). Every page starts scrolled to the top. Replies like `backstage-layout`, whose sizes come from the last drawn frame: `shot window` before reading them |
| `recent-files {}` | read the recent files (#1194), newest first, from `<DOCXY_CONFIG_DIR>/docxy/recent.json` as it is now: `{files:[{index, path, name, kind, exists}], message}`, where `message` is what the Recent list shows under its heading (a missing file's row was clicked) or null; reopening the File screen clears it. A path is stored absolute and canonical, compared as text (ignoring case on Windows). `kind` is the tab the file opens as (`docx`, `xlsx`, `project`). A file is recorded when an open leaves a tab bound to it (not a failed load, a template, a restored session or a kept draft) and when a save moves a tab to a new file (Save As, a first save), including `proj.open` and `proj.save {path}`. At most 25 files; one file appears once however it was spelled. Every case in a run shares the store, so assert by position and `name`, not by count |
| `recent-open {"index":0}` | the click on the File screen's Open › Recent row `index`, counted in the store as `recent-files` reads it (refused while the File screen is closed or under a dialog; `no recent file i` past the end). A file that exists opens as Open does (a dirty open tab asks first) and the File screen closes; one that no longer exists leaves the list, the Recent list says `"<name>" could not be found, so it was removed from the recent list` (read it as `recent-files`'s `message`; it shows with no tab open too), nothing opens and the File screen stays. Replies with `state` |
| `proj.new {}` | make a blank Project and activate it, as Backstage › New › Project does; replies with `proj.path` for it (`tab`, `path: null`, `name: Project<N>` — the run's next blank-plan number, also the tab title — 0 `tasks`, `imported`, the cell state). It takes no `tab` and no `name`: the plan is the app's, so name it by saving it (`proj.save {"path":…}`). The Project control server accepts it too |
| `window-size {"w":600,"h":700}` | resize the harness window in logical pixels; accepts width 300..4096 and height 200..4096 |
| `window-zoom {}` | call GPUI's zoom action; on Windows it maximizes, while the native caption Max button uses the OS control area. Use a fresh harness window for restored geometry on Windows |

`ribbon-read` and `ribbon-click` work on document, Project and sheet tabs. Each
command's `enabled` is the predicate its button draws with (every document and
Project ribbon command is enabled today except
the Design tab's Page Borders on a Markdown tab,
which keeps no section properties; sheet placeholders, drawn but doing nothing
yet, report `enabled: false`, see below), and a command inside a split button's or a
drop-down's menu carries `menu`, its button's id (Set Baseline's `Set Baseline...` and `Clear
Baseline...` read `menu: "pr-baseline"`). Each command carries a `label` and a
screentip `tip.title`; on the Project ribbon they are Microsoft Project 2024's,
and they differ for icon-only commands (Indent is `Indent Task`, Link Tasks is
`Link the Selected Tasks`), so `ribbon-click` finds a command by either name.
The Project ribbon holds only Project's commands. Its Report tab has one
group, View Reports, whose four drop-downs (Dashboards, Resources, Costs, In
Progress) list their reports as items with `menu` naming the drop-down (#1123).
Extend Selection mode, native prompts,
and backstage pages are not represented by these verbs.

On a sheet tab the reply lists File, Home, Insert, Page Layout, Formulas, Data,
Review, View and Help from
`sheet_ribbon::SHEET_RIBBON`, the table the sheet ribbon is drawn from, so a
button cannot be drawn without being listed. Ids are kebab-case and unique
across the sheet ribbon (`bold`, `sort-a-z`, `freeze-panes`); icon and glyph
buttons carry Excel's names (`Top Align`, `Increase Decimal`, `Accounting
Number Format`), and `tip.title` is the label (sheet buttons have no
screentips or KeyTips). `checked` is the pressed state Bold, Italic, Borders
and the three aligns draw for the selection, or the sheet's own state for a
check box or a drop-down item (Print Gridlines, Print Headings, the page's
orientation, size and margins, Filter while the sheet has AutoFilter buttons). The Number
Format combo (`number-format`) carries the `value` it shows (`General`, `Percentage`,
`Date`, … or `Custom`, #1140); `sheet-numfmt-box.uit` covers it. A toggle reads its current label
(`Unfreeze Panes`, `Unprotect Sheet`) and resolves by it. Placeholder buttons
that do nothing yet (Format Painter, Underline, Cell Styles, Spelling, …) are
`enabled: false`, and `ribbon-click` refuses them (`'Spelling' is not
implemented`) instead of replying green over a no-op. `ribbon-click` resolves
by id, else label, else the drawn text (`Σ AutoSum`), selects the tab and runs
the button's own `run_sheet_act` (a drop-down button opens its menu; a menu item
is clicked through the menu, see below). Buttons that open a bar (Conditional
Formatting, …) leave it open for `type` and `key enter`, as a click
does. Home's Paste is a split button, and Fill, Clear and Find & Select open
menus (#707): `menu-open {"ribbon": [tab, group, command]}` opens them, and a
`ribbon-click` of Fill, Clear or Find & Select opens its menu as the click
does. Home > Editing's Sort & Filter is a drop-down (#1018): `menu-open
{"target":{"ribbon":["Home","Editing","Sort & Filter"]}}` opens it (a button
with no menu is refused: `sheet command 'Bold' opens no menu`) and
`menu-click` picks an item. Its items are listed after the button in
`ribbon-read` and `ribbon-click` takes their ids (`sort-a-z`, `custom-sort`,
`filter`, `home-clear-filter`, `home-reapply-filter`) or labels, opening the menu
and clicking the item through `menu_activate`. A name that is both a ribbon
button and a menu item (`Clear`) resolves to the button, which opens the Clear
menu. `sheet-ribbon.uit` and `ribbon-fit.uit` cover these.

Levelling (Level, Level All, Clear Leveling, Ctrl+Shift+L) is asked for, not
run, so the Project status bar can draw `Busy`; render schedules the pass for
the frame after. Every harness verb first runs a pass still pending, so the
verb that asked for it replies `app_state: "Busy"` and every later verb, and
every plain `assert <key>`, sees `Ready` and the levelled plan. Assert Busy
with `assert reply.app_state is Busy` on that verb's own reply.

Close a dirty tab with `call close-tab {"answer":"save"}` (`discard` and
`cancel` are the other answers). Without an answer a dirty close opens the
in-app close prompt (#629), as Ctrl+W, File > Close and the tab's X do:
`dialog is save-on-close`, driven with `dialog-read`, `dialog-set` and
`dialog-click`. A document's prompt is Word's `Save your changes to this
file?` with `file-name`, `extension` (a label) and `location`, and the buttons
Save, Don't Save, Cancel and More options... (refused under the harness, like
every native dialog); its Save writes `<location>/<file-name><extension>`, or
the tab's own file in place when that is what they name and the tab saves in
place (`extension` is then the file's own, whatever it is), and refuses an
existing other file. A tab whose Save is Save As (opened read-only, repaired
or converted) proposes `<name> (copy)` beside its file and refuses its own
file's name. Under the harness the only location offered after the tab's own folder
is the sandbox. A workbook or a Project asks `Save changes to <title> before
closing?`. A PDF tab (#2255) asks the same plain question as
`dialog is pdf-save-on-close`, whose Save writes its form values in place.
Its worker writes the file, so with `{"answer":"save"}` the verb replies
before the file is written, and the tab closes once the save is over: a case
waits with `pdf-read {"until_idle":true}`. With `ask-on-close` off,
`close-window` stops for a PDF tab with values not saved (hot exit cannot
keep them) and opens that tab's close prompt. A tab with another dialog open is not closed: it comes to the
front with `Close the open dialog first`.
An optional `index` targets an inactive tab; it defaults to the active tab.
`call backstage-close {}` calls the Backstage Close handler without supplying
an answer. `call close-window {}` is the window's close button (#630): with
`ask-on-close` on and work unsaved, it brings the first unsaved tab to the front
with the close prompt (`quit` in its owner) and replies; each Save or Don't
Save goes on to the next unsaved tab in tab order (a clean tab is never asked),
Cancel keeps the window, and once the last is answered the process ends after
that reply, as after `quit`. Don't Save there keeps a file-backed tab in the
session as its file alone (it reopens clean) and drops a never-saved one.
Otherwise `close-window` exits at once (hot exit). The window's own close in a
harness instance never asks: `quit` must end the run it waits on. `call ask-on-close {"on":true}` uses the same setting handler as
Settings; closing a dirty single tab always asks regardless of this window setting.

With more than one window open (#587), `close-window` on a NON-last window
always asks about unsaved work, whatever `ask-on-close` says — a closed
secondary window is not restored, so silently dropping its unsaved work is
data loss. Answered or clean, the window leaves the registry: the process
keeps running, `window-list` shrinks, and the selection falls back to the
most recently opened survivor. `close-window` on the LAST window is the
cases above: quit, hot exit, and the process ends.

`call autorecover {"minutes":N}` sets the Settings AutoRecover interval (`0`
turns it off). `call autorecover-now {}` runs one AutoRecover tick at once, as
the timer would when the interval is up, and replies `{"wrote":bool}`: whether
anything was unsaved and so written to the hot-exit sidecars and
`session.json`. It flushes an open header/footer but leaves sheet and Project
cell editors open. A run leaves `<config>/docxy/running` behind until a clean
exit (window close or `quit`) removes it; a relaunch that finds it labels its
dirty restored tabs `recovered — AutoRecover copy …`. When any such tab's file
still exists, the relaunch then opens Document Recovery (#1225) after any
command-line files have opened: `dialog-read` shows id `document-recovery` with
one `documents` CheckList, an item per such tab, all checked. Verbs a person
could not reach under a dialog are refused until `dialog-click` presses OK or
Cancel. Cancel, or OK with every item checked, keeps every recovered copy; on
OK, an unchecked item's tab reopens its original with status `original opened —
the AutoRecover copy was discarded`. The ignored desktop test
`uiharness/tests/autorecover.rs` kills an instance after a tick and checks the
relaunch, Document Recovery included.

`call agent-control {"on":bool}` sets Settings' "Allow control by agents
(MCP)" (#2327, on by default) and answers `state`, whose `agent_control`
reads it back. A harness instance's own control server ignores it: only the
setting changes, so a case checks the saved value, not the server.

`call keep-drafts {"on":bool}` sets Settings' "Keep the last AutoRecovered
version if I close without saving" (#613, on by default). With it and
AutoRecover on, a workbook closed with Don't Save after a hot-exit write while
it was unsaved (a tick, or any other persist such as switching tabs) leaves a
copy of that write in `<config>/docxy/drafts/`. An open cell edit is not in it:
commit the cell (Enter) before the tick. If the draft could not be kept, the
`close-tab` reply carries the reason as `draft_error` (outside the harness it is
the status line, or a warning when no tab is left). `call drafts {}` replies
`{"drafts":[{name,path,age_secs}]}`, newest first, and deletes drafts older
than four days unless one is open in a tab. `call open-draft {"index":N}` opens
the Nth of a fresh listing read-only, as a click on its row in the backstage's
Recover Unsaved Workbooks does. The ignored desktop test in
`uiharness/tests/autorecover.rs` walks the issue's scenario.

`call user-name {}` opens Settings' User name... dialog (#620) on the active
tab (or the app's own stack when no document is open, #1027), as the backstage
row does: `dialog-set` its `user-name` and `initials`
fields and `dialog-click` OK to store and persist them. New Word comments are
stamped with that name and those initials (else the OS account name, else
`docxy`, with initials derived from the name) and the UTC time.

`key` and `type` call the key handler directly, so they pass when a window root
has no key handler. `call real-key {"key":"ctrl+a"}` (or `"keys":[...]`; `"times":N`
presses them again N times, up to 500) and
`call real-type {"text":"…"}` queue the same strokes as real `KeyDown` input,
which gpui dispatches through the focused window root and its bound actions
(Tab, Shift+Tab) as the OS's keys go. `call real-key {"key":"tab","to-field":"num"}`
presses Tab as often as moves the open dialog's focus from where it is to that
field, counted when the verb runs (a whole round when the field already has
it; refused when Tab never reaches it). `call pointer-click {"dialog-field":"user-name"}`
clicks the open dialog's text field (`"x":N` pixels in from its left edge, else
its middle), which focuses it and puts the caret under the click; it needs a
drawn frame, so `shot window` first. `call pointer-click {"at":"user-name-row"}`
clicks Backstage's User name... row and `{"at":"custom-lists-row"}` its Edit
Custom Lists… row (open File first, and scroll them into view with
`pointer-wheel {"region":"backstage-content","dy":-6000}`). Keys pressed in
Backstage with no dialog up edit nothing under it. `call comments {}` reads the
active document's comments `{comments:[{id,author,initials,text}]}`. The cases are in
`uiharness/cases/user-name.uit`; `user-name-no-document.uit` closes every tab,
so it has its own file (cases in one file share one instance).

On macOS the window root leaves printable keys (no Ctrl, Cmd or Fn, and not
a held key's repeat) to AppKit's input context, which hands them back through
the input handler, so dead keys and IME composition work (#1072). It does so
only while the root has the focus and letters are text: an open dialog always
takes text, and otherwise KeyTips or an open menu takes letters as commands.
Any other key stays with `on_key`. `real-key`/`real-type` never pass through
AppKit, so for a key the root left to it the harness sends the handler the
`insertText:` AppKit would; for a key `on_key` kept they go as before, and on Windows each key the root left propagating is followed by its WM_CHAR
(below). `call ime-mark
{"text":"´"}`, `call ime-commit {"text":"é"}` and `call ime-unmark {}` call the
input handler's macOS paths with what AppKit sends for marked text
(`setMarkedText:`, which types nothing), a commit (`insertText:`, typed as keys
through the same handler as typing) and `unmarkText` (the marked text is
committed as it stands). They work on every platform; macOS and Windows
register the handler, and Windows reaches it only through WM_CHAR. The cases
are in `uiharness/cases/ime-dead-key.uit`.

On Windows the handler also takes WM_CHAR (#1139), which is how text sent as
Unicode keyboard input (`SendInput` with `KEYEVENTF_UNICODE`: auto-type, text
expanders, on-screen keyboards) arrives, with no key-down the app sees. All
Windows text is typed from WM_CHAR, in order, through one queue (#1277): while
the root has the focus and letters are text, a plain or AltGr text key is
withheld from `on_key` and typed by its own WM_CHAR (a plain key replayed as
itself, an AltGr key as its character), and every later key and Tab waits
behind it until its character comes, 250 ms at most. Other keys reach
`on_key` at once and owe their text, whose WM_CHAR the handler drops. A
character that pays no entry is a packet's and is typed in its place. A
mouse-down releases the held keys first. `call win-char {"text":"é"}` sends
the handler that WM_CHAR text; it works on every platform, where off Windows
nothing is withheld. `real-key`/`real-type` follow each key the root left
propagating with the WM_CHAR Windows would post when `"wm_char":true` and
always on Windows, but only while the root has the focus (gpui registers the
handler only then), and with `"wm_char":"late"` queue each key's key-up after
it and send every twin after the last key, as a queue drained of input first
delivers them; a broken queue types twice or out of order. The state's
`wm_char_owed` counts what typed, withheld and waiting keys are still owed. The cases are in `uiharness/cases/unicode-packet.uit`; `SendInput`
itself needs a Windows desktop.

`call autocorrect {}` opens Settings' AutoCorrect Options... dialog (#667,
id `autocorrect`) on the active tab, as the backstage row does. Its tabs are
AutoCorrect, AutoFormat As You Type, Actions and Math AutoCorrect; each
switch is a checkbox named by its `session.json` key (`ac_replace_text`,
`ac_hyperlinks`, …). `dialog-set` `replace` and `with` and press Add: a new
word is added at once; a word already listed with another With opens
`autocorrect-redefine` ("Do you want to redefine it?", Yes/No) first.
Choosing an item of `entries` fills Replace and With, and Delete removes it.
Exceptions... opens `autocorrect-exceptions` (tabs First Letter and INitial
CAps, fields `first-word`/`caps-word`, lists `first-list`/`caps-list`, Add,
Delete, OK). Add, Delete and the exceptions take effect at once, as Office's
do; the checkboxes apply with OK, and Cancel keeps them. All of it persists
with the Sheet editing options. The Word tab types with the same list,
exceptions and Replace text / Capitalize first letter switches (#856), each
correction an undo step of its own (`AutoCorrect`, or `AutoFormat` for smart
quotes, em dashes and automatic lists); the cases are in
`uiharness/cases/word-autocorrect.uit`. A typed URL, `www.` address, e-mail address
or UNC path becomes a hyperlink while `ac_hyperlinks` is on; such a
hyperlink lives in the workbook model (clickable, undoable) and is saved with
the workbook: the xlsx writer adds the links the file doesn't have (#1025).

`project-tabs.uit` drives several plans at once: a blank one from `proj.new`
that takes tasks without a fixture, two opened plans switched between by title
with `tab-select`, and `tab-list` read after each step. Assert one tab's entry
with a dotted path, e.g. `assert reply.tabs.2.dirty is true`. What a relaunch
restores is checked by the ignored desktop test
`uiharness/tests/tab_restart.rs`: it quits with two plans and a blank one, one
dirty and another active, relaunches the same sandbox and requires the same
`tab-list` reply back. A relaunch is not a script step.

Project `bar_<id>` values are
`<kind> <start>-<end>[ rollup <s>-<e>][ warning][ manual][ inactive]` in
inclusive day offsets from the Gantt chart's scale origin, or `none` when the
task has no schedule result. The suffixes appear in that order: `rollup` is a
manual summary's rolled-up span, `warning` a manual summary's warning (its
subtasks finish after it, or it finishes after its manual parent), `manual` a
manually scheduled task that is neither a summary nor a milestone (#1760), and
`inactive` an inactive task.
Kinds are `critical`, `on-track`, `summary`, and `milestone`. The kind is the one
drawn after the Gantt Chart Format toggles: with Bar Styles › Critical Tasks off,
a critical task reads `on-track`. `baseline_<id>` is the drawn baseline bar,
`<start>-<end>` on the same scale, or `none` when the task has no baseline or
Bar Styles › Baseline is off. These state keys cover every task, including those
outside the visible chart.

Project `timeline` is `shown` or `hidden` (View > Split View > Timeline).
`timeline_start` and `timeline_finish` are the Timeline's end labels in Project's
date form, for example `Mon 3/2/26`. They span every displayed bar: a task shown
before the project start moves the start earlier, and the finish is the leveled
one while leveling is on.
`timeline_view_start` and `timeline_view_finish` are the first and last day
the chart shows (a day partly in view counts), clamped to that span; they are
what the Timeline's view box covers. Dragging the box scrolls the chart.
`pointer-drag` drives drags by region endpoints, not the box's own
coordinates, so cases move the chart with keys (Task › Editing › Scroll to
Task, and Alt+Home / Alt+End for the project start / finish) instead.

Project cells use Enter/F2 or a double-click to edit the current value; typing
any printable character replaces it. Left/Right move between columns, and
Home/End (or Ctrl+Left/Right) go to the row's first and last column. Up/Down
move between rows; Ctrl+Up/Down go to the first and last task, and
Ctrl+Home/End to the first task's first column and the last task's last column.
PageUp/PageDown move a screen of rows, keeping the column; past the last task
PageDown lands on the entry row.
Down from the last task, or a click below it, goes to the entry row, where
typing appends a task (`click C<n>` addresses it, where `n` is one past the last drawn row). Tab/Shift+Tab move
between columns.
Insert inserts a blank row above the current row (above the entry row when the
cursor is on it) and keeps the column. Delete clears the active Name,
Predecessors, or Resource Names cell; on Task Mode, Duration, Start, or Finish
it reports `<column> can't be cleared`. On the ID column Delete deletes the task.
A summary asks first in the `delete-summary` message box (see
[Dialogs](#dialogs)): Yes or Enter deletes it with its subtasks as one undo
step, No or Escape cancels, and nothing else reaches the plan while it is open.
The state's `dialog` reads `delete-summary`, and `prompt` stays `none`. Ctrl+Delete clears or resets the cell as one undo step: Name,
Predecessors and Resource Names clear as with Delete, Duration becomes 1 day
(`1d?` unless the plan's `NewTasksEstimated` is off; an auto summary's is
refused), and Task Mode becomes the plan's mode for new tasks. On an auto
task, Start drops a Start No Earlier Than constraint and Finish a Finish No
Earlier Than one; with any other constraint it reports `<column> has no
constraint to reset`, and an auto summary's is refused. On a manual task's
Start or Finish and on ID it reports `<column> can't be cleared`; it never
deletes the task, and on a blank row or the entry row it does nothing. Alt+Shift+Right/Left
indent/outdent, Alt+Right/Left pan the Gantt,
Alt+Home / Alt+End move it to the project start / finish, and Ctrl+Shift+L toggles leveling.
Ctrl+F2 opens the Predecessor prompt (Task › Schedule › Link Tasks, screentip
Link the Selected Tasks) and Ctrl+Shift+F2 removes the selected task's links
(Unlink Tasks) as one undo step. Former bare-letter commands
(`n x d p c a b L`) now type into cells. Predecessor, constraint, resource and
baseline commands are on the ribbon under Project's names; renaming and
durations are cell edits, and there is no ribbon Delete Task, Clear Resources,
Export Gantt, Scroll Left/Right or Go to Start (Project has none): use Delete on
the ID or Resource Names cell, Ctrl+E, Alt+Left/Right and Alt+Home / Alt+End.
Predecessors in cells use **displayed IDs** (a cross-project link shows its
external reference). Ctrl+F
opens Find; F3 repeats and reveals the selected row. Ctrl+Z/Y undo/redo, Ctrl+S
saves, and Ctrl+E exports Markdown. Use `open copy:` before save/export. Project
ribbon KeyTips are File/Task/Resource/Report/Project/View/Help = F/H/U/S/R/W/Y
after Alt or F10, as Project 2024 has them; the contextual Gantt Chart Format
tab is the two-letter JF (J waits for F, Escape drops the J) (#1569).

An open cell editor owns input before prompts and KeyTips. Enter commits and
moves down, Shift+Enter commits and moves up, Up/Down commit and move one row
up or down (keeping the column), Tab/Shift+Tab commit and move right/left, and
Escape cancels.
Left/Right/Home/End move the caret; Backspace/Delete remove characters.
Invalid input retains the buffer and selection. ID and summary Duration/Start/Finish
cells are read-only. Ctrl+S commits before saving; other Control, Alt, and
platform-modified events do not edit an open cell buffer. Clicking another cell
or Gantt row and running ribbon commands commit first and stop on invalid input.
Switching tabs preserves pending cell edits. On window close, valid pending
Project edits are committed before hot-exit persistence; invalid buffers are
discarded on exit while their last committed project state is still saved.

An open Project prompt owns input before KeyTips: Enter commits, Escape cancels,
and it edits at a caret like the cell editor (Left/Right/Home/End, Backspace,
Delete, printable text inserts; Ctrl+A selects the buffer and typing replaces
the selection). Ctrl+C/X/V and Copy/Cut/Paste edit its buffer on the system
clipboard and leave it open. Tab/Shift+Tab do nothing while it is open. Other
Control, Alt, and platform-modified prompt events are ignored (including modified
Enter/Escape/Backspace); no AltGr input is supported.
Outside editors and prompts, the Ctrl and Alt chords listed above are handled;
other Control/Alt/platform chords are ignored. Changing tasks, documents, or commands
cancels the prompt. The `project-cells`, `project-invalid`, `project-ribbon`, and
`ribbon-kinds` cases exercise these routes, including Word/Sheet strip switching.

`assert cell is Duration` checks the Project column state, while
`assert cell D2 is 3 days` reads the value displayed at that entry-table cell.
Project A1 references use **drawn** row positions and columns A through H (ID,
Task Mode, Name, Duration, Start, Finish, Predecessors, Resource Names), rather
than task IDs. A collapsed summary's subtasks are not drawn, so they take no row:
`C5` is the fifth row on screen, the row just below the last drawn task is the
entry row, and anything past that is refused. `cell`, `click` and `rect cell:…`
agree on this. With nothing collapsed a drawn row is a task's position in the plan.

`call cell` and `call click-cell` also take `{"uid":3,"column":"Name"}` in place
of `cell`: a task by UID, and a column by zero-based index or header name (any
case). `cell` reads a task a collapsed summary hides (its reply's `cell` and
`row` are then `null`); `click-cell` refuses one, since nothing is drawn to
click. Giving both `cell` and `uid` is an error. `click-cell {"shift":true}`
extends a Project range from the cursor instead of replacing it (#560). The
Project `cell` reply adds the task's `id` and `uid`, and `entry: true` on the
entry row, which reads empty.
On a sheet, `call cell {"cell":"B2"}` replies `{cell, row, col, text, value,
empty, hyperlink, flags, flagged}`: `text` is what the cell shows, `value` its
input text (a formula with its `=`, a text a typed entry would read otherwise
with its `'`, so a Flash Filled `'042` reads as text), `hyperlink` its link
target or null (#667), and `flags` the Error Checking rules that flag it as
`<ignoredError>` names them (`evalError`, `numberStoredAsText`, `formula`,
`formulaRange`, `emptyCellReference`, `unlockedFormula`; an ignored one is
out), which is what the green corner indicator draws for; `flagged` says
whether there are any (#675). `call trace-read {}` replies `{count, arrows:[{from,
to, kind, off_sheet}]}`: the trace arrows drawn on the active sheet, `from` a
cell or a range (with its sheet's name when that is another sheet), `to` the
cell it points at, `kind` `trace` (blue) or `error` (red).

`call rows {}` lists the rows the entry table draws, top to bottom, without the
entry row; an optional `tab` picks a Project tab as the control verbs do, without
switching to it. The reply is `{view, table, filter, filters, group, sort,
sort_descending, widths, count, total, rows}`: `view`, `table` and `group` name
what is applied (`Gantt Chart`, `Entry`, `No Group`; the tab has no others yet);
`filter` is `All Tasks`, or `AutoFilter` while a column is filtered (#1533), and
`filters` lists each filtered column as `{column, values}` (the cell texts it
keeps); `sort` is `ID`, or the sorted column with `sort_descending` (#1533);
`widths` is `{<column>: px}` for every entry column, the plan's own over the
defaults; `count` is the rows listed and `total` every task, blank rows
included, so `count < total` means a collapse or a filter hides some, and the
rows come in the sorted order. Each row is `{row, kind, id, uid,
name, level, summary, collapsed, blank, cells}`: `row` is one-based; `kind` is
`blank`, `external` (an external task), `summary` or `task`, first match wins;
`id` and `uid` are the task's own, never renumbered by a collapse; a blank row
has an empty `name` and a `null` `level`; `collapsed` is true for a summary whose
subtasks are hidden; and `cells` are the Entry table's texts, column A first.
The `project-rows` case collapses with Alt+Shift+- and expands with Alt+Shift+=.

`nothing` is how a script writes "this key is null" (`assert chart_sel is
nothing`); `null` and `none` read the same, and `empty` matches an empty string.
Comparison is case-insensitive, and `is not` negates. `is exactly <value>` (and
`is not exactly`) compares the text as written instead, case and spaces included
(quote a value with spaces), with no word for `null` (#1200): `Ab1` is not `ab1`.

### Save As, the clipboard and the fill handle

Three things a person does with a native dialog, the OS clipboard or a
pointer on a few pixels, each driven through the app's own handlers (#699).

| Call | Effect |
|---|---|
| `mail-attach {"path":"list.csv"}` | Mailings › Select Recipients › Use an Existing List… without the native dialog (#628): the path goes to the same attach the dialog's answer feeds, on the active Word document. A relative path resolves against the tab's folder. The reply is `{rows, columns, status}`; a file that is not a `.csv`/`.txt` list, cannot be read or has no header row is refused |
| `hf-insert-picture {"path":"logo.png"}` | Header & Footer › Pictures… without the native dialog (#768): the picture at `path` goes to the same insert the dialog's answer feeds, at the caret of the open header or footer, related from that part's own rels. A relative path resolves against the tab's folder. The reply is `{status}`; with no header or footer open, in Protected View, or for a file that is not a PNG, JPEG, GIF or BMP, nothing is inserted and the verb is refused |
| `save-as {"path":"out.md"}` | Save As the active tab to `path` without the native dialog: the path goes to the same save function the dialog's answer feeds (`save_doc_to`, `save_sheet_as`, `save_project_to`), and the tab is rebound (title, path, clean, a document's Markdown flag) exactly as after a dialog Save As. Optional `format` and `overwrite`. A PDF tab (#2255): `.pdf` only, `format` not taken; the save is queued (reply `{path, queued, status}`) and finishes later: wait with `pdf-read {"until_idle":true}`. A PDF tab with an export waiting (#2258: its dialog's Save… in a harness, which opens no Save dialog; `pdf-read`'s `export_waiting`) writes that export instead: `.png` or `.pdf` as the export is, the extension added to a name without one, any other refused with the export still waiting; reply `{path, queued, export, status}` (`export` is `png` or `pdf`), the files in `pdf-read`'s `exported` once `until_idle` |
| `save-types {}` | what the Save As dialog lists for the active tab, which a harness instance never opens: `{count, default, types: [{label, extensions}]}` in the dialog's order, `default` the first type's first extension, the one the dialog opens on. A document's types, the workbook type, or a Project's writable types: the one its Save As proposes first (the plan's own type when something writes it, else a format plugin's declared default, else `yppx`), then `Project schedule` (`yppx`) and `MSPDI` (`xml`) and any a format plugin writes. A read |
| `new-from-template {"path":"Letter.dotx"}` | File › New › Personal templates without the click (#636): a new, untitled document from the `.dotx`/`.dotm` at `path` (a relative one resolves against the active tab's folder and is refused when that tab was never saved), the way opening a template makes one. Replies `{path: null, title, dirty, status}`; a file that is not a Word template, or one that will not load, opens nothing and is refused |
| `clipboard {"action":"read"}` | the clipboard's text, its RTF (`rtf`, null without one) and the text of that RTF's bold runs (`rtf_bold`, #1074), its HTML table (`html`, null without one) and the texts of that table's bold cells (`html_bold`, #1248), and what the active tab's paste would use |
| `clipboard {"action":"write","text":"a\tb\n"}` | put text on the clipboard, as another app's copy would; an optional `rtf` goes beside it, as a rich copy's does (#1074). An optional `html` goes beside it too: any page, a sheet copy's table fragment (#1248) or a page a document paste takes (#1950). A write without `rtf` or `html` leaves none |
| `fill-drag {"from":"B4:B5","to":"B8"}` | press the fill handle, cross each cell to `to`, release. Optional `from`, `option`, `ctrl`, `right`, `double` (#668) |
| `border-drag {"from":"B2:B3","to":"J2"}` | press the selection's edge, drop the block with its top-left on `to` (#670). Optional `from`, `ctrl`, `right`, `choice`, `replace` |
| `office-clipboard {"action":"open"}` | the Office Clipboard pane's own handlers (#669): `read` (the default), `open`, `close`, `paste` item `index`, `paste-all`, `clear-all`, `delete` item `index`. Replies `{open, items, state}`. It collects sheet copies and cuts only, not a document's |

**`save-as`.** `path` is required; a relative one resolves against the folder
of the tab's own file, where the dialog would open, so after `open copy:` it
lands in the case's sandbox folder. A tab that was never saved needs an
absolute path. The format follows the extension by the app's own rules:
documents save as `.docx`, `.docm`, `.dotx` or `.dotm` (each written as that
file type, a macro-free one without the document's macros, #636), Rich Text
`.rtf` or Plain Text `.txt` (#635), `.md` (`.markdown`) or an editable-HTML
bundle (`.html`/`.htm`, only in a build that can make one or from a tab that
is one);
workbooks as `.xlsx`, `.xlsm`, `.xltx` or `.xltm`, each written as that file
type (a macro-free one without the workbook's macros); Projects as `.yppx`,
MSPDI `.xml` or a type a [format plugin](#format-plugins) writes. A path with
no extension takes `format`'s (`docx`, `docm`, `dotx`, `dotm`, `rtf`, `txt`,
`md`, `html` → `.docx.html`, `xlsx`, `xlsm`, `xltx`, `xltm`, `yppx`, `xml`, a
plugin's extension) or the kind's
first (`.docx`, `.xlsx`, a Project's `save-types` `default`: `.yppx` unless
the plan's own type or a format plugin's default is proposed). The reply is
`{path, format, title, dirty, status}`. A PDF tab (#2255) saves as a PDF
only: `.pdf` is added to a name without an extension, any other extension
is refused, and `format` is not taken. Its worker writes the file, so the
verb only queues the save: the reply is `{path, queued, status}`, and the
tab is rebound when the save is over; a case waits for it with `pdf-read
{"until_idle":true}`. Refused in words, with nothing written and the tab
unchanged:

- a missing or empty `path`; a relative `path` on a never-saved tab;
- a format the tab kind cannot save (`Documents can be saved as .docx, .docm,
  .dotx, .dotm, .rtf, .txt, .md or .html`, `Workbooks can only be saved as .xlsx, .xlsm, .xltx or .xltm`,
  `Project schedules can only be saved as .yppx or .xml (MSPDI)`, naming a
  plugin's types too when one writes), including
  any other document extension, which the save would otherwise write as a
  Word package under that name;
- a `format` that does not match the extension given;
- a workbook name Excel refuses (`< > ? [ ] : | * "` in the file name, or a
  full path over 218 UTF-16 units with `.xlsx` added): `That file name is not
  valid: …`, checked before an existing file (#804);
- an existing file, unless `"overwrite": true` (the dialog would ask);
- a write that fails: the reply is the tab's status (`save failed: …`), and
  the tab stays bound where it was.

`key ctrl+s` on a never-saved tab, the Backstage's Save As… and the Export
page's types (pointer-only controls no verb reaches) still refuse in a harness
instance, now ending with `use the harness save-as verb`. `save-as.uit` covers
each kind and refusal; `export-templates.uit` the Export page and new
documents from templates.

**`clipboard`.** A harness instance never touches the OS clipboard: the app's
clipboard reads and writes (document, sheet and Project copy and paste) go
through a private clipboard that starts empty, so a run neither reads nor
overwrites what the person at the machine copied. `read` replies `{text, app}`:
`text` is that clipboard's text (`null` when empty) and `app` is what the
active tab's paste would take besides it: `{kind: "doc", text}` (a document's
copied runs, formatting intact) or `{kind: "grid", text, rows, cols}` (the
sheet's copied cells), each kept while the clipboard still holds the text that
copy wrote, or holds no item at all; or `{kind: "none"}`, when a document,
sheet or Project paste takes `text` (#755). In a sheet, `none` also means a
paste takes another app's HTML table (`html`), else its RTF table, else
`text`, an HTML-only copy (no `text`) included (#1248). In a document a paste
takes its own clip, else another app's RTF, else its HTML (a browser's copy),
else `text` (#1950); an RTF or HTML with no `text` beside it is never the
document's own clip. A copy with no text in it (an
image, an empty copy) is newer than either clip too: `text` is `null`, `app`
is `none`, and a paste does nothing. The exception is a document copy of only
an image, whose own text is empty: its clip stays ours.
`write` needs `text` (an empty one is such a copy) and replies the same. Copy, cut and paste are the app's own keys and
buttons (`key ctrl+c`, `ribbon-click {"tab":"Home","command":"Copy"}`), not
actions of this verb, which refuses them and `paste-special` (press the app's
own key, `key ctrl+alt+v`, or Paste Special… on the Paste menu through
`menu-click`, in a sheet or a document). `clipboard.uit` covers these.

**Paste Special, the gallery, Paste Options, the Office Clipboard (#669).**
`key ctrl+alt+v` (or `menu-open {"target":{"ribbon":["Home","Clipboard","Paste"]}}`
and `menu-click {"label":"Paste Special…"}`) opens the `paste-special` dialog:
`dialog-set` its `paste` (All, Formulas, Values, Formats, Comments and Notes,
Validation, All except borders, Column widths, Formulas and number formats,
Values and number formats) and `operation` (None, Add, Subtract, Multiply,
Divide) radios and its `skip-blanks` and `transpose` boxes, then `dialog-click`
OK or Paste Link. Without a live copy only plain text is on the clipboard: All,
Values and Transpose paste it, the other choices are refused and Paste Link is
disabled. The gallery's items paste through `menu-click` on the Paste
split button's menu. After a copy's paste, `menu-open {"target":{"grid":
"paste-options"}}` opens the Paste Options button's menu (`paste_options` in
the state says it shows), whose items paste the last paste again that way as
one undo step. `office-clipboard` drives the Clipboard group launcher's pane;
an item pastes as values.

**A document's paste choices (#753).** In a document Home > Paste is a split
button too: `menu-open {"target":{"ribbon":["Home","Clipboard","Paste"]}}`
lists Keep Source Formatting (key tip K, Paste itself), Keep Text Only (T) and
Paste Special… (S), and Alt, H, V opens that menu as in Word. The document
context menu has the same three after Paste (`cm-paste-keep-source`,
`cm-paste-text-only`, `cm-paste-special`). Keep Text Only pastes the
clipboard's text with the formatting typing at the caret would take, as one
undo step. `key ctrl+alt+v` or Paste Special… opens the `doc-paste-special`
dialog: its `as` radio lists only what the clipboard holds, Formatted Text
(RTF) (the document's own copy, or another app's RTF) or HTML Format (another
app's HTML when there is no RTF, #1950) and Unformatted Text, so
`dialog-set` of a format that is not there is refused with `has no item`;
`dialog-click` OK pastes. With nothing to paste no dialog opens and the status
reads `There is nothing to paste`. The sheet's cell menu has Paste Special…
too. `doc-paste-special.uit` covers these.

**`fill-drag`.** The `drag` verb presses the grid, so it only sweeps a
selection; `fill-drag` does what a pointer on the fill handle does:
`sheet_fill_start` (the handle's left press; `sheet_fill_start_right` with
`right`), `grid_left_drag_over` (the cells' left-button move, which takes
`ctrl`) for each cell of the straight path from the selection's bottom-right
corner to `to` (`sheet_fill_over` with `right`), and `grid_release`, which
commits the fill as a series (`gridcore::edit::autofill`).
`from`, a cell or range, is selected first with `click-cell`'s own
press/click/release (then the same with Shift for the far corner). The reply is
the state plus `filled`, the filled box (`B4:B8`), or `null` when released on
the source. Refused:

- while the handle is not drawn: `the fill handle is not shown: a cell is being
  edited`, `… a reference is being pointed at`, `… a chart or picture is selected`,
  `… the fill handle is turned off in Settings` (#672)
  (`fill_handle_hidden`, the grid's own condition), or `… File (backstage) is
  open`; or while `the fill handle is covered: the more-tabs list is open`. An
  edit, a pointing reference, the Settings switch and a cover are refused
  before `from` is clicked,
  so a refused verb changes nothing (a click would land in the edit or the
  reference); a selected chart is refused only if the handle is still hidden
  after `from`'s click, which takes the selection back as the pointer's would.
  A handle hidden under a chart card is decided by layout and is not
  modelled;
- when the press does not arm a fill: `the fill did not arm: Protected View —
  select Enable Editing to edit` (#610), `the fill did not arm: the sheet is
  protected` (a protected sheet refuses a fill from the pointer too), or
  `… another gesture is in flight`;
- an `option` that names no Auto Fill Options kind (`copy`, `series`,
  `formats`, `values`, `days`, `weekdays`, `months`, `years`, `linear`,
  `growth`, or a menu label);
- flags that don't go together: `right` with `double`, `right` with
  `option` (a right drag ends in the fill menu: `menu-click` its kind), or
  `ctrl` with `right` or `double` (Ctrl only swaps copy and series on a left
  drag). `option` with `double` picks the kind after the double-click's
  fill, as its Auto Fill Options button does.

The fill runs gridcore's series rules (#668): counted text, ordinals,
quarters, day/month and custom lists, the least-squares trend, dates by day,
month or year. A drag above or left of the source fills backwards; one back
inside the source clears what it leaves (`filled` then names the box left
selected). `option` picks the Auto Fill Options button's kind after the fill,
as its menu does (`menu-open {"target":{"grid":"fill-options"}}` opens that
menu too); `ctrl` holds Ctrl, which swaps copy and series; `right` drags with
the right button, and the reply is the fill menu it opens on release
(`menu-click` a kind); `double` double-clicks the handle, filling down to the
end of the neighbouring column's block (no `to`). Home › Fill's menu (Down,
Right, Up, Left, Series…, Justify) opens with `menu-open {"target":{"ribbon":
["Home","Editing","Fill"]}}`; Series… is the `series` dialog (`series-in`,
`type`, `unit`, `trend`, `step`, `stop`), Justify may ask the `justify`
question, and Settings' Edit Custom Lists… is `custom-lists` (Add, Delete,
Import, OK).

`sheet-fill.uit` covers these.

**Multi-area selections and `border-drag` (#670).** `click-cell` and `drag`
take `ctrl`: a Ctrl+click adds a one-cell area, a Ctrl+drag a swept one;
`shift` then extends only the active area, and the state's `areas` lists
them. Copy joins areas that share their rows or columns; a cut, a paste, and
any command that acts on one rectangle refuse a multi-area selection with
`This action won't work on multiple selections.` in the status. `border-drag`
selects `from` (or keeps the selection), grabs it by its top-left and drops
it with its top-left on `to`: a move (references follow), or with `ctrl` a
copy; `right` opens the drop menu (its reply), whose `choice` (Move Here,
Copy Here, Copy Here as Values Only, Copy Here as Formats Only, Link Here,
Cancel) it then clicks. A drop on other data asks the `drop-replace`
question: `replace: true` presses OK, `false` Cancel, and without it the
question stays open. `sheet-selection.uit` covers these.

**Clear and Go To Special (#671).** Home › Clear's menu (Clear All, Clear
Formats, Clear Contents, Clear Comments and Notes, Clear Hyperlinks, Remove
Hyperlinks) and Find & Select's (Go To…, Go To Special…) open through
`menu-open` with the ribbon path or a `ribbon-click` of the command. F5 and
Ctrl+G open the `goto` dialog (`names`, `reference`, Special…, OK);
`goto-special` has the `select` radio (Notes, Constants, Formulas, Blanks,
Current region, Current array, Row differences, Column differences,
Precedents, Dependents, Last cell, Visible cells only, Conditional formats,
Data validation), the `numbers`, `text`, `logicals` and `errors` boxes and the
`levels` and `rules` radios. Its OK selects what it finds as the areas (the
first found cell active) or puts `No cells were found.` in the status.
`sheet-clear.uit` covers these.

### Open modes and Protected View

Excel's ways of opening a workbook (#610) go through the `open` verb, the
same `open_path` the backstage's Open Read-Only…, Open as Copy… and Open and
Repair… call after their file pick:

| Call | Effect |
|---|---|
| `open {"path":"book.xlsx","mode":"read-only"}` | `mode` is `normal` (the default), `read-only`, `copy`, `repair` or `recover-text`; a workbook ignores `recover-text`, a document takes only `recover-text` (Recover Text from Any File, #633), and a Project ignores every mode |
| `open {"path":"book.xlsx","reopen":"ask"}` | a person's open of a file already open: a dirty tab asks first (the `reopen` dialog), a clean one reloads only in another mode |
| `enable-editing {}` | the PROTECTED VIEW message bar's Enable Editing button; refused off a protected tab |
| `edit-anyway {}` | the MARKED AS FINAL message bar's Edit Anyway button (#617); refused off a document marked as final, and in Protected View (whose bar shows first) |

A relative `path` resolves against the active tab's folder, as `save-as`'s
does, so after `open copy:` a case names its own copy; with no saved tab
active it is refused (`… never been saved, so a relative 'path' has no
folder …`), never resolved against the working directory. An open that
only focuses a tab or asks about it loads nothing, so the tab's status is
not judged as a load. `open` still reloads a
file that is already open without asking unless `reopen` is `"ask"` (see
`open` above). The modes, as the state's `read_only`, `repaired` and
`protected` report them:

- **read-only**: Save goes to Save As. A harness instance refuses `key
  ctrl+s` in words (`… opened read-only or repaired, so Save needs Save As …`);
  `save-as` over the tab's own file is refused (`"book.xlsx" is read-only.
  Save a copy under a new name.`), and to any other path it writes, rebinds
  the tab and clears `read_only`.
- **copy**: writes `Copy (1)book.xlsx` beside the file (the first free
  `Copy (k)`) and opens that as an ordinary tab. The copy carries the
  source's `Zone.Identifier` stream, so a copy of a downloaded file stays
  downloaded. A copy that cannot be written, or a copy of a downloaded file
  that cannot be marked as one (or whose own mark cannot be read), opens
  nothing (the unmarked copy is removed) and is the error. A template opens
  as a new, untitled workbook in every mode, so Copy writes no file for it.
- **repair**: a lenient load (`gridcore::xlsx::load_xlsx_repair`); the
  status still starts with `loaded` and names what was emptied or dropped.
  Save goes to Save As, which may pick the file itself.
- **Protected View** is the file's, not a mode: a workbook whose
  `Zone.Identifier` stream says zone 3 or 4 opens protected in every mode,
  Copy included, and so does that copy when it is opened again later. A
  document (`.docx`, RTF, Web Page, PDF, Markdown, #633) opens protected the
  same way. Edits and saves are refused with `Protected View — select
  Enable Editing to edit`: on a document only moving, selecting, copying,
  Find and view commands pass, and `mail-attach` is refused too. A script
  cannot write that stream, so `uiharness/tests/protected_view.rs`
  (desktop-only, `--ignored`) covers it.
- **recover-text** (#633, documents only): Word's Recover Text from Any File.
  A Word package gives its recovered text, anything else its printable text
  runs; the status says `recovered text (N paragraphs)` (a successful open).
  Like a document converted from RTF, a Web Page or a PDF (`loaded
  (converted from …)`) or a damaged `.docx` opened normally (`recovered text
  from a damaged file (N paragraphs)`), the tab never writes its file: Save
  needs Save As (a harness instance refuses `key ctrl+s` in words, `… was
  converted from another format, so Save needs Save As …`), and `save-as`
  over the file is refused (`"name.rtf" was converted; save it as a Word
  document under a new name.`).
- **Conversions run in a child process** (#633): an RTF, Web Page, PDF,
  damaged `.docx` or Recover Text open spawns the suite itself as
  `--convert-import <what> <in> <out.docx>` (at most 20 s; on Windows in a
  Job object limited to 2 GiB), so a conversion that dies or hangs is a
  `load error: the file could not be converted` / `… took too long`, not a
  dead instance; a child that cannot start says `cannot start the
  conversion: <reason>`. `DOCXY_CONVERT_IN_PROCESS=1` converts in process
  instead; either way the tab is built from the same converted `.docx`
  (it has that package). A converted tab restored from the session with no
  readable sidecar (missing or damaged) shows `not converted yet …` until
  its tab is first in front (it converts when selected, or before the next
  harness verb), and a
  Protected View rollback restores what the tab was converted to, never
  converting again.
  `uiharness/tests/open_converted.rs` (desktop-only, `--ignored`) opens the
  Word fixtures through it.
- **Trusted documents** (#882): Enable Editing records the file in
  `<DOCXY_CONFIG_DIR>/docxy/trusted.json` by its canonical path, length and
  modified time as it was opened. That file opens again without Protected
  View, in every mode; a different file downloaded to the same path does not
  match and is protected again. A copy of a trusted file opens editable, but
  the copy is not trusted itself. A store that cannot be written leaves
  editing enabled and the status says `editing enabled (not remembered: …)`.
  `call trusted-clear {}` (and the backstage Settings' Trusted Documents
  Clear, #895) empties the store and replies `{"cleared":N}`; a store that
  cannot be written is the error and nothing is cleared.

`open-modes.uit` covers the rest.

### Open's real picker on Windows (#2195)

A harness instance refuses Open (Ctrl+F12, the rail's Open…, Open
Read-Only… and the other open modes) with `A harness instance cannot open
the Open dialog; use the harness open verb` on Linux and macOS, and opens
the real `IFileDialog` on Windows (`open_mode::open_refused_in_harness`).
There the picker is shown from a task (`PickRoute::Deferred`, #2192), so
the verb that pressed Open replies first; but while it is up the suite runs
no foreground task, so no later verb is answered until it closes. The
harness answers it from its own process instead:

- `native-dialog cancel` / `native-dialog open <path>` poll (every 50 ms, up
  to 20 s) for a visible top-level `#32770` of the suite's process owned by
  one of its windows, hold it 1.5 s, then post `IDCANCEL`, or set the File
  name box (the `Edit` in `ComboBoxEx32` 0x47C, else the first visible
  `Edit`) by `WM_SETTEXT`, read it back and post `IDOK` (`BM_CLICK` on OK
  after 5 s), and wait up to 20 s for it to go. An error lists the
  process's top-level windows, or the dialog's controls.
- `window click <region>` settles a frame (so the drawn frame has the
  region's hitbox), takes the region's centre, and posts `WM_MOUSEMOVE`, then
  `WM_LBUTTONDOWN` (`MK_LBUTTON`) and `WM_LBUTTONUP` to the suite's window.
  The move goes first as a real pointer's does; the press does not depend on
  a drawn hover, since gpui hit-tests each mouse event at its own position.
  The harness waits for the frame count to move between the move and the
  press, as pacing only. Unlike `pointer-click` and
  `real-key`, whose input the control pump dispatches from inside a
  foreground task, its listener runs from a real window message, with the
  App borrowed and no task wake pending: #2192's frame. A posted key could
  not carry Ctrl (gpui reads it with `GetKeyState`), and `SendInput` does
  not reach the sweep's desktop, so Ctrl+F12 goes by `real-key`.
- `call arm-task {"every_ms":50,"times":600}` keeps a foreground ticker
  that updates the view through `AsyncApp` on each tick, as the
  gpui-component timer that crashed #2192 did; `harness_task_runs` in the
  state counts the ticks, and `call arm-task {"stop":true}` ends it
  (`every_ms` 10 to 1000, `times` 1 to 2000). A tick due while a picker's
  modal loop runs nested in a listener's borrow would abort the suite.
- `bs-rail:<name>` is a suite File rail item by its id without `bs-`
  (`bs-rail:open`, `bs-rail:saveas`).

`open-picker-windows.uit` cancels the picker opened by Ctrl+F12 and by the
rail, opens a workbook typed into it, and runs six rounds; File stays on
its page after a cancel (#1078). `file-keys-open-refused.uit` covers the
refusal on Linux.

### Dialogs

A dialog is app state on its document tab, **never a native modal loop**, so the
control pump cannot block on one (#393). Dialogs stack: a button can open a
child over its parent, and only the top one takes input. The window draws the
top dialog over a backdrop that covers everything, title bar and ribbon
included. Each has a stable id, which the state's `dialog` key reports:

| Id | Dialog |
|---|---|
| `delete-summary` | Project: delete a summary task and its subtasks (`project-dialog.uit`) |
| `page-setup`, `columns`, `line-numbers` | Word's Page Setup and Columns (#649) and Line Numbers (#747) |
| `more-colors`, `fill-effects`, `watermark`, `page-borders`, `page-border-options` | the Design tab (#651): Page Color's More Colors and Fill Effects, Custom Watermark (Word's Printed Watermark), and Borders and Shading's Page Border tab with its Options... child, whose OK writes its margins back into `page-borders` instead of the document |
| `hf-distance`, `page-number-format`, `hf-date-time`, `hf-alignment-tab`, `hf-online-pictures` | the Header & Footer tab's distance box (#641), Page Number Format (#650), and its Date and Time, Alignment Tab and Online Pictures (#768; Online Pictures' From a File... runs Pictures..., which a harness instance answers with the `hf-insert-picture` verb) |
| `insert-table`, `delete-cells`, `split-cells`, `sort`, `convert-to-text`, `convert-text-to-table` | the table dialogs (#646, #647) |
| `text-to-columns`, `text-to-columns-replace` | Excel's Convert Text to Columns Wizard and its replace question (#692) |
| `subtotal`, `outline-settings`, `group`, `ungroup` | Data › Outline (#693): Subtotal (OK, Remove All, Cancel), the outline Settings, and Group's (Ungroup's) Rows/Columns question |
| `consolidate` | Data › Data Tools › Consolidate (#694): `function`, `reference`, `refs` (All references, a list Tab, a click and Up/Down/Home/End pick from: choosing an entry copies it into Reference and is what Delete removes, #988), `top`, `left`, `links`; Add and Delete edit the list and keep the dialog open, OK writes into the selection it opened on (more than one cell tall or wide limits the output that way) as one undo step and a refusal keeps it open, Close cancels |
| `reopen` | "… is already open … Do you want to reopen …?" before an open discards a workbook's unsaved changes (#610) |
| `mail-envelopes`, `mail-envelope-options`, `mail-labels`, `mail-label-options`, `mail-replace` | Mailings: Envelopes and Labels (Create), Envelope and Label Options (Start Mail Merge), and the confirm before those replace the document (#628) |
| `mail-recipients`, `mail-address-block`, `mail-greeting-line`, `mail-match-fields`, `mail-find`, `mail-check-errors`, `mail-merge-new`, `mail-attach`, `mail-report` | Mailings: Edit Recipient List, Address Block, Greeting Line, Match Fields, Find Recipient, Check for Errors, Merge to New Document, "Opening this document will run the following SQL command" and a report (#628) |

`reopen`'s **Yes** is not an undo step and applies nothing to the tab: it
loads the tab again from its file, in the open mode that was asked for
(read-only, repaired or normal), and the unsaved changes are gone. **No**
closes it and keeps the tab as it was. `open-modes.uit` drives it.

There is no `dialog-open`. A dialog opens through the verb a person would use
(`key`, `ribbon-click`, `click-cell {double}`), so a case covers the real entry
point. Four verbs read and drive it:

| Verb | Args | Reply |
|---|---|---|
| `dialog-read` | `{}` | the top dialog, or `{open: false}` |
| `dialog-set` | `{control, value}`; a grid takes `{control, row, column, value}`, `{control, insert_row: n}` or `{control, delete_row: n}`, or names the cell as `{"control": "name[row].column", value}` (#1532; `column` a heading or an index, the value checked against the column's kind: a checkbox column true or false, a number column a number); a check list `{control, value: true\|false\|[labels]}`, `{control, item, checked}` or `{control, index, checked}` | the dialog after the edit |
| `dialog-select` | `{control, row}` | the dialog, row `row` of the grid `control` selected (#1602); the dialog takes the keyboard |
| `dialog-tab` | `{tab}` | the dialog on that tab |
| `dialog-click` | `{button}` | `state` after the button's handler, with `dialog` set to the dialog now on top (the child it opened, the parent, or `{open: false}`) |

`dialog-read` replies `{open, id, depth, title, text, tabs, tab, controls,
buttons, modeless, active, size, placement, columns}` (the last three the
layout hints of #1609: `size` `[w, h]` or null, `placement` `bottom` or
`right`, `columns` the current page's controls per row; a control adds
`group`, `span`, `min_rows`, `fill` when set, `header: true` when it is
drawn above every page, and a `sample` control its parsed `sample` style). A
grid that scrolls (more rows than `min_rows`) reports `first_visible_row`, and
a filling `multiline` `first_visible_line`: the row or line at the top of its
scroll as of the last frame (the one nearest the top edge), present only while
the control scrolls (a filling `multiline` whose lines fit its box reports
none); the scroll is applied at the next paint, so take a `shot window` before
reading them (#1609). The same fields come back from `dialog-set`, `dialog-select` and
`dialog-tab`; a greyed Help is refused like any button. `id` is stable (`delete-summary`), `depth` counts from 1, `text` is
a message box's message (null otherwise), and `tab` is the current tab's label
(null for a dialog without tabs). Each button is `{id, label, enabled, default}`
(`id` the folded label, or the one a UI plugin's spec gives; `dialog-click`
takes either). A `modeless` dialog (#1602) has no backdrop: the document under
it takes verbs, keys (while the dialog is not `active`: a press in the table
takes the keyboard, a press in the dialog or any dialog verb gives it back)
and mutating control verbs, which keep it open. A UI plugin's grid is
interactive (a built-in dialog's grid stays read-only, edited by `dialog-set`
alone): its rows select and its cells are typed into. A plugin grid declared with
`commit_command` sends its dialog's command on every cell commit (Enter on a
typed cell, Space or a click on a check cell, `dialog-set` of a cell), whose
ops apply at once; the dialog's grids then show the rows the plugin's state
gives for the moved plan, modal or not (#1610). A plugin `label` follows the
state on every control change, so a `dialog-read` after a `dialog-set` reads
what the plugin says about the new value. A grid control also reports
`selected_row`, `column` (the active cell's) and `editing` (the text typed
into the cell so far, null otherwise); its `column_kinds` may say `check`, a
column drawn as Project's check mark that a click or Space toggles.
Each control is `{name, label, kind, value, text, enabled, visible}`:

- `kind` is one of `text`, `number`, `date`, `duration`, `multiline`,
  `richtext`, `checkbox`, `radio`, `dropdown`, `list`, `grid`, `checklist`, `label` and
  `sample` (read-only like a label: `dialog-set` refuses it, #1609).
  A `multiline` field (#1532) is typed into like a text field, and Enter in
  it is a new line rather than OK; Ctrl+V keeps a pasted text's line breaks.
- A `richtext` field (#1557) is a `multiline` with a toolbar (Bold, Italic,
  Align Left / Center / Right, Bulleted List) and the same editing. Its
  `value` is the canonical markup of `projcore::richtext` (one block per
  line: `<p>` or `<li>`, with `align="center"` / `"right"`, inline `<b>` and
  `<i>`, the escapes `&amp; &lt; &gt;`), its `text` the plain text, and it
  adds `richtext`: `{bold, italic, align, bullets, pending_bold,
  pending_italic}`, the toolbar's state at the caret or selection (`bold` /
  `italic` when every selected character has it; `pending_*` the style a
  bare caret's toggle set for the next typed text). `dialog-set` takes
  markup or plain text (a value is markup only when it starts with `<p ` /
  `<p>` / `<li ` / `<li>`); plugin `values`, a prefill and a refresh carry the
  markup, and a host with no `richtext` draws the kind as plain text.
  `pointer-click {"dialog-richtool":"<field>:<tool>"}` presses a toolbar
  button (`bold`, `italic`, `left`, `center`, `right`, `bullets`), and
  Ctrl/Cmd+B, I, L, E and R do the same from the keyboard with the field
  focused. Typing, Backspace, Delete and paste keep the styles in step with
  the text; typed text takes the style of the character before the caret.
- `value` is typed: a checkbox's is a bool, a number's a number, an item
  control's the selected item's label (or null), and a grid's its rows.
  `text` is what the control shows.
- `radio`, `dropdown` and `list` add `items` (in order) and `selected` (an
  index, or null). A `grid` adds `columns`, `column_kinds` (one of the kinds
  above per column, `text` when the dialog set none, #1532) and `rows`; it
  is drawn as a table (a checkbox column's cells as ☐/☑) and edited by
  `dialog-set` only.
- A control a UI plugin contributed (#1532) carries `plugin: true`; the
  catalogue check (`dialog-catalog-check`) leaves those out, since the
  catalogue lists the built-in fields only.
- A `checklist` (the AutoFilter drop-down's values, #690) has a bool per item
  as its `value`, and adds `items` and `depths`: the items form a tree by
  depth (`(Select All)` at 0 over the values; a year › month › day date
  tree under it), and checking an item checks the items under it, while an
  item with items under it is checked exactly when they all are. `value:
  true`/`false` checks or clears all, `value: [labels]` checks exactly those,
  and `{item, checked}` one item (or `{index, checked}` for a label the tree
  repeats, a day under two months). The overlay draws it virtualised (up to
  10,000 values) and a click toggles an item.

`controls` lists **only the current tab's controls**, because that is what a
person sees. To read a staged value on another tab, `dialog-tab` to it first. A
hidden control on the current tab is listed with `visible: false`.

The rules for addressing:

- A control is found by its visible label, case-insensitively and without its
  `&` accelerator mark or trailing colon (`"&Name:"` answers to `name`), then by
  its `name`. A label two controls share is refused, naming the candidates.
- Buttons are found by label in the same way. `OK`, `Cancel`, `Yes` and `No`
  are ordinary labels.
- A tab is found by its label.
- An unknown control, button or tab is refused, and the refusal lists what
  exists.

`dialog-set` goes through the control's input handler, the one the overlay's
editable widgets call too (#649). A click on a text, number, date or duration
field focuses it; a click toggles a checkbox, picks a radio or list item, or
steps a dropdown to its next item; the tab strip switches tabs. A focused
list's choice also moves with Up/Down/Home/End (#988). Grids are still drawn
read-only, so only `dialog-set` edits them. (The drawn buttons,
Enter/Escape and `dialog-click` share one press handler.) `dialog-set`
refuses a disabled or hidden control, a control on another tab, a label, and a
value of the wrong shape: a checkbox takes a bool, a number a finite number,
and an item control one of its items (or `{index}`, the item's position). A number field also takes the start of
a number while it is typed (empty, a sign, a trailing point); the owner
parses it on OK. Dates and durations are staged as text: the owner checks them
on OK, and an OK the owner refuses leaves the dialog open with its staged
values. A disabled button refuses `dialog-click`.

Staged values stay in the dialog until an accept button (OK, Yes) hands them to
its owner, which applies them as one undo step. Cancel and No drop the dialog,
and its staged values with it. Apply hands them over and stays open.

While a dialog is open on the active tab:

- **Keys go to the dialog first**, before the tab list, KeyTips and every
  Project key path. Enter presses the default button and Escape the cancel
  button. Tab and Shift+Tab move the focus through the editable widgets on
  the current tab. The focused widget takes the rest: typed characters and
  Backspace edit a field (a character a number field refuses changes nothing
  and says why in `status`), Space toggles a checkbox, and Up and Down step a
  radio group or dropdown. Ctrl and Alt chords are swallowed and edit nothing,
  so `key` and `type` drive the widgets the way a person does.
- **Pointer verbs are refused** with `a dialog is open: <title>`: `click-cell`,
  `drag`, `fill-drag`, `save-as`, `ribbon-click`, `select-chart`, `focus-field`, `title-tab`,
  `tab-select`, `proj.new`, `backstage {open}`, `backstage-close`, `close-tab`,
  `close-window`, `selection-set`, `enable-editing` and `edit-anyway`.
- The state reads `dialog: <id>` (`none` on every surface when nothing is open),
  and `app_state` reads `Edit` on a tab that was `Ready`.
- A control-pipe edit, reload or save of that Project dismisses its dialogs
  unapplied, as it cancels a prompt. The exception is a close prompt
  (`save-on-close`, #629/#630): while one is open on any tab, `proj.open`,
  `proj.save`, `proj.reload` and every edit are refused with
  `a dialog is open: <title>`, so the question cannot vanish under itself.

### Menus

A menu is app state, like a dialog, drawn from the same model the harness reads
(#397). One opens through the opener its pointer gesture uses, and an item is
clicked through the item's own click handler, the one the drawn item calls.
Menus open today:

- **the task-row menu** on a Project: right-click a row's table cells (not its
  Gantt bar). It selects the row as a left click does, committing an open cell
  edit, and lists Project's Gantt Chart row menu in Project's order;
- **the Gantt bar menu** on a Project (#1207): right-click a task's bar (the
  drawn bar or milestone diamond, not the chart beside it), or `menu-open
  {"target":{"bar": <task uid>}}`. It selects the task's row as the row menu
  does, then lists Format Bar Styles..., Format Bar..., Information...,
  Notes..., Add to Timeline and Hyperlink...; the Format items and Add to
  Timeline are drawn greyed (no dialog yet), and the rest run the row menu's
  commands and need a real task;
- **the column heading menu** on a Project (#1208): right-click a heading of
  the entry table, or `menu-open {"target":{"column": "<heading>"}}`. It
  commits an open cell edit, selects the column over the shown tasks (the
  cursor on the first, the range to the last; one task is just its cell, no
  task the entry row), and lists Project's column menu: Cut, Copy and Paste
  run Ctrl+X, Ctrl+C and Ctrl+V over that selection; Paste Special..., Wrap
  Text, Insert Column, Hide Column, Font..., Text Styles..., Field Settings,
  Custom Fields and Data Type are drawn greyed (Data Type with no submenu);
- **Set Baseline's split menu**: the lower half of Project › Schedule › Set
  Baseline (`Set Baseline...`, `Clear Baseline...`);
- **the sheet ribbon's Sort & Filter drop-down** (#1018): Home › Editing. Six
  items (Sort A to Z, Sort Z to A, Custom Sort..., Filter, Clear, Reapply),
  each running the Data tab's matching act (Custom Sort... is Data's Sort). `menu-open
  {"target":{"ribbon":["Home","Editing","Sort & Filter"]}}` or `ribbon-click`
  on the button opens it; `ribbon-click` on an item opens it and clicks it;
- **the document menu** (Cut, Copy, Paste, Keep Source Formatting, Keep Text
  Only, Paste Special…, Bold, Italic, Underline, New Comment): right-click a document body. It never opens on a sheet or a
  Project, and `menu-open {"target":"document"}` refuses on both;
- **the ribbon menu** (#590): right-click the ribbon's tab strip or body, or
  `menu-open "ribbon-bar"`. One item, Collapse the Ribbon, ticked while the
  ribbon is collapsed; it toggles exactly as Ctrl+F1 and the chevron do, on
  document, sheet and Project tabs;
- **the cell menu** on a sheet (#690, #691): right-click a cell. A cell outside
  the selection is selected first (no link followed; while a formula or a range
  field is pointing, nothing moves). It lists Cut, Copy, Paste, Paste Special…, the Filter and
  Sort submenus, New Comment and Pick From Drop-down List..., each a sheet
  command as the ribbon runs it;
- **the pick list** on a sheet (#665): Alt+Down, the cell menu's Pick From
  Drop-down List..., or `menu-open "pick-list"`. One item per distinct text of
  the column's block, sorted, nothing highlighted until Down (Enter then enters
  the highlighted one); the menu scrolls and holds at most 10,000 entries;
- **the Flash Fill Options menu** on a sheet (#666): the ⚡ button by the last
  filled cell, or `menu-open "flash-fill"` while the fill stands. Undo Flash
  Fill, Accept suggestions, Select all N blank cells, Select all N changed
  cells;
- **the Mailings tab's drop-downs** on a document (#628): Start Mail Merge,
  Select Recipients, Insert Merge Field (the attached list's columns), Rules,
  Finish & Merge, and the Preview Results record box (the attached rows).
  `menu-open {"ribbon": ["Mailings", "Write & Insert Fields", "Insert Merge
  Field"]}` opens one. Commands Word has that are follow-ups are drawn
  disabled, and their tip says so;
- **the Layout tab's drop-downs** on a document (#649): Layout › Page Setup's
  Margins, Orientation, Size, Columns, Breaks, Line Numbers and Hyphenation. A
  press anywhere on the button opens its menu, and so does its KeyTip (Alt, P,
  O opens Orientation; Size is `SZ` and Line Numbers `LN`, which wait for their
  second letter). `menu-open {"ribbon": ["Layout", "Page Setup", "Margins"]}`
  opens one. The items follow Word, with its separators and the Breaks menu's
  `Page Breaks` / `Section Breaks` headings; the current choice is `checked`
  (the caret section's margins, orientation, size, columns and line numbers,
  and the document's hyphenation). Manual starts the
  Manual Hyphenation walk (the `manual-hyphenation` dialog: Yes, No, Cancel).
  Custom Margins... and More Paper Sizes... open the
  `page-setup` dialog, More Columns... the `columns` one, and Line Numbering
  Options... the `line-numbers` one, Hyphenation Options... the `hyphenation`
  one;
- **the Design tab's Page Color and Watermark** (#651): drop-downs whose press,
  or KeyTip (Alt, G, P, C and Alt, G, P, W), opens the menu;
  `menu-open {"ribbon": ["Design", "Page Background", "Page Color"]}` opens
  one. Page Color has `Theme Colors` and `Standard Colors` headings over ten
  colours each, then No Color, More Colors... (the `more-colors` dialog) and
  Fill Effects... (`fill-effects`); the document's solid page colour, or No
  Color, is `checked`. Watermark has Word's gallery under `Confidential`,
  `Disclaimers` and `Urgent` headings (each text diagonal, 1, and horizontal,
  2), then Custom Watermark... (`watermark`) and Remove Watermark; the
  watermark the document shows is `checked`. Page Borders (Alt, G, P, B) is a
  button that opens `page-borders`.

| Verb | Args | Reply |
|---|---|---|
| `menu-open` | `{target}`: `"document"`, `"cell"` (a sheet's cell menu over the selection: Cut, Copy, Paste, Paste Special…, the Filter and Sort submenus, New Comment, Pick From Drop-down List...; #690, #691, #665), `"flash-fill"` (the Flash Fill Options button's menu: Undo Flash Fill, Accept suggestions, Select all N blank cells, Select all N changed cells; an error when no fill stands, #666), `"pick-list"` (Pick From Drop-down List over the selected cell, as Alt+Down opens it: the column block's distinct text entries, sorted; an empty list is an error naming why, #665), `{"cell": "D7"}` (a right-click on that cell: outside the selection it selects it first, then the cell menu), `{"row": <task uid>}` (`{"row": null}` is the entry row below the last task; a press inside the selected range keeps the range and the cursor, and the menu is still the clicked row's: its task items select that row before they run, its range items act on the range; #1213), `{"bar": <task uid>}` (a right-click on that task's Gantt bar, pressed where the bar is drawn now; #1207), `{"column": "<heading>"}` (a right-click on that entry-table heading, any case, pressed where it is drawn now; #1208), `{"filter": "<heading>"}` (the heading's AutoFilter arrow, #1533: the drop-down is Project's popup, the `project-filter-menu` dialog drawn under the arrow: the reply, like `menu-read`'s while it is open, is `{open, target: {filter}, items, highlight, depth, toolbar, controls, buttons}`; `items` are the menu rows in order, with a `{separator: true}` entry where a rule is drawn, `submenu` `[]` on Group by and Filters (none is built), `icon` on the sort rows; `controls` is the value list and `buttons` are OK and Cancel; `dialog-read`, `dialog-set` and `dialog-click` drive the same dialog, and `dialog-read` reports `popup: true` and, on a popup's rows, button `icon`, `submenu` and `separator`), `{"ribbon": [tab, group, command]}` (on a sheet: Paste's gallery, Fill, Clear, Find & Select, Sort & Filter; on a document: Paste's menu, #753), `{"grid": "fill-options" \| "paste-options"}` (the button a fill or a paste left, #707) or `{"grid": "error-check"}` (the error smart tag beside a flagged active cell: its heading, then what the rule offers, Ignore Error and Edit in Formula Bar; an error when the selected cell is not flagged, #675) or `{"qat": "qat-undo"}` (the Quick Access Toolbar Undo arrow on a document or sheet tab; #619, #1149), `{"qat": "qat-redo"}` (a sheet tab's Redo arrow; #1149), `"ribbon-bar"` (the ribbon's right-click menu: Collapse the Ribbon, ticked while collapsed; #590) | the menu, as `menu-read` |
| `project-overlay {}` | the UI plugins' overlay shapes for the active Project's chart (#1532): `{count, shapes}`, each shape `{kind, ...}` (`polyline`/`dashed` with `points`, `arrow` with `from`/`to`, `bracket`, `rect`, `text`), colours as `#RRGGBB`, coordinates in chart pixels (x from the scale's origin, y from the top of the first row). Empty without a UI plugin |
| `menu-read` | `{}` | `{open: true, target, items, highlight, depth}`, or `{open: false}`; `highlight` is the index of the item Up/Down have highlighted, or null; `depth` is the submenu level the menu sits at (0 where it opened, +1 per submenu entered in its place; #591) |
| `menu-click` | `{label}` among the top-level items, `{path: [labels]}` through submenus, or `{index}`: the top-level item at that 0-based index, separators and headings not counted, for labels that repeat | `state` after the item's handler; the menu closes first |
| `menu-close` | `{}` | `state`, as Esc leaves it |

Each item is `{id, label, enabled, checked, key_tip, submenu}` (`submenu` null
or the submenu's items), a separator `{separator: true}` and a section heading
`{heading}`. An item with no command behind it yet is drawn greyed and read
`enabled: false`, so the order stays Project's: on the row menu those are
Paste Special..., Text Styles..., Font... and Add to Timeline. Fill Down
needs a range of two or more shown rows over a column other than ID, and
Clear Contents any task row, not the entry row (#1213); both act on the
range, as Cut, Copy and Paste do. The rest follow the row: Scroll to Task,
Inactivate Task, Manually/Auto Schedule, Assign Resources..., Information...
and Notes... need a real task, Delete Task any task row (a blank one too), and
Cut, Copy, Paste and Insert Task any row, the entry row included. `checked`
is the clicked row's task state (Inactivate Task, its mode): the ribbon's
pressed state, except over a kept range, where the cursor may be on another
row. Delete Task deletes the row the menu was opened on, whatever column the
cursor is on; a summary asks first, in the `delete-summary` dialog.

- **the Header, Footer and Page Number drop-downs** (#641, #650), on Insert ›
  Header & Footer and on the contextual Header & Footer tab. Header and Footer
  list the `Built-in` designs (Blank, Blank (Three Columns)), then Edit and
  Remove. Page Number lists Top of Page, Bottom of Page, Page Margins
  (#767) and Current Position, each opening a
  submenu of designs (`menu-click {"path": ["Bottom of Page", "Plain Number
  2"]}`; the pointer opens a submenu in the menu's place), then Format Page
  Numbers... (the `page-number-format` dialog) and Remove Page Numbers. The contextual tab's
  Header from Top and Footer from Bottom boxes open a menu of distances, the
  current one `checked`, and Custom... (the `hf-distance` dialog).

- **the Undo drop-down** (#619), on the Quick Access Toolbar of a document
  tab: the undo steps' names, newest first (`Bold`, `Typing "two"`, `Enter`,
  `Typing "one"`), at most 100. Typing is named by its text (shortened to 30
  characters with `…`), a command by its name; Backspace and Delete of single
  characters read `Delete`; deleting a selection, joining paragraphs and any
  other edit with no name of its own read `Edit`. The
  item at index `k` undoes `k + 1` steps, back to and including it; Redo
  then brings them back one at a time. With nothing to undo it lists one
  disabled `Can't Undo`. Two steps can share a name, so pick those with
  `menu-click {"index": k}`. A Project tab has no list.

- **a sheet's Undo and Redo drop-downs** (#1149): the Undo list names each
  step as Excel does, newest first: `Typing 'abc' in A1` (`in A1:B3` for a
  Ctrl+Enter, `in A1:A3,C5` over several areas; text past 40 characters
  shortened with `...`), `Fill`,
  `Paste`, `Clear`, `Insert Cells`, `Delete`, `Bold`, `Font`, `Sort` and the
  other commands by their Excel names. The Redo list (`{"qat": "qat-redo"}`,
  refused off a sheet tab) lists the steps Redo would redo, the next one
  first, and its item `k` redoes `k + 1` of them. Either pick is one action;
  with nothing to list, one disabled `Can't Undo` / `Can't Redo`, as both
  lists show in the cell editor (a pick would drop the typed entry) and
  under a bar that takes the keys (rename, comment, conditional-format,
  row-height, Find), where the buttons do nothing either.

A press on a split button's arrow or a drop-down button while its own menu is
open shuts the menu, as in Office; the harness's `menu-open` always opens.

`state` has `menu`: null, or `{target}`. The menu opens at the target's drawn
position when the last frame drew it, else in the middle of the window; either
way it keeps itself inside the window.

Refusals change nothing, and each names what it refuses: `menu-open` under a
dialog, a `row` off a Project tab, an unknown uid, a task hidden under a
collapsed summary (there is no row to right-click), a `bar` off a Project tab,
for an unknown uid, a hidden task, a task with no bar (a blank row, or no
schedule result) or a bar scrolled out of the Gantt's view (it reads the frame
on screen, so `shot window` after a scroll), a `column` off a Project tab,
for an unknown heading (the reply lists them) or a heading scrolled out of
the table's view (read from the frame on screen too), a ribbon command that
has no menu, `"document"` on a Project, `"cell"` off a sheet, and an unknown
target; `menu-click` with no
menu open, on a disabled item, an unknown or ambiguous label, a heading, or an
item that opens a submenu; `menu-click` and `menu-close` under a dialog;
`menu-open` and `menu-click` while File (the backstage) or the more-tabs list
is open, since the window draws no menu then;
`menu-close` with no menu open. `menu-click` also refuses when the menu no
longer fits its target: a row menu whose task is no longer the selected one,
a column menu whose column is no longer the cursor's, or the document menu on
a Project.

A menu belongs to the moment it opened in. What moves on from it closes it:
another tab, the backstage, a command run from anywhere, a control-pipe verb
that edits, reloads, saves or focuses the plan, and every harness verb that
stands for a press outside the menu (`click-cell`, `drag`, `fill-drag`,
`border-drag`, `office-clipboard` (not `read`),
`save-as`, `select-chart`,
`focus-field`, `ribbon-click`, `title-tab`, `close-tab`, `selection-set`,
`open`, `backstage` open and close (not `read`), `backstage-close`,
`inspect` with `remove`,
`theme-set`, `ask-on-close`, `autorecover`, `keep-drafts`, `agent-control`, `user-name`,
`autocorrect`, `trusted-clear`,
`open-draft`,
`enable-editing`, `edit-anyway`, `close-window`, `window-new`, `window-select` and the
`dialog-*` drivers), which closes it first and then goes on, as the press
would. Reads leave it open.

While a menu is open it takes every key. Down and Up move its highlight over
the items that can run (past separators, headings and disabled items, wrapping
at the ends; from none, Down takes the first and Up the last). Enter runs the
highlighted item: an item with a submenu opens it in the menu's place with its
first item highlighted, and with nothing highlighted Enter closes the menu.
Right opens the highlighted item's submenu the same way; Left and Esc back out
one level, and Esc closes the menu at the level it opened on. A bare character
equal to an item's one-character key tip runs that item like Enter, and any
other character is swallowed; a modifier chord and any other key close the
menu and are spent, Tab included. None reaches the document or cell under it.
A press outside the menu closes it too.
A split button's KeyTip opens its menu with nothing highlighted, as a
drop-down's does, and the next letter is the menu's (Alt, R, B, then B or L,
#1212); a split's item letters are no KeyTips of the tab.
`project-menus.uit` drives the opening and clicking; `menu-keys.uit` drives
the keyboard.

### Headers and footers

Header/footer editing (#640, #641) acts on a section: the one under the body
caret when it starts, the one a double-clicked page belongs to, or the one
Previous and Next move to. A section with no header of its own edits the one
it inherits ("Same as Previous"); Link to Previous gives it its own copy.
While a header or footer is open, the contextual **Header & Footer** tab shows
(KeyTip `J`) and is selected; leaving selects Insert.

| Verb | Args | Reply |
|---|---|---|
| `hf-state` | `{}` | `{editing}`, and while editing `kind` (`header`/`footer`), `section` (1-based), `variant` (`default`/`first`/`even`), `label` (Word's tab label: `Header -Section 2-`, `First Page Footer`, `Odd Page Header`, …), `same_as_previous`, `part`, `text` (its paragraphs, one per line), `show_document_text` and `page_numbers` (placed page numbers in it); always `different_first_page`, `different_odd_even`, `header_from_top` and `footer_from_bottom` (inches) for the target section, and `margin_frames`: each frame of framed header/footer paragraphs (a Page Margins number, #767) the last Print Layout frame drew, one entry per frame (adjacent paragraphs with the same `w:framePr` share one), page by page, header first, with `page` (0-based), `area`, `x`, `y`, `w`, `h` and `page_w` in inches from the sheet's top-left corner, and `side` (`left` or `right` when it lies wholly in that side margin, else `text`). It reads probes, so `shot` first after a verb that moves it |
| `frame-double-click` | `{index}`: a frame of header/footer paragraphs by its index in `hf-state.margin_frames` (#767) | `{x, y}`: a real double-click at the middle of the frame as last drawn, through gpui's hit testing (refused unless it is drawn and its middle is in the document's viewport; `shot` first). A read-only frame opens its area for editing; an editable one keeps the caret, and neither lets the press reach the page under it, whose body would close the open area |
| `page-double-click` | `{page, area}`: 0-based print-layout page, `header`, `footer` or `body` | `hf-state` after the page's own double-click handler: a header or footer area edits that page's section and variant, the body leaves header/footer editing (a single click in the body no longer does) |

`page-double-click` refuses under a dialog and for a page the document does not
have. `word-header-footer.uit` drives these over a three-section document.

### Regions

`window`, `grid`, `chart-panel`, `cell:B3`, `cell:A1:C5`, `chart:0`,
`picture:<index>` (a floating picture's piece in the scrolled cells, by its
index in drawing order, #2228; the whole piece, which may run past the view,
and an error when that piece is not drawn), `gantt`,
`bar:<id>` (for example `bar:3`), `project-heading:<heading>` (for example
`project-heading:Duration`), `project-heading-arrow:<heading>` and
`project-heading-edge:<heading>` (a heading's AutoFilter arrow and resize zone,
clipped as the heading is; #1533), `project-hbar-table`, `project-hbar-chart`,
`project-vbar`, `project-timeline`, `project-timeline-box-left`,
`project-timeline-box-right`, `project-timeline-grip`, `project-split`, `gallery`, `ribbon`,
`ribbon-flyout`, `ribbon-group:<index>`, `ribbon-launch:<group title>`,
`gallery-more:<gallery id>`, `ext-ribbon-cmd:<command id>`, `ribbon-cmd:<command id>`, `bs-ext:<page id>`,
`ext-page-close:<page id>`, `ext-page-show:<page id>`, `title-tabs`,
`tab-prev`, `tab-next`, `tab-more`, `tab-more-item:<index>` (the last exists while
the more-tabs list is open), `tab-chip:<index>` — a visible title-bar chip by
absolute tab index; absent while the chip is scrolled out of the strip. `gantt`
is the visible Project Gantt chart body,
excluding its header, divider and vertical scrollbar; `bar:<id>` addresses a task by
displayed ID. `project-heading:<heading>` is an entry-table column heading, named
in any case (`project-heading:resource names` too), clipped to the table pane's
columns and an error once it is scrolled wholly out of them (#1208). The `project-hbar-*` and `project-vbar` regions are the Project tab's three
scrollbar strips: under the table, under the chart, and down the right edge of the rows.
`project-timeline` is the Timeline pane above the Gantt view, and is an error while
View > Split View > Timeline has it hidden; `project-timeline-box-left` and `-right` are the 6 px strips on the view box's edges (a drag zooms the chart so the box's span fills it) and `project-timeline-grip` the strip under the pane (a drag sets its height, a double-click restores it; #1535). `project-split` is the draggable bar
between the entry table and the chart; its drags show in the `table_w` and `gantt_w`
state entries. `gallery` is the Home ribbon's Styles gallery well on a
document tab, and is an error while another ribbon tab, the Backstage or a
collapsed ribbon hides it. `ribbon` is the ribbon body (the groups of the tab
shown), `ribbon-flyout` a collapsed group's open flyout (#1020), and
`ribbon-group:<index>` group `index` of the tab shown as it is drawn: in place,
or its collapsed button (a `pointer-click` there opens or shuts its flyout).
`ribbon-launch:<group title>` (for example `ribbon-launch:Number`, the title
matched without regard to case) is the dialog launcher of the group with that
title on the tab shown, while the group is drawn in place (#1164): a sheet
group's (↘), a document or Project group's (⤢), a UI plugin's group's
included (#1669). It is an error when the group draws no launcher, and when the
group is not drawn in place (collapsed into a flyout, or on another tab).
`gallery-more:<gallery id>` (for example `gallery-more:fixture.wide`) is the
More button of a UI plugin's swatch gallery drawn in place with more tiles
than it shows (#1823); a click opens the whole gallery as a flyout. It is an
error when the gallery draws no More button in place.
`ext-ribbon-cmd:<command id>` (for example `ext-ribbon-cmd:fx.reply`) is a
command of an extension's ribbon (#1870): its button, a split's upper half
or a drop-down, drawn in place or in an open group flyout, or a gallery
tile drawn in place; an error while it is not drawn (another tab, a
collapsed group whose flyout is shut, a collapsed ribbon).
`ribbon-cmd:<command id>` (for example `ribbon-cmd:bold`) is any ribbon
command (#1869): the document's and Project's by `rs::Cmd::id`, the sheet's
by `SheetCmd::id`, a gallery by its id, an extension's and a plugin's too;
a split is the whole split. It is drawn in place or in an open flyout, and is
an error while it is not drawn. A command drawn twice (a swatch gallery in
place and in its More flyout) is the first one on screen. A `pointer-move`
there and a real F1 open the command's page (`docs/claude/help.md`).
`bs-ext:<page id>` (for example `bs-ext:fx.account`) is an extension tab's
File rail entry (#1923), an error while File is not up on that tab;
`ext-page-close:<page id>` is the test extension's File page's Close tab
button, where it last painted, and `ext-page-show:<page id>` its Show button,
which opens the other page through `ext::ShowBackstagePage` (#2204;
`docs/claude/suite-extensions.md`).
`filter-button:<column>` (for example
`filter-button:B`) is the AutoFilter button on that column's header cell
(#690), an error while the sheet has no filter there or the button is
scrolled out of view; `shot` it before a `pointer-click` so the click lands
on the frame that drew it. `backstage-content` and `backstage-rail` are the File
screen's scrolling content pane and its left rail (#1028), an error ("the File
screen is not open") while File is closed. `doc-line-start:K` and `doc-line-end:K` (or `:K:R` for visual row R, counting from 0) are a point on top-level body paragraph K's row, at the row's vertical middle: the left edge of its first painted piece (word, tab, field, picture, equation) or the right edge of its last plus 4 px. `doc-line-end` is in the blank area just past the row, so a drag can start there, and a bare `doc-line-start` sits on the first piece. In `pointer-drag`, `offset` moves only the `to` point. A row with no painted piece is not counted, so `:K:R` counts only rows that drew one (#1472). `qat-undo` and `qat-redo` are the
Quick Access Toolbar's Undo and Redo buttons, `qat-undo-arrow` and
`qat-redo-arrow` their split arrows (#1149); a sheet tab draws both arrows, a
document tab the Undo one. `shot` before a `pointer-click` there too. Inside a
border assertion the `cell:` may be dropped — `border A1:C5 solid` — because an
assertion about a selection should read like the selection.

**The app answers where a region is; the harness takes the picture.** Only the
layout knows where the grid starts, where `A1` is at this scroll position, or
how big a chart card became, so the app answers the `rect` verb in physical
desktop pixels and the harness crops its capture to that. A harness that
computed "the grid starts 120px down" would break on a ribbon change and would
have to be corrected for DPI.

Geometry and pixels are read from a **settled** frame. A verb only marks the
view dirty, so when its reply goes out the frame that shows what it did has not
been laid out yet; the driver reads the frame counter, sends its verbs, then
waits for `rect` to report a higher one before capturing.

**A partly visible region is refused, except for Project bars and cells.** Both
sides of the crop enforce this, because a half-visible edge is the one failure
mode a pixel assertion cannot notice by itself: the picture is a perfectly good
picture, the probe reads a perfectly good line, and the verdict is about the
wrong pixels.

- The app refuses `rect` for a range whose row or column is cut by the edge of
  the grid — `column C is only partly in the grid's view; scroll it fully into
  view first`. Its border is not drawn where a probe would look for it, so
  there is no honest answer to give.
- The harness clamps a crop that runs off the *window* (there are still pixels
  worth filing as evidence) but records which edges it moved, and a border
  assertion then refuses those edges rather than reading the window's frame as
  if it were the region's. That refusal is an **ERROR**, not a FAIL: nothing was
  learned about the app, so the case stops there instead of carrying on and
  reporting the same geometry as half a dozen more failures. The same goes for a
  region too small to read an edge of at all.

Project `bar:<id>` regions are one exception: long bars commonly extend beyond
the chart, so the app returns their visible part, clipped to the Gantt chart
viewport in both axes. An entirely outside bar or a task row that is not rendered
is refused. A screenshot of a clipped bar records that visible part; its crop
edge may be the pane edge, not the bar's actual edge. Use a fully visible bar for
a border assertion. Window-edge clipping still follows the harness rule above.

Project `cell:B3` regions likewise return the visible part of one entry-table
cell, clipped to the table pane in both axes. Entirely hidden or unrendered cells
are refused, as are Project cell ranges. Use a fully visible cell for a border
assertion: a clipped crop edge can be the table pane edge instead of the cell border.

### Colours

`teal`/`brand` (`#2AA79B` — the selection ring and the pointed range's dashes),
`blue` (`#4472C4`), `purple`, `green`, `white`, `black`, or any `#rrggbb`.
`amber` (`#D9642C`) is the Project critical-path bar and mirrors `GANTT_CRIT`.

**Name the colour when you mean "no selection here."** An expectation with no
colour asks "is there *any* line here", measured against the region's own
background — and an ordinary cell has the sheet's gridlines along two of its
sides, so `no border H20` fails on a perfectly ordinary cell with `solid (100%
of 61px) #d9d9d9`. That is the truth about the picture, but not what the test
meant. `no border H20 teal` is. The nameless form still earns its keep for a
region that should be blank — a fill preview that must not have been drawn, say.

### Two things learned by making the cases fail

Each of the committed cases was verified by reverting the fix it guards and
watching it go red. Two of them turned out to bite through something other than
what they looked like they bit through:

1. **`assert cells unchanged` is what catches the auto-fill regression**, not
   the pixels. Under a sweep that fills, `assert no fill preview` and `assert
   dragging is false` both *pass* — by the time the case asks, the fill has
   committed and cleared `fill_preview` again. An armed fill shows in
   `fill_preview`; a fill that *ran* shows only in the cells. Drop the
   `snapshot`/`cells unchanged` pair and the case goes green on the very bug it
   was written for.
2. **A state assertion can be the only thing holding a pixel case up.** With a
   formula pick wrongly counted as point mode, `picking` flips but `border
   A1:B4 solid #2f6fdb` still passes — a dashed border needs a multi-cell
   selection or a range-field preview, and a half-typed `=SUM(` in E2 has
   neither, so no dashes are ever drawn to be seen.

Assert the state *and* the picture. Either alone has a way to be quietly right.

## Typing into every input (`inputs-typing-*.uit`, #1029)

Every dialog the suite builds is in a catalogue,
`suite/docxy/src/dialog/catalog/entries.rs`: its id, the fixture and the steps
that open it the way a person does, and every editable control with its kind,
tab, a sample value and what OK shows. A `DialogId` can only be made there and
`Dialog::message` takes one, so every dialog carries a catalogued id; a new
dialog that reuses another's id is caught by review, and by
`dialog-catalog-check` where a case opens it. The
`inputs-typing-*.uit` cases are **generated** from it (one file per group of
dialogs, each well inside the sweep's per-script timeout), and
`cargo test inputs_typing_case_is_current` (from `suite/`)
fails when a checked-in file differs; `UPDATE_INPUTS_TYPING=1` rewrites them.
Do not edit them by hand.

A test is one field and one step, named `<surface> <dialog>/<field>: <step>`:
`focus by click`, `focus by Tab`, `types`, `edits` (Backspace, Delete,
arrows, Home, End), `select-all replaces`, `pastes`, `copies`, `OK applies`,
`Escape cancels` and, for a number field, `refuses invalid`; a dropdown gets
`focus by click` and `Up and Down step`; and each dialog a
`<surface> <dialog>: matches the catalogue` test, which runs
`dialog-catalog-check` on it. While the dialog under test is open every key
is `real-key` or `real-type` and every focus a real click or Tab: no
`dialog-set`, `dialog-click`, `dialog-tab`, `key` or `type`
(`the_cases_drive_an_open_dialog_with_real_input_only` checks the generated
files). The steps that set the document up and open the dialog come before it
and may use handler verbs (`ribbon-click`, `menu-click`, a parent's
`dialog-click`), as may the checks after it closes. A field broken one way fails only that step's test, so
`expected-failures.txt` can list it without hiding the rest.
`inputs-typing-themes.uit` types into one field of each kind under the dark
and the light theme. The sweep's transcripts read as a table of surface,
dialog, field, step and result with `python3 scripts/inputs-typing-table.py
<sweep run dir>`.

The inputs outside dialogs (the formula bar, Find, the ribbon's font boxes,
the comment editor, Backstage's fields, Project's grid, the terminal editors'
prompts) are listed in `suite/docxy/src/inputs.rs`, each with the issue that
types into it. The sheet's are typed into by the hand-written
`sheet-inputs-typing.uit` (#1200) and the document's by
`doc-inputs-typing.uit` (#1201), in the same one-input-one-step shape, and
the sheet tab's rename and File > Info's Title, Tags and Author (#1364) by
`backstage-inputs-typing.uit` (#1202), which also pins why Save As's file
name is not typed into: it is the OS's file dialog. Project's grid
cell editor is typed into by `project-inputs-typing.uit` (#1203); Task >
Information... is the catalogued Task Information dialog (#1368). The terminal editors' prompts are typed into by the
`terminal-*-inputs-typing.uit` cases (#1204), which run the editor itself;
see [Terminal editors](#terminal-editors-terminal-uit-1204). See
`qa/inputs-typing.md`.

## Terminal editors (`terminal-*.uit`, #1204)

docxy, xlsxy and yppxy are terminal programs, so a person types into them
through a terminal. A script whose first line (comments aside) is

```text
terminal <docxy|xlsxy|yppxy> [args...]
```

is run by the harness against that editor instead of the suite
(`uiharness/src/term.rs`). Each `open` (`open copy:` included) starts the
editor afresh on the file, with the header's args before it, in a
pseudo-terminal of 120x40 (`uiharness/src/pty.rs`: a ConPTY on Windows,
`openpty` on Linux and macOS). Its working directory is the file's folder,
so a case can type a path relative to it. Its config roots (`APPDATA`,
`LOCALAPPDATA`, `XDG_*`, `HOME`, `USERPROFILE`) point into the run's
sandbox, the agwinterm variables are dropped (#697) and `TERM` is
`xterm-256color`. The harness then connects to the control server every
editor serves, at `<sandbox>/term-<n>/{appdata,config}/<app>/ctl/`, and
keeps that one connection open for the session (`ctlcore::client::Conn`).

The host handles three verbs itself; every other `call` is the editor's own
verb, which a case uses only to read results:

| Verb | Does |
|---|---|
| `real-key {"key":k}` / `{"keys":[…], "times":n}` | writes each key's terminal bytes (`uiharness/src/termkeys.rs`) one key at a time, and after each waits until the editor has handled one more key press and drawn a frame after it; replies `{keys}` |
| `real-type {"text":…}` | the same, one key per character (`\n` is Enter, `\t` Tab) |
| `pointer-click {"input":id}` | reads where the field was drawn (`field-read`'s `at`) and writes a left press and release there in the SGR mouse encoding, waiting for the click as for a key; replies `{input, col, row, clicks}`. A field not on screen is an `ERROR` |

What each editor answers to `field-read` is `ctlcore::field`: with
`{"input":id}`, the field's `value`, `focused`, `caret` and `selection` in
chars (`null` while it is not open), `at` (`{col,row}` of its first
character as last drawn), `kind` (which prompt of a shared field is open),
and the counters below; with no `input`, the counters and the editor's
input ids. `keys`, `clicks` and `frames` count the key presses, mouse
button-downs and frames the event loop has handled; `dirty` is the
document's unsaved state.

**Which bytes.** On unix the bytes are an xterm's (`0x01`-`0x1A` Ctrl+letter,
`0x7F` Backspace, `ESC [ 1 ; 2 C` Shift+Right, `ESC x` Alt+x). On Windows
crossterm reads console input records, and plain bytes leave conhost to
guess (is `0x08` Backspace or Ctrl+H? is a lone `ESC` the Escape key?), so
the harness writes what Windows Terminal writes, win32-input-mode
(`ESC [ Vk ; Sc ; Uc ; Kd ; Cs ; Rc _`, once down and once up), which
conhost turns into exactly that key. A Ctrl+letter record carries the
letter, not its control code: given a control code, crossterm asks the
foreground window's keyboard layout which letter the key is, and with a
Cyrillic layout in front Ctrl+F arrived as Ctrl+'а'.

**Waiting.** A key's wait is on the editor's own counters: the step polls
`field-read` until `keys` has moved, then until `frames` has moved past
that, so the next read sees what the screen shows. A key the editor never
handles is an `ERROR` naming it, after 10 s; one the terminal turned into
more than one press is an `ERROR` too.

**The start-up query.** docxy and xlsxy ask the terminal at start which
image protocol it speaks (ratatui-image's `Picker::from_query_stdio`). Its
reader thread reads stdin until it sees the answer to `ESC [ 5 n`, and when
nobody answers it outlives its 1-second timeout and swallows typed keys. The
thread draining the terminal's output therefore answers `ESC [ 5 n` with
`ESC [ 0 n` and `ESC [ c` with `ESC [ ? 6 2 c` as they appear (on Windows,
conhost answers what it understands itself and passes on only the rest).

**What a terminal script may do.** `open`, `call`, `call-error` and
`assert reply.<path> is …`; a step that needs the suite's window or state
(`click`, `shot`, `assert border`, a state key) is refused when the script
is parsed. A script runs one command line, so the vim `:` lines, which need
`--vim`, have scripts of their own (`terminal-docxy-vim-inputs-typing.uit`).

**Binaries.** `uiharness run` finds the editor beside itself (the
workspace's `target/<profile>/`); `--term-bin DIR` names another directory.
`scripts/ui-linux-sweep.py` asks for the suite only when a suite script
runs and for each editor only when a script drives it, and the
`ui-sweep-linux` job builds them beside uiharness.

**The clipboard is not sandboxed.** The editors write the OS clipboard (Ctrl+C
in a document does), so a local run can replace what is on it.

## The isolation guarantee

**A harness instance cannot write to the installed app's config.** This is the
requirement the harness is built around, not a nicety: the suite hot-persists
open documents regardless of whether they were saved, so a test instance sharing
that directory would overwrite documents the user has open.

`--harness` is honoured **only** when `DOCXY_CONFIG_DIR` names a directory that
is not the real config root. `harness::gate` refuses otherwise, and it refuses
in the process that would do the damage — before a listener exists, so the
symptom is the driver's connect timing out and the cause is on the child's exit.
The launcher sets the variable and then trusts that refusal; a second check on
the driver side would be an opinion that can drift from the first.

### The trap that makes isolation look complete when it is not

There are two different path-resolution mechanisms in play:

| Path | Resolved by | Honours `APPDATA`? |
|---|---|---|
| `ctlcore::config_ctl_dir` | reads `APPDATA` directly | yes |
| `dirs::config_dir()` | the Windows known-folder API | **no** |

So setting `APPDATA` for the child isolates the control socket while
`session.json` and the hot sidecars still land in the real profile. That is why
the sandbox is a dedicated variable the app reads itself, and why the discovery
file goes under `<sandbox>/suite/ctl` — derived from the sandbox root — rather
than through `ctlcore::config_ctl_dir`, which would do its own `APPDATA` lookup
and could put the socket in a different sandbox from the session state.

### How it was measured

`%APPDATA%\docxy` was hashed per file and its mtimes recorded — nine files,
including four `hot/tab-N.{docx,xlsx}` sidecars of the user's own open
documents. The full case file was then run. Afterwards the real directory was
**byte-identical and mtime-identical**, and the same writes the app would have
made had landed in the sandbox instead:

```text
target/uiharness-runs/sandbox-<pid>-<timestamp>/docxy/session.json
target/uiharness-runs/sandbox-<pid>-<timestamp>/docxy/hot/tab-0.docx
target/uiharness-runs/sandbox-<pid>-<timestamp>/docxy/hot/tab-1.xlsx
```

That pair is the whole proof: the run *did* persist, and it persisted somewhere
else. A run that simply never wrote would show the same untouched profile and
would prove nothing.

The no-flag build was checked against the same directory: started with no
`--harness` and `DOCXY_CONFIG_DIR` removed from its environment, it used the
real config root as it always has, started **no listener** (`%APPDATA%\suite\ctl`
was never created) and wrote **no discovery file**. Without the flag none of this
runs; the harness is opt-in per process, never a mode a user can end up in by
accident.

The committed cases are also guarded by a unit test that every `open` in them
resolves to something under the harness's own tree — a case that reached into
the user's documents would pass on the machine it was written on and nowhere
else.

## gpui has no window readback — do not go looking for a screenshot API

This costs an afternoon to rediscover, so: **gpui cannot hand you the pixels of
a shipping window.** The three things that sound like they can, and why they
cannot:

| Looks right | Actually |
|---|---|
| `App::screen_capture_sources` | the screen-*sharing* source list — whole displays, not a window |
| `to_image_data` | renders SVG |
| `Window::render_to_image` | behind `cfg(any(test, feature = "test-support"))`, and re-renders the scene to an offscreen texture rather than reading what the compositor put on screen |

The last one is the route macOS now takes, deliberately and only in a build
made for it — see [Capture on macOS](#capture-on-macos). A shipping build
still cannot do it.

On **Windows** the app reports geometry and the harness takes the picture, with Win32
`PrintWindow` (`PW_RENDERFULLCONTENT`) against the test window's HWND, found
from its process id. `PrintWindow` asks the window to draw itself into a device
context, which gets that window alone even when another is in front of it — a
test therefore does not have to own the desktop.

Its weakness is the mirror image: a window drawn by the GPU (gpui uses DirectX)
sometimes comes back blank, because the flag only reaches DWM-redirected
content. When that happens the capture falls back to copying the same rectangle
off the screen, which needs the window visible and unobstructed but always shows
exactly what is there. Which route a capture took is on the `Capture` it
returns, and the CLI prints it (`via PrintWindow` / `via Screen`) — worth reading
when an assertion fails in a way that makes no sense.

There is no image crate in the dependency list either: `uiharness` writes real
PNGs through its own DEFLATE (`deflate.rs`, `png.rs`, round-tripped in tests
against `opccore`'s inflater). Its only dependencies are `ctlcore` and `opccore`
from this repo, `windows` for Win32 capture, `x11rb` for Linux capture, and `gridcore` as a
dev-dependency solely to generate and check the fixture workbook — the binary
itself has no spreadsheet engine in it and wants none, since it reads pixels and
JSON.

### Capture on Linux

The normal Linux build supports screenshots and pixel assertions through X11
`GetImage`. The harness finds the largest mapped client with its suite PID in
the window manager's `_NET_CLIENT_LIST`, reads the client pixels, and translates
the client origin to physical desktop coordinates for cropping. It reports
`via X11 GetImage`. No `harness-capture` build is needed.

Run on an isolated Xvfb display with Openbox so the suite cannot steal your
focus and other apps cannot cover its pixels:

```sh
sudo apt install xvfb openbox x11-utils
(cd suite && cargo build --release)
scripts/ui-linux.py -- cargo run -p uiharness -- run uiharness/cases/sheet-selection.uit
# Exercise capture itself (PID, colors, movement, resize, repaint and occlusion):
scripts/ui-linux.py -- cargo test -p uiharness --test linux_capture -- --ignored
```

The wrapper waits for both the X server and window manager, removes
`WAYLAND_DISPLAY` from the child environment, and stops its command group,
Openbox and Xvfb on exit. The real desktop and config are untouched; the
harness still creates its own config sandbox. The wrapper prints its server
log directory. `--screen`, `--xvfb`, `--wm` and `--logs` override its defaults.
Tools are found on `PATH`, then in `~/.local/bin` for per-user installations.
The virtual display lasts only as long as the wrapped command, so `--keep`
does not keep a suite alive after the wrapper exits. To attach interactively,
wrap a shell and run the harness and attach commands inside that shell.

X11 does not guarantee obscured pixels. The backend refuses an off-screen
client or any overlapping, mapped root sibling above its window-manager frame;
it also refuses blank images and geometry that changes during capture. This
conservatively rejects transparent overlays too. Existing frame waits and
region stability checks still run around captures. TrueColor 16/24/32-bit
pixels are decoded with the server's byte order, row padding and RGB masks;
the returned RGBA alpha is opaque. Native Wayland capture remains unsupported.

#### Sweeping every script

Run each committed script in a fresh suite instance: several assume the
initial tab count or default view settings. Passing files to one `run` does
the same — since #583 it starts an instance per script file, so no file
inherits another file's tabs or view settings. The sweep runner runs each
script that way, each on a private display of its own:

```sh
(cd suite && cargo build --release)
cargo build --release -p uiharness
python3 scripts/ui-linux-sweep.py                                # every script
python3 scripts/ui-linux-sweep.py uiharness/cases/doc-state.uit  # just these
```

It runs `scripts/ui-linux.py -- uiharness run <script>` per script (on
Windows, `uiharness --desktop sweep-<stem> run <script>` with no Xvfb, so no
`x11/` logs: each suite starts on a Win32 desktop of its own) with
absolute `--suite`, script and `--run` paths, prints a line per script as it
finishes and a table at the end, and exits non-zero unless every script is
`PASS`, `XFAIL` or `SKIP` (a script whose `os` line leaves this system out,
not run at all). `--suite` and `--uiharness` default to the release builds;
it builds nothing itself. `--timeout` (default 600 s) stops a hung script.
Everything lands under `--run` (default `uiharness-runs/sweep-<timestamp>`,
which must be new or empty):

```text
<run>/summary.txt, summary.json   the table, and the same as data
<run>/<script>/transcript.txt     uiharness and suite output
<run>/<script>/x11/               the Xvfb and Openbox logs
<run>/<script>/harness/           the harness's captures and sandbox
```

A script is `ERROR`, never satisfied by an expected failure, when it timed
out or its report is incomplete or inconsistent: no case lines, no summary
line, cases that differ from the script's `test` lines, or an exit code that
disagrees with them.

#### Expected failures

`uiharness/cases/expected-failures.txt` lists the cases known to fail on the
Linux sweep, one per line, each with the issue that tracks it;
`expected-failures-windows.txt` is the Windows sweep's list, in the same
grammar (the runner picks it on Windows; `--expected` names another):

```text
doc-rulers.uit | <exact test name> | #808
```

A listed case that fails is `XFAIL`; an unlisted failure is `FAIL`, and a
listed case that passes is `XPASS` — both fail the sweep, so the entry is
removed in the change that fixes its issue. An entry covers a case whose
expectations failed (`FAIL` steps); a step that could not run at all
(`ERROR`, such as a refused verb or a failed capture) is still a new failure.
An entry ending in `| error` is the reverse: the case must fail with an
`ERROR` step (`FAIL` steps may appear too), and one that fails on `FAIL`
steps only is a new failure, so a partial fix shows up and the entry goes
back to the default kind. An entry ending in `| flaky` is for a case that
fails only in some runs: it may pass (no `XPASS`), and when it fails it is
covered as the default kind is, so an `ERROR` step is still new. It is never
for a case that always fails. Every entry must name an existing script
and `test` line, checked before anything starts, even when only some scripts
are run.

CI's `ui sweep (linux)` job runs the sweep on `ubuntu-latest` after release
builds, and uploads the run directory as the `ui-sweep-linux` artifact when
it fails. The `ui sweep (windows)` job runs the same script on
`windows-latest` against `expected-failures-windows.txt`, with 420 s per
script (Windows runs them two to three times slower), and uploads
`ui-sweep-windows` whatever the result. Like the Linux job it fails the PR on
a new failure or an unexpected pass (#1544).

Windows caps a window at the screen plus its frame, so the Windows sweep needs
a screen at least as large as the widest `window-size` a case asks for
(1400x800 logical pixels): on the runner's 1024x768 desktop every such window
came out 1028x780 and the ribbon cases saw narrower ribbons than they asked
for (#1779); the same clamp broke the Project table and Timeline, page line
number and style gallery cases (#1780, #1781, #1782). The job sets the
display to 1920x1080 before the sweep and fails there, naming the mode it got
and the modes offered, if the mode is smaller or the screen at the runner's
scale (its size in logical pixels) is below 1410x815, the widest window plus
its frame. The `window-size` reply echoes the request, not the size the window
got.

### Capture on macOS

Nothing outside the app can photograph a macOS harness window: it is never on
screen, and reading another process's pixels needs Screen Recording
permission, which a test must not ask for. So on macOS **the app takes the
picture itself**. The `capture` verb renders the last drawn frame to an
offscreen texture with `Window::render_to_image`, writes the raw RGBA to
`<sandbox>/suite/capture/last.rgba`, and replies:

```json
{"path": "...", "width": 1180, "height": 800, "scale": 1, "frame": 8,
 "content_origin": {"x": 370, "y": 140}}
```

`uiharness` reads that file and from then on it is an ordinary capture:
`content_origin` is in the same physical desktop pixels `rect` answers in,
computed by the same function, so the existing crop (a region's rect minus the
capture's origin) lands on the right pixels unchanged, and every border probe
runs as it does on Windows. The pixels travel beside the control channel, not
through it — a full window is megabytes, no size for a JSON reply. The CLI
reports these captures as `via offscreen render`.

It needs a build made for it:

```bash
(cd suite && cargo build --release \
  --features harness-capture --target-dir target/capture)
cargo run --release -p uiharness -- run uiharness/cases/sheet-selection.uit \
  --suite suite/target/capture/release/suite
```

The separate `--target-dir` is not decoration: the feature changes how gpui
itself is compiled, so sharing a target directory with the normal build would
rebuild gpui every time you switched between them. A default build answers
`capture` with an error naming the feature, rather than a blank picture.

⚠️ **Three things to know before trusting a macOS pixel case:**

- **It tests a different build from the one users run.** `harness-capture`
  turns on gpui's test-support, which also makes gpui draw every dirty window as
  it flushes effects, and turns on leak detection. The scene is the same, but
  the scheduling of draws is not. Never ship this feature.
- **It is the scene gpui drew, not what a compositor showed.** Anything the
  system draws outside gpui is absent — the native window buttons, most
  visibly. `window` is therefore content only, where Windows' `PrintWindow`
  includes the frame.
- **It is refused off macOS.** The feature is a compile error on any other
  target, because gpui's draw-without-present would let a Windows run
  photograph a frame that never reached the screen.

Enabling it has a cost. Measured on an M1 against the pinned gpui: the binary
grows from 21,702,768 to 22,137,088 bytes (+2%), the dependency graph gains
twelve crates (`proptest` and its helpers), and a clean build into the separate
target directory took 252 s with the git dependencies already fetched.

### Why not golden images

Considered and rejected. Reference PNGs diffed wholesale catch every unintended
change, but they are brittle across GPU, DPI and font differences, and the
practical failure mode is that a diff gets blanket-approved rather than
investigated. Targeted probes state what is being asserted, so a failure names a
property — "top dashed (30 dashes of ~3.3px, gaps ~3.0px, 52% of 191px)" —
rather than a pixel count. The full PNG is saved regardless, so nothing stops a
human looking at the whole picture.

## Tests of the harness itself

```bash
cargo test -p uiharness
cargo clippy -p uiharness --all-targets -- -D warnings
(cd suite && cargo test)     # the app side: the gate, region and key parsing, the config root
```

The decisions live in pure free functions — parsing a script, resolving a region
name, deciding whether a sampled row of pixels is dashed or solid, comparing an
expectation to an observation — and those are what the unit tests cover. The
harness end to end is exercised by running it.

## Where a harness window goes, and why it draws at all

A harness instance is opened with gpui's `focus` flag off and, on macOS, its
`show` flag off too. What that buys differs by platform, and the difference is
not cosmetic:

| | Takes focus? | On the user's screen? |
|---|---|---|
| **macOS** | no | **no** — the window is never shown |
| **Windows** | ⚠️ **yes, still** | yes |

⚠️ **`focus` is a macOS-only lever at the gpui revision `suite/Cargo.lock`
pins.** Only that platform's window layer reads it, as `orderFront` instead of
`makeKeyAndOrderFront`; the Windows and Linux layers read `show` and ignore
`focus` entirely. A Windows harness window therefore still activates, and
keeping a run off the user's desktop there is still the launcher's problem.
The flag is set on every platform anyway — it costs nothing and starts working
the moment the pin moves — but do not read it as a promise off macOS.

(Upstream gpui has since grown a `SW_SHOWNOACTIVATE` path and an
`inactive_frame_interval` option. Neither is in the pinned build. **Check the
vendored source under `~/.cargo/git/checkouts/`, not GitHub**, before relying
on any gpui behaviour — this document has been wrong that way twice.)

On Windows the window stays **shown**, and that is load-bearing rather than an
oversight: that layer reports an unshown window as `Hidden`, and hidden is
exactly the state that stops frames there. Withholding it would break the one
harness that already works.

### The frame the app draws for itself

⚠️ **gpui only draws a dirty window when its platform frame source ticks**, and
on macOS that source is a display link which starts only while the window's
occlusion state says it is visible. A harness window is unfocused and unshown,
so the link never runs: `cx.notify()` leaves the view dirty forever, the app
answers every verb correctly, and the frame counter never moves. The symptom is
that `rect` times out — `the app drew no new frame within 5s (still frame 2,
waiting for 4); is it hung?` — against an app that is not hung at all.

(gpui does have a path that draws every dirty window as it flushes effects, but
it is compiled in only under its own test cfg, so a shipping build never takes
it.)

So on macOS the `frame` verb **draws the frame itself** rather than waiting for
a source that is never going to tick: it marks the view dirty and then drives
the render pass directly before replying. `Done::ok_drawn` carries that request
out to the pump and is the only reply that does; an ordinary verb still just
marks the view dirty. Since a driver polls `frame` while it waits for the view
to settle, the frames a case needs arrive exactly when it asks for them.

Nothing is **presented**. A draw is all the probes and the frame counter need,
and presentation is the part that would require the window to be on screen —
which is the thing this is avoiding.

⚠️ **That forced draw is gated to macOS, and the gate is not tidiness.**
Elsewhere frames already flow for a shown window, so it would buy nothing while
costing something real: a draw advances the frame counter *without presenting*,
so `settle` could be satisfied by a frame that was never put on screen and
`PrintWindow` would photograph the one before it. A capture that quietly reads
stale pixels is exactly the failure a pixel assertion cannot notice by itself.

⚠️ **Even a drawn and presented frame can reach `PrintWindow` late on Windows**
(#1783): the counter says the frame with the change was drawn, the probe rect is
from it, and the capture is still the frame before. So a border assertion
(`assert border`, `no border`, the CLI's `assert`) is judged on a *steady* shot:
shots are taken until two in a row agree pixel for pixel (at most 4; a region
that never agrees, such as one holding a blinking caret, is judged on its last
and a failure says `region not steady`). A verdict that reads wrong is polled
again, a new steady shot each time, for up to 2 s (at most 8 attempts); a side
that cannot be read at all is geometry and is not polled. The reported verdict
and the filed PNG are the last attempt's; when judging took more than the
first two captures, a failure's `capture:` line says how many attempts and
captures it did. A passing assertion costs one extra capture; a genuinely
failing one now takes about 2 s. Steadiness reduces the chance of judging a
stale frame but does not rule it out: two stale captures in a row agree too.
The re-poll corrects a stale pair that fails the expectation, not one that
satisfies it: that one passes, whatever the assertion (a `border` judged
before the border was wrongly removed, a `no border` before it appeared). `shot` steps are evidence only
and are taken once, as before.

## Not covered

- **A recent-files list.** Backstage's Open lists the open tabs, not a
  recent-files MRU, so there is none to report (#1194).

- **Native Wayland capture.** Linux pixel tests use X11 on a private virtual
  display. They do not exercise the Wayland backend or desktop portal dialogs.
- **Mail editing and advanced document UI.** Document text, selection, ribbon,
  status and File rail are covered, and dialogs have the `dialog-*` verbs.
  Menus, pane contents and pointer gestures in document text still need
  harness drivers.

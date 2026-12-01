# Suite control

Notes for the desktop suite's control server and `suite --mcp` (#2327). Read
them before changing `suite/docxy/src/control*.rs`, the `ext` control API
(`ControlNamespace`, `TabSurface::control`) or the "Allow control by agents"
setting. This file is not loaded automatically: the `CLAUDE.md` index (Area
notes) points here. Paths are from the repository root. Add this area's new
notes here as `##` sections. The user-facing page is `docs/suite-control.md`.

## The one dispatch and its tables (#2327)

- `Docxy::dispatch_control` (`control_suite.rs`) is every verb's way in, for
  the normal server (`control::attach`) and the harness's fallthrough
  (`harness.rs`, after its own verbs): suite verbs, a mounted namespace,
  Word (`control_doc::doc_verb`), Sheet (`control_sheet::sheet_verb`), then
  Project (`dispatch_project`). Bare `find` is Project's alone (yppxy's
  bridge forwards it); Sheet's is `sheet.find`.
- The window rule: a suite verb that switches, opens, creates, closes or
  saves a tab refuses while the person has anything open on the window
  (`window_busy_of`: `Docxy::open_dialog_buffer`, kept after
  `commit_dialog_buffers_for_exit` in `close.rs` so a buffer that function
  learns to commit or drop goes in both, plus the ribbon boxes
  `drop_grid_state` clears and `native_dialogs`, the count of Deferred-route
  native dialogs not yet answered, or the front tab's Project prompt),
  whatever tab it names (`proj.new` and `proj.open` too); only a `close` of the tab in front with
  `discard` goes ahead. `select_tab`, `close_tab_asking`,
  `ext_close_refused` and the saves (`backstage = false`) all disturb the
  window, which is why. Control saves put the File page state back.
  `tab.activate` on the front tab is a no-op. A verb that moves rows,
  columns or sheets (`control_sheet::moves_cells`) on the tab in front
  waits for the same buffers. `proj.save` (`dispatch_project`) touches
  neither the bars nor File, but commits the front Project cell, as it did
  before this PR (`agent_save_commits_pending_cell_before_destination_validation`). A Sheet `Effect` names its tab (`edited_tab`), so `sheets_moved` drops the
  grid state only when that tab is the active one (`drops_grid_state`).
- The verb tables are `control_tools::SUITE_VERBS`,
  `control_doc::DOC_VERBS` and `control_sheet::SHEET_VERBS` (verb, read-only);
  `control_tools::built_in_tools` builds one MCP tool per verb from them and
  from `projctl::mcp::tool_defs_for("project")` (yppxy's table, renamed).
  A new verb needs its tool spec there; `every_served_verb_has_its_tool_with_
  the_right_hints` and `the_docs_list_every_tool` fail until it has one and
  `docs/suite-control.md` lists it (regenerate the table from `tools/list`).
- Mounted namespaces may not take a built-in namespace or the first part of
  any built-in verb (`reserved_namespaces`, from the same tables), so a new
  built-in verb prefix reserves itself.

## Edits go through the UI's paths (#2327)

- Word: `DocTab::edit_with` is `with_editor`'s body (styles synced, the
  header editor or the body, `break_undo_group`, merge preview,
  `mark_dirty` only on a change). Control's `edit` keeps the person's caret
  and anchor on their text (`Span`, `follow`: unchanged before the edit,
  shifted by the block-count change after it, to the edit's start inside
  it). `doc.replace-all` is Replace All's find and replace with the caret
  moved past the matches before it (`replace_all_keeping_caret`). Control
  wraps each edit in
  `Editor::one_step` (a replace is a delete and an insert to the editor) and
  refuses before editing (`refuse_doc_write`): `mark_dirty`'s
  `protected_rollback` is a backstop, not the gate. Markdown lists take
  `ListIds` (#2180), never `ensure_list` alone.
- Sheet: `SheetView::checked_entry` (lock, length, formula, array) and
  `dv_refusal` are the commit's own checks, factored out of
  `commit_edit_taken`; `structural_edit_at` is `structural_edit` on a given
  sheet and range. Control reads entries with `entry_ctx` without the fixed
  decimal places (typing's `typed_ctx` has them), refuses every write while
  `SheetView::editing` is open, and ends in `DocTab::sheet_edited`.
- Saves and a `close` without `discard` refuse while the person is typing
  (`control_suite::typing_check`: a cell entry, a Project cell, the header
  or footer, a PDF form field), since the UI's save and close commit it;
  the saves commit no window buffer; Don't Save drops it
  with the rest (`close_step` commits, then discards).
- Suite: `save`/`save-as` decide GPUI-free (`save_check`,
  `save_as_check`, the harness's `save_as_target`) and then call the
  dialog-free save functions the Save As answer feeds, with the tab made
  active for the save and the previous one restored. `close` is
  `close_tab_with` with Discard (only with `discard`) or Cancel, never None:
  None would open the close prompt.

## Pending answers and the setting (#2327)

- `ext::ControlAnswer::Pending` becomes `Done::pending`; the pump awaits it
  after the entity borrow (`control::await_pending`, a flume race with a
  timer) for `ext::CONTROL_PENDING_MAX` (50 s, under ctlcore's 60 s client
  read timeout). The pump stays serial.
- "Allow control by agents (MCP)" is `Session::agent_control` (serde default
  true), shared by every window like `keep_drafts`. Startup reads it raw
  (`control::saved_agent_control`) before `harness::start`; the setter drops
  the normal `ControlLink` (`windows::drop_agent_links`, never one with
  `harness: true`) or starts a new one (`control::start_agent_control`).
- `suite --mcp` and `suite install skill` are `control_tools::agent_mode`,
  before the crash hook, `--version` and any window. `--mcp` never starts a
  suite. The skill is `suite/docxy/src/skill.md` plus the generated tool list.

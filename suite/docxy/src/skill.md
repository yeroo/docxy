---
name: suite
description: Drive the docxy desktop suite that is running on this machine (Word documents, workbooks, Projects and any tab an extension adds) through its MCP tools; use when asked to read or edit what is open in the suite, or to open, save or close its files.
---

# The docxy desktop suite

The suite is a desktop app of tabs: Word documents, workbooks, Projects,
PDFs, help, and the tabs an extension adds. Its MCP server, `suite --mcp`,
is a thin client of the suite that is already running: every tool acts on
the live app, through the same code paths as its ribbon and keys. An edit
shows in the window at once and is one step on that tab's undo stack, so
the person can undo it as they would a keypress.

Add the server to Claude Code once:

    claude mcp add suite -- <path to suite> --mcp

## Finding your way

- The suite must be running: `--mcp` does not start it. A call without one
  answers "the suite is not running".
- `suite_list` lists the running suites. With several, pass `target` (a
  part of the instance id) to every call.
- `suite_tabs_list` lists the tabs (index, kind, title, path, dirty,
  active). The `word_`, `sheet_`, `project_` and extension tools act on the
  active tab, or on the one their `tab` names (an index, or a part of its
  title or path). A tool aimed at a tab of another kind is refused.
- Read before you write: `word_doc_read`, `sheet_sheet_read`,
  `project_tasks` give the indexes and references the write tools take.

## Rules

- Work only on the files the person asked about. Never open, save over or
  close their other work without being asked.
- Prefer a scratch copy (`suite_save_as` to a new path) when asked to try
  something out.
- `suite_close` refuses a tab with unsaved changes; `discard: true` loses
  them. Ask first.
- A refusal says why in the suite's own words (Protected View, a protected
  sheet, a dialog that is open, a cell the person is typing into): tell the
  person rather than working around it.
- `suite_save` refuses a tab that has never been saved: use
  `suite_save_as` with an absolute path.

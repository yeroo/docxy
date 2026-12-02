# Branding

Notes on rebranding docxy downstream, at the packaging layer. Read them before
changing `examples/branding/`, the release assets it pins, or anything that
finds a sibling program by its file name. This file is not loaded
automatically: the `CLAUDE.md` index (Area notes) points here. Paths are from
the repository root.

## A brand as a packaging project (#2334)

- The owner's model: a brand is a small packaging project over a released
  docxy, with the programs byte-for-byte unchanged. COM ProgIDs and CLSIDs,
  and the names inside the programs, are never rebranded. The example is
  `examples/branding/example-corp/`, for the fictional Example Corp (every
  address on `example.com`). Name nothing but docxy and Example Corp there.
- `tools/rebrand.py` (stdlib, Python 3.10+) has three commands:
  - `pin`: the tag, the commit, each asset's size and SHA-256, and the COM
    identities parsed from the shims zip's `install.ps1` (`Register-Shim`
    calls: two ProgIDs, the shim and Office CLSIDs, the server, type-library
    and `mk*typelib` file names).
  - `build`: refuses an asset that is missing or differs from the pin, and a
    release whose `install.ps1` lost the pinned identities. It refuses an
    unknown archive member (`SUITE_*_MEMBERS`, `SHIM_*`). It fills
    `templates/<target>/**/*.in` (and placeholders in their paths) from
    `names.json` plus `VERSION`, `VERSION_NUMERIC` and the `COM_*` keys. It
    writes the Linux tarball (sorted, mtime 0, owner root, gzip mtime 0) and
    `out/windows/` (Inno Setup), then `out/build.json`, the record of every
    file taken from the release with its hash and source.
  - `check`: name and content scan for `docxy|xlsxy|yppxy|offxy|yeroo` and
    the three upstream installer AppIds, outside `allow-list.json` (exact
    strings, per path glob, `name` or `content`). Files in `build.json` are
    hash-checked, not scanned. It also flags any other ELF/PE/Mach-O, and any
    `@KEY@` left.
- A `names.json` key that no template uses is refused unless the tool reads it
  (`TOOL_KEYS`: the exe, desktop and `.tlb` names).
- The shims zip ships its scripts (`install.ps1`, `uninstall.ps1`,
  `selftest.ps1`, `README.md`). `build` reads `install.ps1` only and stages
  only the six binaries and the two `.tlb` files, renamed.
- `setup.iss` guards the whole shims component in `PrepareToInstall`, never
  per entry with `Check:`. Another HKCU owner of `Excel.Application` or
  `Word.Application` refuses the component unless the `shimsreplace` task is
  chosen. Uninstall removes a ProgID or Office's CLSID only while it still
  points at this install (`CurUninstallStepChanged`), as `uninstall.ps1`
  does.
- Release assets it needs (`release.yml`):
  - the Linux suite tarball (with `LICENSE` and `NOTICE`, no longer
    optional);
  - `docxy-suite-windows-x86_64.zip`: `suite.iss [Files]`'s set from
    `suite\target\release` under `docxy-suite/`, plus `LICENSE` and `NOTICE`;
  - `docxy-office-shims-windows-x86_64.zip`: `package-shims.ps1 -Zip`;
  - the terminal programs, each with a `.sha256`.

  `UpstreamDriftTest` in the example's tests ties the tool's asset and member
  names to `release.yml` and `package-shims.ps1`, and its AppId list to
  `packaging/inno/*.iss`. Rename an asset or member on either side and it
  fails.
- Sibling lookups by file name:
  - terminal docxy's PDF child is found as `<own stem>-pdf` beside the exe
    first (`docxy/src/pdf_view/child.rs` `beside`, `docs/claude/pdf-view.md`);
  - the suite's libraries keep their names (loader), and are allow-listed;
  - everything else starts `current_exe` or reads its own folder.
- No pin is committed until a release carries the Windows zips.
  `pins/README.md` says how to make one. CI runs the example's unittests on
  the Linux `test` leg. The Windows installer is checked by hand on Windows:
  compile, install, `.docx` double-click, Word automation through the shims.
- Not done: macOS (no branded `.dmg`); in-app names (the suite's
  integration-plugin `Branding` is the route, `docs/integration-plugins.md`).
  GNOME/Wayland window matching through `StartupWMClass` with a launcher
  named other than the app ID is unverified headless.

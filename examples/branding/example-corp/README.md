# Rebrand docxy for your company: the Example Corp example

**Example Corp is a fictional company.** Every web address and e-mail address
in this example is on `example.com`, a domain reserved for documentation
(RFC 2606). Copy this folder and replace its names to package docxy under your
own brand.

A brand is a small **packaging project** over a docxy release. It is not a
fork, a find-and-replace over the source, or a rebuild:

- **It pins a release.** A pin file records the release's tag and commit and
  each file's size and SHA-256. The build refuses any file that differs from
  its pin. Moving to a new docxy release means making a new pin.
- **Its names are in one file.** `names.json` holds every name the user sees.
  The templates (`templates/**/*.in`) carry them as `@KEY@` placeholders.
- **It never changes the programs.** `tools/rebrand.py` copies each released
  program byte for byte, under the brand's file name. It writes the
  installers, launchers and registry entries around them, then checks the
  result.

The output is:

- **Linux:** `example-office-<version>-linux-x86_64.tar.gz`, with `install.sh`
  (per user, no root).
- **Windows:** an Inno Setup folder, `windows/` (per user, no administrator
  rights). On Windows with Inno Setup 6 it is compiled to
  `windows/Output/example-office-setup.exe`.

## What is rebranded, and what is not

**Rebranded** (everything outside the programs):

| What | Where |
|---|---|
| Product and vendor names | `names.json`: `PRODUCT`, `VENDOR`, `DOCS_NAME`, `SHEETS_NAME` |
| Program file names | `SUITE_EXE` (`example-office`), `DOCS_EXE` (`example-docs`), `SHEETS_EXE` (`example-sheets`); the terminal PDF reader becomes `example-docs-pdf` |
| Shortcuts, the Linux launcher, icons | `templates/linux/share/applications/@DESKTOP_ID@.desktop.in`, `setup.iss.in` `[Icons]`, `icons/` |
| Install folder | `WIN_INSTALL_DIR`; Linux `~/.local/opt/@APP_ID@` (`install.sh --prefix`) |
| Document ProgIDs and file associations | `PROGID_PREFIX`: `ExampleCorp.Office.docx`, "Word Document (Example Office)" |
| Default Programs capabilities and the registered-application name | `HKCU\Software\Example Corp\Example Office\Capabilities`, `RegisteredApplications` |
| Type-library file names | `TLB_EXCEL`, `TLB_WORD` |
| The automation servers' display names | `COM_FRIENDLY_EXCEL`, `COM_FRIENDLY_WORD` |
| The installer's identity | `WIN_APPID` (a GUID of the brand's own), name, publisher, links, wizard pictures |

**Never rebranded**, because the programs are not changed:

- **The Office automation (COM) ProgIDs and CLSIDs**: `Excel.Application`,
  `Word.Application` (and `.16`), the servers' own CLSIDs, and Office's CLSIDs
  that they shadow. The unchanged servers register and answer under these
  identities, and the apps that automate Office ask for exactly these. The
  build reads them from the pinned release's `install.ps1` and checks them
  again on every build, so a release that changed them is refused. The type
  libraries' contents and library IDs stay docxy's too; only their file names
  change.
- **Names inside the programs**: window titles, About, the backstage, help,
  and messages. In this example the in-app names stay docxy's. The suite's
  integration-plugin branding (`docs/integration-plugins.md` in the docxy
  repository) is the supported route for those names. It is not part of this
  example.
- **The suite library and the Rust standard library**: `libdocxy_suite.so` /
  `docxy_suite.dll` (with `docxy_suite.pdb`) and `libstd-*.so` / `std-*.dll`.
  The suite's executable loads them by these names.
- **Per-user settings and data**: the `docxy` folder under the user's config
  folder (`~/.config/docxy`, `%APPDATA%\docxy`) holds recent files,
  crash.log, recovery drafts, trusted locations and the suite's plugin
  settings.
- **The suite window's Wayland app ID and X11 class**: `io.github.yeroo.docxy`.
  The launcher keeps it as `StartupWMClass`, so the desktop can match windows
  to the launcher. On GNOME under Wayland this matching (window icon and
  grouping) has not been checked yet: the example's tests run without a
  display.
- **The `DOCXY_PDF` variable**, which points terminal docxy at another PDF
  reader, and the reader's protocol greeting.

`allow-list.json` lists each upstream name the output keeps, where it may
appear, and why. The check fails on any other.

### Renaming programs is safe

Nothing in docxy finds a sibling program by its file name, except one case
that was fixed for branding:

- **The suite** starts its PDF worker, conversion child and crash reporter as
  itself, whatever its file name. It finds extension plugins in the `plugins`
  folder beside it, and its libraries through the system loader (see above).
- **Terminal docxy** looks for its PDF reader beside itself as
  `<its own name>-pdf` first, then as `docxy-pdf`, then on `PATH`. So
  `example-docs` finds `example-docs-pdf`. On Linux it looks beside the real
  file, even when it is started through a link in `~/.local/bin`.
- **The COM servers** register their type libraries by library ID, not by file
  name, so renamed `.tlb` files work.

## Step by step

You need Python 3.10 or later. The Windows installer also needs Inno Setup 6
on Windows.

1. **Copy this folder** and rename it after your company.
2. **Edit `names.json`.** Each key's `comment` says what it changes. Give
   `WIN_APPID` a new GUID, and never change it afterwards:
   `python3 -c 'import uuid; print(uuid.uuid4())'`.
3. **Replace the icons.** Keep the file names and sizes in `icons/`
   (`icon-<size>.png`, `icon.ico`, `wizard-image.bmp` 164 × 314,
   `wizard-small.bmp` 55 × 55, 24-bit). `icons/make-icons.py` drew Example
   Corp's; delete it if you draw your own (the test that compares the icons
   with it is then skipped).
4. **Pin a docxy release.** Download its files, or let the tool do it:

   ```sh
   python3 tools/rebrand.py pin --tag v1.0.0 --commit <the tag's commit> \
       --download -o pins/v1.0.0.json
   # or, with the files already in a folder:
   python3 tools/rebrand.py pin --tag v1.0.0 --commit <sha> --from-dir DIR -o pins/v1.0.0.json
   ```

   Check the recorded hashes against the release's `.sha256` files, then
   commit the pin. See `pins/README.md`.
5. **Build:**

   ```sh
   python3 tools/rebrand.py build --pin pins/v1.0.0.json --download --out out
   python3 tools/rebrand.py build --pin pins/v1.0.0.json --release-dir DIR --out out --target linux
   ```

   `--target linux|windows|all` picks the packages; only that target's release
   files are needed. `--download` keeps the files in
   `${XDG_CACHE_HOME:-~/.cache}/rebrand/<tag>` and fetches again any whose hash
   is not the pinned one. The build copies each release file once, checking
   its hash, and works from those copies only. It builds in a folder beside
   `--out` and replaces `--out` only when everything passed. It never replaces
   a folder that is not an earlier build of this tool. On Windows, the build compiles the installer when it
   finds Inno Setup at its usual place or is given `--iscc PATH\ISCC.exe`.
   Elsewhere, copy `out/windows/` to Windows and run `ISCC.exe setup.iss`
   there.
6. **The build checks its own output.** It fails if any of these is true:
   - an upstream name (`docxy`, `xlsxy`, `yppxy`, `offxy`, `yeroo`, or one of
     docxy's installer AppIds) is in a file name or a generated file outside
     `allow-list.json`;
   - a `@KEY@` placeholder is left;
   - a program differs from the release file it came from.

   To check a package again later: `python3 tools/rebrand.py check out`.
7. **Try it.**
   - Linux: unpack the tarball, run `./install.sh` (or
     `./install.sh --prefix DIR`), and start Example Office from the app list.
     `install.sh` refuses a folder that already holds other files, unless it
     is an earlier install of the same package. `uninstall.sh` in the install
     folder removes the package's own files (as `install.sh` listed them), its
     links and launcher, and nothing else.
   - Windows: run the setup. The Office automation component is off by
     default. Setup refuses it when another program already owns
     `Word.Application` or `Excel.Application` for the user, unless you choose
     to replace that registration. Another install of the same servers (docxy's
     own, say) counts as another program. Uninstall removes the automation
     entries only while they still point into this installation's
     `shims` folder.

### A new docxy release

Make a new pin (step 4) and build again. When the build refuses the release,
it says why:
- a file it does not know in the suite's archives;
- automation identities that changed;
- a file that differs from the pin.

Each of these means the templates or the allow-list need a look before you
ship.

## The files

| Path | What it is |
|---|---|
| `names.json` | every user-visible name, each with a comment |
| `allow-list.json` | the upstream names the output may keep, where and why |
| `templates/linux/` | `install.sh`, `uninstall.sh`, `README.txt` and the desktop launcher, copied into the tarball |
| `templates/windows/` | `setup.iss` (the installer) and `registry.iss` (associations, Default Programs, COM) |
| `icons/` | the app icon at each size, the `.ico`, the wizard pictures, and the script that drew them |
| `pins/` | pin files, one per docxy release |
| `tools/rebrand.py` | `pin`, `build`, `check` |
| `tests/` | `python3 -m unittest discover -s tests -v` (from this folder) |

## Not covered

- **macOS.** There is no branded `.dmg` yet: it needs a re-signed app bundle
  and macOS tools, and docxy's release ships only the `.dmg`.
- **yppxy, the VS Code and JetBrains extensions, and the web app.** They are
  not part of this package.

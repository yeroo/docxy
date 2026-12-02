"""Tests for tools/rebrand.py and icons/make-icons.py.

Run from the repository root:

    python3 -m unittest discover -s examples/branding/example-corp/tests -v

Each test builds a small fake release in a temporary folder (programs are a
few bytes that start like real ones), so nothing is downloaded. The tests
that compare the tool with the repository's release workflow and installers
are skipped when the example is copied out of the repository.
"""

import contextlib
import importlib.util
import io
import json
import re
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

EXAMPLE = Path(__file__).resolve().parent.parent
REPO = EXAMPLE.parent.parent.parent
IN_REPO = (REPO / ".github" / "workflows" / "release.yml").is_file()


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


rebrand = load("rebrand", EXAMPLE / "tools" / "rebrand.py")
MAKE_ICONS = EXAMPLE / "icons" / "make-icons.py"

# An install.ps1 shaped like the release's (the real one is used when the
# example is in the repository).
FAKE_INSTALL_PS1 = r"""
Register-Shim "Upstream Excel" @("Excel.Application", "Excel.Application.16") `
    '{7B3F9E20-4C1A-4E8B-A2D6-9F5C1E0B7A31}' '{00024500-0000-0000-C000-000000000046}' `
    "$here\xlcomshim.exe" "$here\xlcomshim.dll" "$here\docxy-excel.tlb" "$here\mktypelib.exe"
Register-Shim "Upstream Word" @("Word.Application", "Word.Application.16") `
    '{9C2F4A10-7D33-4B6E-B1A4-2E7C8D5F0A92}' '{000209FF-0000-0000-C000-000000000046}' `
    "$here\wordcomshim.exe" "$here\wordcomshim.dll" "$here\docxy-word.tlb" "$here\mkwordtypelib.exe"
"""


def install_ps1_text():
    real = REPO / "tools" / "dist" / "install.ps1"
    return real.read_text(encoding="utf-8") if IN_REPO and real.is_file() else FAKE_INSTALL_PS1


def elf(tag):
    return b"\x7fELF fake " + tag.encode() + b" docxy\n"


def pe(tag):
    return b"MZ fake " + tag.encode() + b" docxy\n"


def make_release(folder):
    """A fake release with every asset both targets need."""
    folder.mkdir(parents=True, exist_ok=True)

    def tar_add(tar, name, data, mode):
        info = tarfile.TarInfo(name)
        info.size = len(data)
        info.mode = mode
        tar.addfile(info, io.BytesIO(data))

    with tarfile.open(folder / "docxy-suite-linux-x86_64.tar.gz", "w:gz") as tar:
        tar_add(tar, "docxy-suite/docxy-suite", elf("suite"), 0o755)
        tar_add(tar, "docxy-suite/libdocxy_suite.so", elf("suite library"), 0o755)
        tar_add(tar, "docxy-suite/libstd-0123abcd.so", elf("std"), 0o755)
        tar_add(tar, "docxy-suite/LICENSE", b"MIT License (docxy)\n", 0o644)
        tar_add(tar, "docxy-suite/NOTICE", b"docxy\nThird-party material\n", 0o644)
    (folder / "docxy-linux-x86_64").write_bytes(elf("terminal docs"))
    (folder / "xlsxy-linux-x86_64").write_bytes(elf("terminal sheets"))
    (folder / "docxy-pdf-linux-x86_64").write_bytes(elf("pdf child"))

    with zipfile.ZipFile(folder / "docxy-suite-windows-x86_64.zip", "w") as z:
        z.writestr("docxy-suite/suite.exe", pe("suite"))
        z.writestr("docxy-suite/suite.pdb", b"pdb suite\n")
        z.writestr("docxy-suite/docxy_suite.dll", pe("suite library"))
        z.writestr("docxy-suite/docxy_suite.pdb", b"pdb library docxy\n")
        z.writestr("docxy-suite/std-0123abcd.dll", pe("std"))
        z.writestr("docxy-suite/LICENSE", b"MIT License (docxy)\n")
        z.writestr("docxy-suite/NOTICE", b"docxy\nThird-party material\n")
    with zipfile.ZipFile(folder / rebrand.SHIMS_ZIP, "w") as z:
        for name in rebrand.SHIM_BINARIES:
            z.writestr(name, pe(name))
        for name in rebrand.SHIM_TYPELIBS:
            z.writestr(name, b"MSFT typelib docxy\n")
        z.writestr("install.ps1", install_ps1_text())
        z.writestr("uninstall.ps1", "Write-Host 'Uninstalling Docxy Office COM shims'\n")
        z.writestr("selftest.ps1", "Write-Host 'docxy selftest'\n")
        z.writestr("README.md", "# Docxy Office COM shims\n")
    (folder / "docxy-windows-x86_64.exe").write_bytes(pe("terminal docs"))
    (folder / "xlsxy-windows-x86_64.exe").write_bytes(pe("terminal sheets"))
    (folder / "docxy-pdf-windows-x86_64.exe").write_bytes(pe("pdf child"))
    return folder


def run(*argv):
    """rebrand.py's exit code and its stderr."""
    err = io.StringIO()
    with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
        code = rebrand.main([str(a) for a in argv])
    return code, err.getvalue()


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="rebrand-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.release = make_release(self.tmp / "release")
        self.pin = self.tmp / "pin.json"
        code, err = run("pin", "--tag", "v9.8.7", "--commit", "abc123", "--from-dir", self.release, "-o", self.pin)
        self.assertEqual(code, 0, err)
        self.out = self.tmp / "out"

    def build(self, *extra, example=None):
        argv = ["build", "--pin", self.pin, "--release-dir", self.release, "--out", self.out, *extra]
        if example:
            argv += ["--example", example]
        return run(*argv)

    def copy_example(self):
        """A copy of the example to break in one place."""
        copy = self.tmp / "example"
        for part in ("names.json", "allow-list.json", "templates", "icons"):
            src = EXAMPLE / part
            if src.is_dir():
                shutil.copytree(src, copy / part)
            else:
                copy.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, copy / part)
        return copy

    def tar_members(self):
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        with tarfile.open(tarball) as tar:
            return tarball, {m.name: m for m in tar.getmembers()}, tar


class PinTest(Case):
    def test_pin_records_every_asset_and_the_com_identities(self):
        pin = json.loads(self.pin.read_text())
        self.assertEqual(pin["tag"], "v9.8.7")
        self.assertEqual(pin["commit"], "abc123")
        self.assertEqual(set(pin["assets"]), set(rebrand.ASSETS))
        for name, entry in pin["assets"].items():
            self.assertEqual(entry["size"], (self.release / name).stat().st_size)
            self.assertEqual(entry["sha256"], rebrand.sha256_file(self.release / name))
        self.assertEqual(pin["com"]["excel"]["progids"], ["Excel.Application", "Excel.Application.16"])
        self.assertEqual(pin["com"]["word"]["shim_clsid"], "{9C2F4A10-7D33-4B6E-B1A4-2E7C8D5F0A92}")
        self.assertEqual(pin["com"]["word"]["office_clsid"], "{000209FF-0000-0000-C000-000000000046}")
        self.assertEqual(pin["com"]["excel"]["typelib_tool"], "mktypelib.exe")

    def test_a_one_byte_change_is_refused_naming_the_file(self):
        path = self.release / "docxy-linux-x86_64"
        data = bytearray(path.read_bytes())
        data[-2] ^= 1
        path.write_bytes(bytes(data))
        code, err = self.build()
        self.assertEqual(code, 1)
        self.assertIn("docxy-linux-x86_64", err)
        self.assertIn("refused", err)
        self.assertFalse(self.out.exists())

    def test_a_missing_asset_is_refused(self):
        (self.release / "docxy-pdf-windows-x86_64.exe").unlink()
        code, err = self.build("--target", "windows")
        self.assertEqual(code, 1)
        self.assertIn("docxy-pdf-windows-x86_64.exe is missing", err)

    def test_a_linux_build_needs_only_the_linux_assets(self):
        for name, target in rebrand.ASSETS.items():
            if target == "windows":
                (self.release / name).unlink()
        code, err = self.build("--target", "linux")
        self.assertEqual(code, 0, err)
        self.assertTrue(any((self.out / "linux").glob("*.tar.gz")))
        self.assertFalse((self.out / "windows").exists())

    def test_com_identities_the_release_does_not_hold_are_refused(self):
        pin = json.loads(self.pin.read_text())
        pin["com"]["excel"]["shim_clsid"] = "{00000000-1111-2222-3333-444444444444}"
        self.pin.write_text(json.dumps(pin))
        code, err = self.build("--target", "windows")
        self.assertEqual(code, 1)
        self.assertIn("is not in the release's install.ps1", err)

    def test_an_install_ps1_without_the_shims_is_refused(self):
        with self.assertRaisesRegex(rebrand.RebrandError, "no Register-Shim call found for excel, word"):
            rebrand.com_from_install_ps1("Write-Host 'nothing here'")


class LinuxBuildTest(Case):
    def setUp(self):
        super().setUp()
        code, err = self.build()
        self.assertEqual(code, 0, err)

    def unpack(self):
        unpacked = self.tmp / "unpacked"
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        with tarfile.open(tarball) as tar:
            if hasattr(tarfile, "data_filter"):
                tar.extractall(unpacked, filter="data")
            else:
                tar.extractall(unpacked)
        return unpacked / "example-office"

    def home(self):
        home = self.tmp / "home"
        home.mkdir(exist_ok=True)
        env = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "data"), PATH="/usr/bin:/bin")
        return home, env

    def sh(self, *argv, env, check=True):
        done = subprocess.run(["sh", *map(str, argv)], env=env, capture_output=True, text=True)
        if check:
            self.assertEqual(done.returncode, 0, done.stderr)
        return done

    def test_tarball_layout_names_and_modes(self):
        tarball, members, _ = self.tar_members()
        self.assertEqual(tarball.name, "example-office-9.8.7-linux-x86_64.tar.gz")
        files = {n: m.mode for n, m in members.items() if m.isfile()}
        expected_exec = {
            "example-office/example-office",
            "example-office/example-docs",
            "example-office/example-docs-pdf",
            "example-office/example-sheets",
            "example-office/libdocxy_suite.so",
            "example-office/libstd-0123abcd.so",
            "example-office/install.sh",
            "example-office/uninstall.sh",
        }
        for name in expected_exec:
            self.assertEqual(files.get(name), 0o755, name)
        for name in ("LICENSE", "NOTICE", "README.txt", ".package-files", "share/applications/com.example.office.desktop"):
            self.assertEqual(files.get(f"example-office/{name}"), 0o644, name)
        for size in (16, 32, 48, 64, 128, 256):
            self.assertIn(f"example-office/share/icons/hicolor/{size}x{size}/apps/com.example.office.png", files)
        for name, m in members.items():
            self.assertEqual((m.mtime, m.uid, m.gid, m.uname, m.gname), (0, 0, 0, "", ""), name)
        # The package's own file list is every file in it, itself included.
        with tarfile.open(tarball) as tar:
            listed = tar.extractfile("example-office/.package-files").read().decode().splitlines()
        self.assertEqual(listed, sorted(n.split("/", 1)[1] for n in files))

    def test_the_programs_are_the_release_bytes(self):
        _, members, _ = self.tar_members()
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        with tarfile.open(tarball) as tar:
            read = lambda n: tar.extractfile(members[n]).read()
            self.assertEqual(read("example-office/example-docs"), (self.release / "docxy-linux-x86_64").read_bytes())
            self.assertEqual(read("example-office/example-docs-pdf"), (self.release / "docxy-pdf-linux-x86_64").read_bytes())
            self.assertEqual(read("example-office/example-sheets"), (self.release / "xlsxy-linux-x86_64").read_bytes())
            self.assertEqual(read("example-office/example-office"), elf("suite"))

    def test_the_tarball_is_reproducible(self):
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        first = tarball.read_bytes()
        code, err = self.build()
        self.assertEqual(code, 0, err)
        self.assertEqual(tarball.read_bytes(), first)

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_install_and_uninstall(self):
        package = self.unpack()
        home, env = self.home()
        prefix = home / "opt" / "eo"
        self.sh(package / "install.sh", "--prefix", prefix, env=env)
        for exe in ("example-office", "example-docs", "example-sheets"):
            link = home / ".local" / "bin" / exe
            self.assertTrue(link.is_symlink(), exe)
            self.assertEqual(os.readlink(link), str(prefix / exe))
        self.assertTrue((prefix / "example-docs-pdf").is_file())
        desktop = (home / "data" / "applications" / "com.example.office.desktop").read_text()
        self.assertIn(f'Exec="{prefix}/example-office" %F\n', desktop)
        self.assertIn(f"TryExec={prefix}/example-office\n", desktop)
        self.assertIn(
            "MimeType=application/vnd.openxmlformats-officedocument.wordprocessingml.document;"
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet;\n",
            desktop,
        )
        self.assertIn("Name=Example Office\n", desktop)
        icon = home / "data" / "icons" / "hicolor" / "48x48" / "apps" / "com.example.office.png"
        self.assertEqual(icon.read_bytes(), (EXAMPLE / "icons" / "icon-48.png").read_bytes())

        self.sh(prefix / "uninstall.sh", env=env)
        self.assertFalse(prefix.exists())
        self.assertFalse((home / ".local" / "bin" / "example-office").exists())
        self.assertFalse((home / "data" / "applications" / "com.example.office.desktop").exists())
        self.assertFalse(icon.exists())

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_install_refuses_a_folder_that_holds_other_files(self):
        package = self.unpack()
        home, env = self.home()
        # As `--prefix ~/.local`: a folder with the user's own files.
        prefix = home / ".local"
        (prefix / "share").mkdir(parents=True)
        (prefix / "share" / "mine.txt").write_text("mine")
        done = self.sh(package / "install.sh", "--prefix", prefix, env=env, check=False)
        self.assertEqual(done.returncode, 1)
        self.assertIn("is not empty and holds no earlier install", done.stderr)
        self.assertEqual(sorted(p.name for p in prefix.rglob("*")), ["mine.txt", "share"])

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_uninstall_removes_only_the_packages_files(self):
        package = self.unpack()
        home, env = self.home()
        prefix = home / "opt" / "eo"
        self.sh(package / "install.sh", "--prefix", prefix, env=env)
        # Files the user put there later, beside and inside the package's folders.
        (prefix / "notes.txt").write_text("mine")
        (prefix / "share" / "applications" / "extra.desktop").write_text("mine")
        # Installing again over the same folder is allowed and keeps them.
        self.sh(package / "install.sh", "--prefix", prefix, env=env)
        self.sh(prefix / "uninstall.sh", env=env)
        left = sorted(p.relative_to(prefix).as_posix() for p in prefix.rglob("*"))
        self.assertEqual(left, ["notes.txt", "share", "share/applications", "share/applications/extra.desktop"])

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_an_install_run_again_in_place_keeps_the_users_files(self):
        package = self.unpack()
        home, env = self.home()
        prefix = home / "opt" / "eo"
        self.sh(package / "install.sh", "--prefix", prefix, env=env)
        (prefix / "plugins").mkdir()
        (prefix / "plugins" / "mine.so").write_text("mine")
        # The installed install.sh, run where it lies: its folder is the prefix.
        self.sh(prefix / "install.sh", "--prefix", prefix, env=env)
        listed = (prefix / ".installed-files").read_text().splitlines()
        self.assertNotIn("plugins/mine.so", listed)
        self.sh(prefix / "uninstall.sh", env=env)
        left = sorted(p.relative_to(prefix).as_posix() for p in prefix.rglob("*"))
        self.assertEqual(left, ["plugins", "plugins/mine.so"])

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_install_refuses_a_file_list_that_leaves_the_package(self):
        package = self.unpack()
        home, env = self.home()
        listing = package / ".package-files"
        listing.write_text(listing.read_text() + "../../outside\n")
        done = self.sh(package / "install.sh", "--prefix", home / "opt" / "eo", env=env, check=False)
        self.assertEqual(done.returncode, 1)
        self.assertIn("outside the package; refused", done.stderr)
        self.assertFalse((home / "opt" / "eo").exists())

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_the_launcher_carries_a_folder_name_with_ampersand_and_percent(self):
        package = self.unpack()
        home, env = self.home()
        prefix = home / "opt" / "a&b %c|d"
        self.sh(package / "install.sh", "--prefix", prefix, env=env)
        desktop = (home / "data" / "applications" / "com.example.office.desktop").read_text()
        self.assertIn(f'Exec="{home}/opt/a&b %%c|d/example-office" %F\n', desktop)
        self.assertIn(f"TryExec={home}/opt/a&b %c|d/example-office\n", desktop)
        self.sh(prefix / "uninstall.sh", env=env)
        self.assertFalse(prefix.exists())

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_install_refuses_quotes_and_dollars_in_the_folder_name(self):
        package = self.unpack()
        home, env = self.home()
        for name in ('a"b', "a$b", "a`b", "a\\b"):
            done = self.sh(package / "install.sh", "--prefix", home / name, env=env, check=False)
            self.assertEqual(done.returncode, 2, name)
            self.assertFalse((home / name).exists(), name)

    @unittest.skipUnless(shutil.which("sh"), "needs a POSIX sh")
    def test_uninstall_refuses_a_folder_install_did_not_make(self):
        folder = self.tmp / "loose"
        folder.mkdir()
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        with tarfile.open(tarball) as tar:
            script = tar.extractfile("example-office/uninstall.sh").read()
        (folder / "uninstall.sh").write_bytes(script)
        (folder / "keep").write_text("mine")
        done = subprocess.run(["sh", str(folder / "uninstall.sh")], capture_output=True)
        self.assertNotEqual(done.returncode, 0)
        self.assertTrue((folder / "keep").is_file())


class WindowsBuildTest(Case):
    def setUp(self):
        super().setUp()
        code, err = self.build()
        self.assertEqual(code, 0, err)
        self.win = self.out / "windows"

    def test_staging_layout(self):
        files = sorted(p.relative_to(self.win).as_posix() for p in self.win.rglob("*") if p.is_file())
        self.assertEqual(
            files,
            sorted(
                [
                    "setup.iss",
                    "registry.iss",
                    "icons/example-office.ico",
                    "icons/wizard-image.bmp",
                    "icons/wizard-small.bmp",
                    "files/example-office.exe",
                    "files/suite.pdb",
                    "files/docxy_suite.dll",
                    "files/docxy_suite.pdb",
                    "files/std-0123abcd.dll",
                    "files/LICENSE",
                    "files/NOTICE",
                    "files/example-docs.exe",
                    "files/example-docs-pdf.exe",
                    "files/example-sheets.exe",
                    "files/shims/xlcomshim.exe",
                    "files/shims/xlcomshim.dll",
                    "files/shims/mktypelib.exe",
                    "files/shims/wordcomshim.exe",
                    "files/shims/wordcomshim.dll",
                    "files/shims/mkwordtypelib.exe",
                    "files/shims/example-office-excel.tlb",
                    "files/shims/example-office-word.tlb",
                ]
            ),
        )

    def test_no_shim_script_or_readme_is_shipped(self):
        for path in self.win.rglob("*"):
            self.assertNotIn(path.suffix, (".ps1", ".md"), path)

    def test_the_programs_are_the_release_bytes(self):
        self.assertEqual((self.win / "files" / "example-office.exe").read_bytes(), pe("suite"))
        self.assertEqual(
            (self.win / "files" / "example-docs-pdf.exe").read_bytes(),
            (self.release / "docxy-pdf-windows-x86_64.exe").read_bytes(),
        )
        self.assertEqual((self.win / "files" / "shims" / "example-office-word.tlb").read_bytes(), b"MSFT typelib docxy\n")

    def test_the_com_identities_reach_the_registry_unchanged(self):
        registry = (self.win / "registry.iss").read_text()
        com = json.loads(self.pin.read_text())["com"]
        for app in ("excel", "word"):
            c = com[app]
            # In [Registry], '{' starts an Inno constant: a CLSID's brace is '{{'.
            shim, office = "{" + c["shim_clsid"], "{" + c["office_clsid"]
            for progid in c["progids"]:
                self.assertIn(f'Subkey: "Software\\Classes\\{progid}\\CLSID"; ValueType: string; ValueData: "{shim}"', registry)
            self.assertIn(f'Subkey: "Software\\Classes\\CLSID\\{shim}"; ValueType: string;', registry)
            self.assertIn(f'Software\\Classes\\CLSID\\{office}\\LocalServer32', registry)
            self.assertIn(f'{{app}}\\shims\\{c["server_exe"]}"" /automation', registry)
            self.assertIn(f'{{app}}\\shims\\{c["server_dll"]}', registry)
        self.assertIn('ValueData: "Example Office Excel automation server"', registry)
        self.assertIn('Software\\Classes\\ExampleCorp.Office.docx"; ValueType: string; ValueData: "Word Document (Example Office)"', registry)
        self.assertIn('Software\\Example Corp\\Example Office\\Capabilities', registry)

    def test_the_shim_component_is_guarded_whole_not_per_entry(self):
        registry = (self.win / "registry.iss").read_text()
        setup = (self.win / "setup.iss").read_text()
        for line in registry.splitlines():
            if "Components: shims" in line:
                self.assertNotIn("Check:", line)
                # Uninstall removes them in [Code], only while they are this install's.
                self.assertNotIn("uninsdelete", line)
        self.assertIn("function PrepareToInstall(var NeedsRestart: Boolean): String;", setup)
        self.assertIn("ShimMayTake('Excel.Application', '{7B3F9E20-4C1A-4E8B-A2D6-9F5C1E0B7A31}')", setup)
        self.assertIn("ShimMayTake('Word.Application', '{9C2F4A10-7D33-4B6E-B1A4-2E7C8D5F0A92}')", setup)
        self.assertIn("WizardIsTaskSelected('shimsreplace')", setup)
        # A mapping is this install's only when its servers are under {app}\shims\.
        self.assertIn("((CompareText(Existing, ShimClsid) = 0) and ServersAreOurs(ShimClsid))", setup)
        self.assertIn(
            "RemoveServerIfOurs('Excel.Application', 'Excel.Application.16', "
            "'{7B3F9E20-4C1A-4E8B-A2D6-9F5C1E0B7A31}', '{00024500-0000-0000-C000-000000000046}',\n"
            "      'mktypelib.exe', 'example-office-excel.tlb');",
            setup,
        )
        self.assertIn("Ours := ServersAreOurs(ShimClsid);", setup)
        # The shared type libraries are unregistered only for our own servers,
        # from [Code], never unconditionally from [UninstallRun].
        self.assertNotIn("[UninstallRun]", setup)
        self.assertNotIn('"unregister', setup.split("\n[Code]\n")[0])
        self.assertIn(
            "  if Ours then\n"
            "    Exec(ShimsDir() + TypelibTool, 'unregister \"' + ShimsDir() + Typelib + '\"', '',\n"
            "      SW_HIDE, ewWaitUntilTerminated, ResultCode);",
            setup,
        )
        self.assertIn("'mkwordtypelib.exe', 'example-office-word.tlb');", setup)

    def test_no_unescaped_brace_reaches_an_inno_constant(self):
        # Outside [Code] and comments, every '{' is a known constant or '{{'.
        constants = {"app", "autopf", "group", "userdesktop", "uninstallexe"}
        for name in ("setup.iss", "registry.iss"):
            text = (self.win / name).read_text()
            text = text.split("\n[Code]\n")[0]
            for number, line in enumerate(text.splitlines(), 1):
                if line.startswith(";"):
                    continue
                for m in re.finditer(r"\{(\{?)([^{}]*)\}?", line):
                    if m.group(1):
                        continue
                    self.assertIn(m.group(2), constants, f"{name}:{number}: {line}")

    def test_the_path_task_adds_the_folder_and_uninstall_removes_it(self):
        setup = (self.win / "setup.iss").read_text()
        self.assertIn('Name: "addtopath"; Description: "Add example-docs and example-sheets to my PATH"; Components: terminal', setup)
        self.assertIn(
            "if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then\n"
            "    AddToPath(ExpandConstant('{app}'));",
            setup,
        )
        self.assertIn("RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Value + RemoveBackslashUnlessRoot(Dir));", setup)
        uninstall = setup[setup.index("procedure CurUninstallStepChanged"):]
        self.assertIn("RemoveFromPath(ExpandConstant('{app}'));", uninstall)
        self.assertIn("ChangesEnvironment=yes\n", setup)

    def test_the_installer_identity_is_the_brands(self):
        setup = (self.win / "setup.iss").read_text()
        self.assertIn("AppId={{ED1E7D9B-432D-4F9D-8930-6BF29F5200F5}\n", setup)
        self.assertIn("AppName=Example Office\n", setup)
        self.assertIn("AppPublisher=Example Corp\n", setup)
        self.assertIn("OutputBaseFilename=example-office-setup\n", setup)
        self.assertIn("VersionInfoVersion=9.8.7\n", setup)
        self.assertIn('Parameters: "register ""{app}\\shims\\example-office-excel.tlb"""', setup)


class TemplateTest(Case):
    def test_no_placeholder_survives(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        self.assertEqual(rebrand.check_output(self.out, EXAMPLE), [])
        for path in self.out.rglob("*"):
            if path.is_file() and path.suffix in (".iss", ".sh", ".desktop", ".txt"):
                self.assertNotRegex(path.read_text(), r"@[A-Z][A-Z0-9_]*@", path)

    def test_an_unknown_placeholder_is_refused_naming_file_and_line(self):
        example = self.copy_example()
        path = example / "templates" / "linux" / "README.txt.in"
        path.write_text(path.read_text() + "Made by @NO_SUCH_KEY@\n")
        lines = path.read_text().count("\n")
        code, err = self.build(example=example)
        self.assertEqual(code, 1)
        self.assertIn(f"templates/linux/README.txt.in:{lines}: unknown placeholder @NO_SUCH_KEY@", err)

    def test_a_key_no_template_uses_is_refused(self):
        example = self.copy_example()
        names = json.loads((example / "names.json").read_text())
        names["UNUSED_THING"] = {"value": "x", "comment": "nothing uses it"}
        (example / "names.json").write_text(json.dumps(names))
        code, err = self.build(example=example)
        self.assertEqual(code, 1)
        self.assertIn("UNUSED_THING used by no template", err)

    def strip_from_templates(self, example, key):
        for path in (example / "templates").rglob("*"):
            if path.is_file():
                path.write_text(path.read_text().replace(f"@{key}@", "x"))
        self.assertNotIn(key, rebrand.used_keys(example / "templates"))

    def test_a_key_only_the_tool_reads_is_not_an_orphan(self):
        example = self.copy_example()
        self.strip_from_templates(example, "TLB_EXCEL")
        names = rebrand.load_names(example / "names.json")
        rebrand.check_orphans(names, example / "templates", "names.json")

    def test_any_other_key_no_template_uses_is_an_orphan(self):
        example = self.copy_example()
        self.strip_from_templates(example, "URL")
        names = rebrand.load_names(example / "names.json")
        with self.assertRaisesRegex(rebrand.RebrandError, "URL used by no template"):
            rebrand.check_orphans(names, example / "templates", "names.json")

    def test_a_brace_in_a_name_is_refused(self):
        example = self.copy_example()
        names = json.loads((example / "names.json").read_text())
        names["PRODUCT"]["value"] = "Example {app} Office"
        (example / "names.json").write_text(json.dumps(names))
        code, err = self.build(example=example)
        self.assertEqual(code, 1)
        self.assertIn("PRODUCT's value must not contain '{' or '}'", err)


class LeakCheckTest(Case):
    def test_a_clean_build_passes(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        self.assertEqual(run("check", self.out), (0, ""))

    def test_a_stray_name_in_a_template_fails_naming_file_and_line(self):
        example = self.copy_example()
        path = example / "templates" / "windows" / "setup.iss.in"
        text = path.read_text().replace("DefaultGroupName=@PRODUCT@", "DefaultGroupName=docxy")
        path.write_text(text)
        line = text[: text.index("DefaultGroupName=docxy")].count("\n") + 1
        code, err = self.build(example=example)
        self.assertEqual(code, 1)
        self.assertIn(f"windows/setup.iss:{line}: upstream name 'docxy'", err)

    def test_an_upstream_installer_appid_fails(self):
        example = self.copy_example()
        names = json.loads((example / "names.json").read_text())
        names["WIN_APPID"]["value"] = rebrand.UPSTREAM_APPIDS[0]
        (example / "names.json").write_text(json.dumps(names))
        code, err = self.build("--target", "windows", example=example)
        self.assertEqual(code, 1)
        self.assertIn(f"upstream name '{rebrand.UPSTREAM_APPIDS[0]}'", err)

    def test_a_leaking_file_name_fails(self):
        example = self.copy_example()
        names = json.loads((example / "names.json").read_text())
        names["DOCS_EXE"]["value"] = "docxy-docs"
        (example / "names.json").write_text(json.dumps(names))
        code, err = self.build("--target", "windows", example=example)
        self.assertEqual(code, 1)
        self.assertIn("windows/files/docxy-docs.exe: upstream name 'docxy' in the file name", err)

    def test_an_allow_list_entry_holds_only_for_its_paths(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        # The suite library's name is allowed in setup.iss, not in registry.iss.
        registry = self.out / "windows" / "registry.iss"
        registry.write_text(registry.read_text() + "; docxy_suite.dll\n")
        problems = rebrand.check_output(self.out, EXAMPLE)
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("windows/registry.iss:", problems[0])
        self.assertIn("'docxy'", problems[0])

    def test_a_changed_program_fails(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        exe = self.out / "windows" / "files" / "example-sheets.exe"
        exe.write_bytes(exe.read_bytes() + b"!")
        code, err = run("check", self.out)
        self.assertEqual(code, 1)
        self.assertIn("windows/files/example-sheets.exe: changed since it was taken from xlsxy-windows-x86_64.exe", err)

    def test_a_program_not_from_the_release_fails(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        (self.out / "windows" / "files" / "extra.exe").write_bytes(b"MZ something else")
        problems = rebrand.check_output(self.out, EXAMPLE)
        self.assertEqual(problems, ["windows/files/extra.exe: a program that is not a pinned release file"])

    def test_a_missing_release_file_fails(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        (self.out / "windows" / "files" / "suite.pdb").unlink()
        problems = rebrand.check_output(self.out, EXAMPLE)
        self.assertEqual(problems, ["windows/files/suite.pdb: taken from the release but missing from the package"])

    def test_a_changed_member_of_the_tarball_fails(self):
        code, err = self.build("--target", "linux")
        self.assertEqual(code, 0, err)
        tarball = next((self.out / "linux").glob("*.tar.gz"))
        with tarfile.open(tarball) as tar:
            members = [(m, tar.extractfile(m).read() if m.isfile() else None) for m in tar.getmembers()]
        with tarfile.open(tarball, "w:gz") as tar:
            for m, data in members:
                if m.name == "example-office/example-docs":
                    data = data + b"x"
                    m.size = len(data)
                tar.addfile(m, io.BytesIO(data) if data is not None else None)
        problems = rebrand.check_output(self.out, EXAMPLE)
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("!example-office/example-docs: changed since it was taken from docxy-linux-x86_64", problems[0])


class OutFolderTest(Case):
    def test_an_out_folder_that_is_not_a_build_is_refused_and_kept(self):
        self.out.mkdir()
        (self.out / "build.json").write_text('{"something": "else"}')
        (self.out / "mine.txt").write_text("mine")
        code, err = self.build()
        self.assertEqual(code, 1)
        self.assertIn("is not empty and not an earlier build of this tool; refused", err)
        self.assertEqual(sorted(p.name for p in self.out.iterdir()), ["build.json", "mine.txt"])

    def test_a_failed_build_leaves_the_earlier_one_and_a_rerun_works(self):
        code, err = self.build()
        self.assertEqual(code, 0, err)
        before = sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*"))
        record = (self.out / "build.json").read_bytes()
        example = self.copy_example()
        path = example / "templates" / "windows" / "setup.iss.in"
        path.write_text(path.read_text().replace("DefaultGroupName=@PRODUCT@", "DefaultGroupName=docxy"))
        code, err = self.build(example=example)
        self.assertEqual(code, 1)
        self.assertIn("failed its check", err)
        self.assertEqual(sorted(p.relative_to(self.out).as_posix() for p in self.out.rglob("*")), before)
        self.assertEqual((self.out / "build.json").read_bytes(), record)
        # Nothing of the failed attempt is left beside it.
        self.assertEqual(sorted(p.name for p in self.out.parent.iterdir() if p.name.startswith(".out")), [])
        code, err = self.build()
        self.assertEqual(code, 0, err)

    def test_a_failed_first_build_leaves_no_out_folder(self):
        (self.release / "xlsxy-linux-x86_64").write_bytes(b"changed")
        code, err = self.build()
        self.assertEqual(code, 1)
        self.assertFalse(self.out.exists())


class IsccTest(Case):
    def test_an_iscc_that_is_not_a_file_is_refused_before_building(self):
        code, err = self.build("--target", "windows", "--iscc", self.tmp / "no-such-ISCC.exe")
        self.assertEqual(code, 1)
        self.assertIn("--iscc", err)
        self.assertIn("is not a file", err)
        self.assertFalse(self.out.exists())

    def test_a_failing_iscc_is_reported_not_raised(self):
        iscc = self.tmp / "ISCC.exe"
        iscc.write_text("#!/bin/sh\necho compile error >&2\nexit 2\n")
        iscc.chmod(0o755)
        code, err = self.build("--target", "windows", "--iscc", iscc)
        self.assertEqual(code, 1)
        self.assertIn("ISCC failed on windows/setup.iss", err)
        self.assertFalse(self.out.exists())

    def test_an_iscc_that_cannot_start_is_reported_not_raised(self):
        iscc = self.tmp / "ISCC.exe"
        iscc.write_text("not a program")
        iscc.chmod(0o644)
        code, err = self.build("--target", "windows", "--iscc", iscc)
        self.assertEqual(code, 1)
        self.assertIn("ISCC failed on windows/setup.iss", err)


class DownloadTest(Case):
    def test_the_cache_is_the_users_own(self):
        old = os.environ.get("XDG_CACHE_HOME")
        self.addCleanup(lambda: os.environ.__setitem__("XDG_CACHE_HOME", old) if old else os.environ.pop("XDG_CACHE_HOME", None))
        os.environ["XDG_CACHE_HOME"] = str(self.tmp / "cache")
        self.assertEqual(rebrand.default_cache("v1"), self.tmp / "cache" / "rebrand" / "v1")

    def test_a_cached_file_that_fails_its_hash_is_fetched_again(self):
        cache = self.tmp / "cache"
        cache.mkdir()
        for name in rebrand.ASSETS:
            shutil.copyfile(self.release / name, cache / name)
        (cache / "docxy-linux-x86_64").write_bytes(b"tampered")
        fetched = []

        def urlopen(url):
            name = url.rsplit("/", 1)[1]
            fetched.append(name)
            self.assertEqual(url, f"https://github.com/yeroo/docxy/releases/download/v9.8.7/{name}")
            return io.BytesIO((self.release / name).read_bytes())

        real = rebrand.urllib.request.urlopen
        rebrand.urllib.request.urlopen = urlopen
        self.addCleanup(setattr, rebrand.urllib.request, "urlopen", real)
        code, err = run("build", "--pin", self.pin, "--download", "--cache", cache, "--out", self.out)
        self.assertEqual(code, 0, err)
        self.assertEqual(fetched, ["docxy-linux-x86_64"])
        self.assertEqual((cache / "docxy-linux-x86_64").read_bytes(), (self.release / "docxy-linux-x86_64").read_bytes())


@unittest.skipUnless(MAKE_ICONS.is_file(), "the icons were not drawn by icons/make-icons.py")
class IconTest(unittest.TestCase):
    def test_the_committed_icons_are_what_the_script_draws(self):
        make_icons = load("make_icons", MAKE_ICONS)
        for name, data in make_icons.files():
            self.assertEqual((EXAMPLE / "icons" / name).read_bytes(), data, name)


@unittest.skipUnless(IN_REPO, "the example is not inside the docxy repository")
class UpstreamDriftTest(unittest.TestCase):
    """The tool's view of a release matches what the repository releases."""

    def test_every_asset_is_one_the_release_workflow_attaches(self):
        release = (REPO / ".github" / "workflows" / "release.yml").read_text()
        for name in rebrand.ASSETS:
            if name.endswith((".tar.gz", ".zip")):
                self.assertTrue(name in release, f"{name} is not in release.yml")
                continue
            # The terminal programs: dist/<bin>-<matrix suffix>.
            for suffix in ("linux-x86_64", "windows-x86_64.exe"):
                if name.endswith("-" + suffix):
                    self.assertIn(f"suffix: {suffix}\n", release)
                    binary = name[: -len(suffix) - 1]
                    self.assertTrue(
                        f'"dist/{binary}-${{{{ matrix.suffix }}}}"' in release
                        or (binary in ("docxy", "xlsxy") and 'for bin in docxy xlsxy; do' in release
                            and '"dist/${bin}-${{ matrix.suffix }}"' in release),
                        name,
                    )

    @staticmethod
    def step(workflow, name):
        """The text of the release workflow's step called `name`."""
        start = workflow.index(f"- name: {name}\n")
        end = workflow.find("\n      - name: ", start + 1)
        return workflow[start:end]

    @staticmethod
    def names(member, text):
        """Whether `text` names the file `member` as a whole name: `suite.pdb`
        is not found inside `docxy_suite.pdb`."""
        return re.search(r"(?<![\w.-])" + re.escape(member) + r"(?![\w.-])", text) is not None

    def test_a_member_is_found_only_as_a_whole_name(self):
        self.assertFalse(self.names("suite.pdb", "Copy-Item docxy_suite.pdb"))
        self.assertTrue(self.names("suite.pdb", "@('suite.exe', 'suite.pdb')"))
        self.assertTrue(self.names("libstd-*.so", "cp target/libstd-*.so out/"))

    def test_every_archive_member_is_one_the_release_packs(self):
        release = (REPO / ".github" / "workflows" / "release.yml").read_text()
        linux = self.step(release, "Package suite tarball")
        self.assertTrue(f"out/{rebrand.SUITE_LINUX_DIR}/docxy-suite" in linux)
        for member in rebrand.SUITE_LINUX_MEMBERS:
            self.assertTrue(self.names(member, linux), f"{member} is not in the suite tarball step")
        windows = self.step(release, "Zip the suite and the Office COM shims")
        self.assertTrue(f"'dist\\{rebrand.SUITE_WINDOWS_DIR}'" in windows)
        for member in rebrand.SUITE_WINDOWS_MEMBERS:
            self.assertTrue(self.names(member, windows), f"{member} is not in the suite zip step")
        self.assertTrue("out\\docxy-office-shims-windows-x86_64.zip" in windows)
        self.assertTrue("package-shims.ps1 -OutDir dist/office-shims -Zip" in release)
        shims = (REPO / "tools" / "package-shims.ps1").read_text()
        for member in rebrand.SHIM_BINARIES + rebrand.SHIM_SCRIPTS:
            self.assertTrue(f"'{member}'" in shims, f"{member} is not in package-shims.ps1")
        for member in rebrand.SHIM_TYPELIBS:
            self.assertTrue(f"\\{member}'" in shims, f"{member} is not in package-shims.ps1")

    def test_the_upstream_installer_ids_are_the_installers(self):
        ids = set()
        for iss in sorted((REPO / "packaging" / "inno").glob("*.iss")):
            for line in iss.read_text().splitlines():
                if line.startswith("AppId={{"):
                    ids.add(line[len("AppId={{"):].rstrip("}").upper())
        self.assertEqual(ids, set(rebrand.UPSTREAM_APPIDS))

    def test_the_real_install_ps1_gives_the_identities(self):
        com = rebrand.com_from_install_ps1((REPO / "tools" / "dist" / "install.ps1").read_text())
        self.assertEqual(com["excel"]["office_clsid"], "{00024500-0000-0000-C000-000000000046}")
        self.assertEqual(com["excel"]["typelib"], "docxy-excel.tlb")
        self.assertEqual(com["word"]["progids"], ["Word.Application", "Word.Application.16"])
        self.assertEqual(com["word"]["typelib_tool"], "mkwordtypelib.exe")
        self.assertEqual({com[a]["typelib"] for a in com}, set(rebrand.SHIM_TYPELIBS))


if __name__ == "__main__":
    unittest.main()

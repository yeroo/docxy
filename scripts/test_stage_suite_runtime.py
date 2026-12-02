"""Unit tests for scripts/stage-suite-runtime.py (#2330).

The script is loaded as the module `stage_suite_runtime`; each test builds a
fake toolchain folder and a fake target folder, so no rustc is needed.

    python3 -m unittest discover -s scripts -p 'test_stage_suite_runtime.py' -v
"""
import importlib.util
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "stage_suite_runtime", str(HERE / "stage-suite-runtime.py")
)
ssr = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ssr)


class StageTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.target = root / "target"
        self.libdir = root / "libdir"
        self.bindir = root / "bin"
        for d in (self.target, self.libdir, self.bindir):
            d.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_copies_the_one_std_beside_the_suite_library(self):
        (self.target / "libdocxy_suite.so").write_bytes(b"suite")
        (self.libdir / "libstd-abc.so").write_bytes(b"std")
        (self.libdir / "libtest-abc.so").write_bytes(b"other")
        staged = ssr.stage(self.target, [self.libdir], "linux")
        self.assertEqual([p.name for p in staged], ["libdocxy_suite.so", "libstd-abc.so"])
        self.assertEqual((self.target / "libstd-abc.so").read_bytes(), b"std")
        self.assertFalse((self.target / "libtest-abc.so").exists())

    def test_windows_names_and_the_same_dll_in_two_folders_counts_once(self):
        (self.target / "docxy_suite.dll").write_bytes(b"suite")
        (self.libdir / "std-abc.dll").write_bytes(b"std")
        (self.bindir / "std-abc.dll").write_bytes(b"std")
        (self.libdir / "std-abc.dll.lib").write_bytes(b"import lib")
        staged = ssr.stage(self.target, [self.libdir, self.bindir], "win32")
        self.assertEqual([p.name for p in staged], ["docxy_suite.dll", "std-abc.dll"])

    def test_macos_names(self):
        (self.target / "libdocxy_suite.dylib").write_bytes(b"suite")
        (self.libdir / "libstd-abc.dylib").write_bytes(b"std")
        staged = ssr.stage(self.target, [self.libdir], "darwin")
        self.assertEqual(staged[1].name, "libstd-abc.dylib")

    def test_refuses_a_folder_without_the_suite_library(self):
        (self.libdir / "libstd-abc.so").write_bytes(b"std")
        with self.assertRaises(SystemExit) as e:
            ssr.stage(self.target, [self.libdir], "linux")
        self.assertIn("libdocxy_suite.so is missing", str(e.exception))

    def test_std_alone_for_a_folder_without_the_suite_library(self):
        (self.libdir / "libstd-abc.so").write_bytes(b"std")
        staged = ssr.stage(self.target, [self.libdir], "linux", with_suite_lib=False)
        self.assertEqual([p.name for p in staged], ["libstd-abc.so"])

    def test_refuses_no_std_or_two(self):
        (self.target / "libdocxy_suite.so").write_bytes(b"suite")
        with self.assertRaises(SystemExit) as e:
            ssr.stage(self.target, [self.libdir], "linux")
        self.assertIn("found none", str(e.exception))
        (self.libdir / "libstd-abc.so").write_bytes(b"std")
        (self.libdir / "libstd-def.so").write_bytes(b"std")
        with self.assertRaises(SystemExit) as e:
            ssr.stage(self.target, [self.libdir], "linux")
        self.assertIn("libstd-abc.so, libstd-def.so", str(e.exception))


if __name__ == "__main__":
    unittest.main()

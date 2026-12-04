"""Unit tests for scripts/check-public-names.py (#2331).

The script is loaded as the module `check_public_names`. The names a test
expects to be refused are built from parts, so this file never holds one
whole and the check over the repository stays clean.

    python3 -m unittest discover -s scripts -p 'test_check_public_names.py' -v
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "check_public_names", str(HERE / "check-public-names.py")
)
cpn = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cpn)

OWNER = "yeroo"
SECRET = "secret" + "-corpus"
SPEC_NAME = "acme-" + "excel" + "-spec"


class CheckTextTests(unittest.TestCase):
    def test_public_repositories_pass(self):
        text = (
            f"See https://github.com/{OWNER}/docxy/issues/1 and "
            f"git clone https://github.com/{OWNER}/docxy-corpus.git, "
            f"run in {OWNER}/agwinterm or {OWNER}/AgWorkbench. Or {OWNER}/docxy."
        )
        self.assertEqual(cpn.check_text("a.md", text), [])

    def test_a_private_repository_is_refused_with_its_line(self):
        text = f"one\nclone https://github.com/{OWNER}/{SECRET}.git\n"
        problems = cpn.check_text("a.md", text)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith(f"a.md:2: {OWNER}/{SECRET} "))

    def test_a_public_name_is_not_a_prefix_match(self):
        name = "docxy" + "-private"
        self.assertEqual(len(cpn.check_text("a.md", f"{OWNER}/{name}")), 1)

    def test_branch_refs_pass(self):
        text = f"Merge pull request #12 from {OWNER}/issue-710-batch-word-repeat"
        self.assertEqual(cpn.check_text("a.rs", text), [])

    def test_the_kotlin_package_path_passes(self):
        text = f"src/main/kotlin/dev/{OWNER}/offxy/editor/A.kt"
        self.assertEqual(cpn.check_text("a.md", text), [])
        self.assertEqual(len(cpn.check_text("a.md", f"see {OWNER}/offxy")), 1)

    def test_other_dev_folders_are_not_the_package_path(self):
        for text in (
            f"https://github.dev/{OWNER}/{SECRET}",
            f"cd ~/dev/{OWNER}/{SECRET}",
        ):
            self.assertEqual(len(cpn.check_text("a.md", text)), 1, text)
        java = f"src/main/java/dev/{OWNER}/offxy/A.java"
        self.assertEqual(cpn.check_text("a.md", java), [])

    def test_a_longer_owner_is_not_the_owner(self):
        self.assertEqual(cpn.check_text("a.md", f"not{OWNER}/{SECRET}"), [])

    def test_the_spec_shape_is_refused(self):
        problems = cpn.check_text("q.md", f"Guards: APP-025 ({SPEC_NAME} docs)")
        self.assertEqual(len(problems), 1)
        self.assertIn(SPEC_NAME, problems[0])

    def test_words_ending_in_spec_pass(self):
        text = "the cell-spec parser; a mail spec; wm-spec/1.3; the project-spec"
        self.assertEqual(cpn.check_text("a.md", text), [])


class CheckTreeTests(unittest.TestCase):
    @staticmethod
    def run_main(root):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            return cpn.main(["--root", str(root)])

    def test_binary_vendored_code_and_missing_files_are_skipped(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bad = f"{OWNER}/{SECRET}".encode()
            (root / "bin.dat").write_bytes(b"\0" + bad)
            vendor = root / "suite" / "vendor"
            (vendor / "gpui_linux").mkdir(parents=True)
            (vendor / "gpui_linux" / "x.rs").write_bytes(bad)
            (vendor / "README.md").write_bytes(bad)
            (root / "doc.md").write_bytes(bad)
            files = [
                "bin.dat",
                "suite/vendor/gpui_linux/x.rs",
                "suite/vendor/README.md",
                "doc.md",
                "gone.md",
            ]
            problems = cpn.check_tree(root, files)
            self.assertEqual(len(problems), 2)
            self.assertTrue(problems[0].startswith("suite/vendor/README.md:1: "))
            self.assertTrue(problems[1].startswith("doc.md:1: "))

    def test_main_reads_the_tracked_files_of_a_repository(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            (root / "ok.md").write_text(f"{OWNER}/docxy\n")
            (root / "untracked.md").write_text(f"{OWNER}/{SECRET}\n")
            subprocess.run(["git", "-C", str(root), "add", "ok.md"], check=True)
            self.assertEqual(self.run_main(root), 0)
            subprocess.run(
                ["git", "-C", str(root), "add", "untracked.md"], check=True
            )
            self.assertEqual(self.run_main(root), 1)


if __name__ == "__main__":
    unittest.main()

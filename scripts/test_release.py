"""Release checks on the repository itself (#2332): one version for the
product, release notes for it, and a release workflow that publishes nothing
irreversible from a tag push.

Stdlib only; the workflow is read as text, job by job.

    python3 -m unittest discover -s scripts -p 'test_release.py' -v
"""
import json
from pathlib import Path
import re
import tomllib
import unittest

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github" / "workflows" / "release.yml"

# A publish job's whole gate: a dispatch asking to publish, on a final v*
# tag, not on a fork.
PUBLISH_GATE = (
    "github.event_name == 'workflow_dispatch' && inputs.publish"
    " && startsWith(github.ref, 'refs/tags/v')"
    " && !contains(github.ref_name, '-')"
    " && !github.event.repository.fork"
)
# Every other job's: not a publish dispatch.
BUILD_GATE = "github.event_name != 'workflow_dispatch' || !inputs.publish"
PUBLISH_JOBS = {"publish", "marketplace"}
PRERELEASE = "prerelease: ${{ contains(github.ref_name, '-') }}"


def workspace_version(manifest):
    with open(manifest, "rb") as f:
        return tomllib.load(f)["workspace"]["package"]["version"]


def product_version():
    return workspace_version(ROOT / "Cargo.toml")


def jobs(text):
    """The workflow's jobs as {name: text}, split on the two-space keys
    under `jobs:`."""
    body = text.split("\njobs:\n", 1)[1]
    out = {}
    name = None
    for line in body.splitlines(keepends=True):
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if m:
            name = m.group(1)
            out[name] = ""
        elif name is not None:
            out[name] += line
    return out


def job_if(job_text):
    """The job's own `if:` (four spaces in), or None."""
    m = re.search(r"^    if: (.+)$", job_text, re.M)
    return m.group(1).strip() if m else None


def steps(job_text):
    """The job's steps, each as its text (split on `      - `)."""
    return re.split(r"^      - ", job_text, flags=re.M)[1:]


class ProductVersion(unittest.TestCase):
    def test_workspaces_and_extensions_agree(self):
        v = product_version()
        self.assertEqual(workspace_version(ROOT / "suite" / "Cargo.toml"), v)
        pkg = json.loads((ROOT / "offxy-vscode" / "package.json").read_text(encoding="utf-8"))
        self.assertEqual(pkg["version"], v)
        lock = json.loads((ROOT / "offxy-vscode" / "package-lock.json").read_text(encoding="utf-8"))
        self.assertEqual(lock["version"], v)
        self.assertEqual(lock["packages"][""]["version"], v)
        gradle = (ROOT / "offxy-jetbrains" / "build.gradle.kts").read_text(encoding="utf-8")
        m = re.search(r'^version = "([^"]+)"$', gradle, re.M)
        self.assertIsNotNone(m, "build.gradle.kts has no version line")
        self.assertEqual(m.group(1), v)

    def test_release_notes_exist_for_the_version(self):
        notes = ROOT / "docs" / "release-notes" / f"v{product_version()}.md"
        self.assertTrue(notes.is_file(), f"{notes.relative_to(ROOT)} is missing")

    def test_release_notes_link_absolutely_to_files_that_exist(self):
        """The notes are the release page's text, where GitHub resolves a
        relative link against the page, not the repository."""
        notes = ROOT / "docs" / "release-notes" / f"v{product_version()}.md"
        text = notes.read_text(encoding="utf-8")
        self.assertIsNone(re.search(r"\]\((?!https?://|#|mailto:)", text))
        self.assertNotIn("/releases/latest", text)  # skips pre-releases
        blob = "https://github.com/yeroo/docxy/blob/main/"
        targets = re.findall(re.escape(blob) + r"([^)#\s]+)", text)
        self.assertTrue(targets)
        for path in targets:
            self.assertTrue((ROOT / path).exists(), path)


class Workflow(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text(encoding="utf-8")
        self.jobs = jobs(self.text)

    def test_publish_input_is_a_boolean_off_by_default(self):
        m = re.search(
            r"^  workflow_dispatch:\n    inputs:\n      publish:\n((?:        .*\n)+)",
            self.text,
            re.M,
        )
        self.assertIsNotNone(m, "workflow_dispatch has no `publish` input")
        self.assertIn("type: boolean", m.group(1))
        self.assertIn("default: false", m.group(1))

    def test_publishing_jobs_run_only_from_a_publish_dispatch_on_a_final_tag(self):
        self.assertTrue(PUBLISH_JOBS <= set(self.jobs), sorted(self.jobs))
        for name in PUBLISH_JOBS:
            cond = job_if(self.jobs[name])
            self.assertIsNotNone(cond, f"{name} has no if:")
            self.assertEqual(cond, PUBLISH_GATE, name)
            self.assertNotIn("needs:", self.jobs[name], name)

    def test_no_other_job_publishes(self):
        for name, text in self.jobs.items():
            if name in PUBLISH_JOBS:
                continue
            self.assertNotIn("cargo publish", text, name)
            self.assertNotIn("publishPlugin", text, name)

    def test_every_other_job_skips_a_publish_dispatch(self):
        for name, text in self.jobs.items():
            if name not in PUBLISH_JOBS:
                self.assertEqual(job_if(text), BUILD_GATE, name)

    def test_crates_are_dry_run_together_before_any_upload(self):
        text = self.jobs["publish"]
        dry = text.find('cargo publish --dry-run "${args[@]}"')
        real = text.find('cargo publish "${args[@]}"')
        self.assertNotEqual(dry, -1)
        self.assertNotEqual(real, -1)
        self.assertLess(dry, real)
        self.assertNotIn("cargo publish -p", text)

    def test_every_release_upload_marks_an_rc_a_prerelease(self):
        uploads = 0
        for name, text in self.jobs.items():
            for step in steps(text):
                if "softprops/action-gh-release" in step:
                    uploads += 1
                    self.assertIn(PRERELEASE, step, name)
        self.assertEqual(uploads, 6)

    def test_release_body_comes_from_the_notes(self):
        step = next(
            s for s in steps(self.jobs["build"]) if "softprops/action-gh-release" in s
        )
        self.assertIn("body_path: ${{ steps.notes.outputs.path }}", step)
        self.assertIn('docs/release-notes/v$V.md', self.jobs["build"])

    def test_packages_attach_their_checksums(self):
        def attach(job):
            return next(
                s for s in steps(self.jobs[job]) if "softprops/action-gh-release" in s
            )

        self.assertIn("out/*.sha256", attach("windows-installers"))
        self.assertIn(r"Get-ChildItem out\*.exe, out\*.zip", self.jobs["windows-installers"])
        self.assertIn("out/*.sha256", attach("macos-packages"))
        self.assertIn("docxy-suite-macos-aarch64.dmg.sha256", self.jobs["macos-packages"])
        self.assertIn("docxy-cli-macos-aarch64.tar.gz.sha256", self.jobs["macos-packages"])
        self.assertIn("out/*.tar.gz.sha256", attach("linux-packages"))
        self.assertIn("files: dist/*", attach("build"))


if __name__ == "__main__":
    unittest.main()

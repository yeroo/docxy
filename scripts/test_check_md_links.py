"""Unit tests for scripts/check-md-links.py (#2331).

The script is loaded as the module `check_md_links`; each tree test builds a
few files in a temporary folder. No test touches the network.

    python3 -m unittest discover -s scripts -p 'test_check_md_links.py' -v
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "check_md_links", str(HERE / "check-md-links.py")
)
cml = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cml)

FENCE = "`" * 3


class SlugTests(unittest.TestCase):
    def slug(self, heading):
        return cml.slug(cml.heading_text(heading))

    def test_github_slugs(self):
        self.assertEqual(self.slug("UI plugins (#1532)"), "ui-plugins-1532")
        self.assertEqual(
            self.slug("Xlsxy — spreadsheets too"), "xlsxy--spreadsheets-too"
        )
        self.assertEqual(self.slug("Security & privacy model"), "security--privacy-model")
        self.assertEqual(self.slug("The `docxcore` crate"), "the-docxcore-crate")
        self.assertEqual(self.slug("snake_case stays"), "snake_case-stays")
        self.assertEqual(self.slug("[Linked](x.md) **bold**"), "linked-bold")
        self.assertEqual(self.slug("Ünïcode Wörds"), "ünïcode-wörds")

    def test_emphasis_entities_and_code_spans(self):
        self.assertEqual(self.slug("The _docxy_ suite"), "the-docxy-suite")
        self.assertEqual(self.slug("__Bold__ and snake_case"), "bold-and-snake_case")
        self.assertEqual(self.slug("A &amp; B"), "a--b")
        self.assertEqual(self.slug("`Vec<T>` type"), "vect-type")
        self.assertEqual(self.slug("<em>Tagged</em> words"), "tagged-words")

    def test_a_hash_without_a_space_is_not_a_heading(self):
        self.assertEqual(cml.anchors("#`x`\n#tag\n"), set())

    def test_repeated_headings_are_numbered(self):
        text = "# Usage\n\n## Usage\n\n### Usage\n"
        self.assertEqual(cml.anchors(text), {"usage", "usage-1", "usage-2"})

    def test_a_hash_line_in_a_fence_is_not_a_heading(self):
        text = f"# Real\n\n{FENCE}sh\n# Headless conversion\n{FENCE}\n"
        self.assertEqual(cml.anchors(text), {"real"})

    def test_a_fence_indented_under_a_list_item_is_code(self):
        text = f"- item\n\n  {FENCE}sh\n  # not a heading\n  [no](x.md)\n  {FENCE}\n# Real\n"
        self.assertEqual(cml.anchors(text), {"real"})
        self.assertEqual(cml.links(text), [])

    def test_list_items_are_not_setext_headings(self):
        text = "* star\n---\n\n+ plus\n---\n\n1. one\n===\n\n2) two\n---\n"
        self.assertEqual(cml.anchors(text), set())

    def test_an_html_anchor_in_code_is_not_an_anchor(self):
        text = f'`<a id="span">`\n{FENCE}\n<a name="fenced">\n{FENCE}\n<a id="real"></a>\n'
        self.assertEqual(cml.anchors(text), {"real"})

    def test_setext_headings_and_html_anchors(self):
        text = (
            'Title\n=====\n\nSub\n---\n\n<a id="kept"></a>\n<a name=old>\n'
            "| a | b |\n|---|---|\n\n- item\n---\n"
        )
        self.assertEqual(cml.anchors(text), {"title", "sub", "kept", "old"})


class LinksTests(unittest.TestCase):
    def targets(self, text):
        return [t for _, t in cml.links(text)]

    def test_inline_links_images_and_nested_badges(self):
        text = (
            "[a](x.md) and ![pic](img/p.png \"title\")\n"
            "[![CI](https://ci/badge.svg)](https://ci/)\n"
            "[wiki](https://en.wikipedia.org/wiki/A_(b)) [sp](<a b.md>)\n"
        )
        self.assertEqual(
            self.targets(text),
            [
                "x.md",
                "img/p.png",
                "https://ci/badge.svg",
                "https://ci/",
                "https://en.wikipedia.org/wiki/A_(b)",
                "a b.md",
            ],
        )

    def test_code_is_not_scanned(self):
        text = (
            f"`[not](a.md)` and ``[not](b `x` .md)``\n{FENCE}\n[not](c.md)\n{FENCE}\n"
            "~~~\n[not](d.md)\n~~~\n[yes](e.md)\n"
        )
        self.assertEqual(self.targets(text), ["e.md"])
        self.assertEqual(cml.links(text)[0][0], 8)

    def test_a_footnote_definition_is_not_a_link(self):
        self.assertEqual(cml.links("[^1]: a footnote\n[^note]: <b>\n"), [])

    def test_reference_definitions_and_html(self):
        text = (
            "[homepage]: https://example.org\n"
            '<img src="assets/s.png" width="9"> <a href=\'docs/x.md#y\'>x</a>\n'
        )
        self.assertEqual(
            self.targets(text),
            ["https://example.org", "assets/s.png", "docs/x.md#y"],
        )


class ExternalTests(unittest.TestCase):
    def test_a_fetch_asks_for_a_page_and_falls_back_to_get(self):
        seen = []

        class Answer:
            status = 200

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

        def urlopen(req, timeout):
            seen.append((req.get_method(), req.get_header("Accept")))
            if req.get_method() == "HEAD":
                raise cml.urllib.error.HTTPError(req.full_url, 405, "no", {}, None)
            return Answer()

        with mock.patch.object(cml.urllib.request, "urlopen", urlopen):
            self.assertEqual(cml.status_of("https://x.invalid/", 5), 200)
        self.assertEqual([m for m, _ in seen], ["HEAD", "GET"])
        self.assertTrue(all(a.startswith("text/html") for _, a in seen))


class TreeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "docs").mkdir()
        (self.root / "docs" / "guide.md").write_text(
            "# Guide\n\n## UI plugins (#1532)\n", encoding="utf-8"
        )
        (self.root / "assets").mkdir()
        (self.root / "assets" / "shot.png").write_bytes(b"png")

    def tearDown(self):
        self.tmp.cleanup()

    def check(self, text):
        readme = self.root / "README.md"
        readme.write_text(text, encoding="utf-8")
        return cml.Checker(self.root).check_file(readme)

    def test_good_links_pass(self):
        text = (
            "# Top\n\n[g](docs/guide.md#ui-plugins-1532) [t](#top) "
            "![s](assets/shot.png) [d](docs/) [r](/docs/guide.md) "
            "[q](docs/guide.md?plain=1) [m](mailto:a@b.c) [w](https://x.invalid/)\n"
        )
        self.assertEqual(self.check(text), [])

    def test_a_missing_file_is_reported_with_its_line(self):
        problems = self.check("# T\n\n[x](docs/missing.md)\n")
        self.assertEqual(problems, ["README.md:3: docs/missing.md: no such file"])

    def test_a_bad_anchor_is_reported(self):
        problems = self.check("[x](docs/guide.md#ui-plugins) [y](#nowhere)\n")
        self.assertEqual(len(problems), 2)
        self.assertIn("#ui-plugins in docs/guide.md", problems[0])
        self.assertIn("#nowhere in README.md", problems[1])

    def test_a_link_in_a_fence_is_ignored(self):
        self.assertEqual(self.check(f"{FENCE}\n[x](docs/missing.md)\n{FENCE}\n"), [])

    def test_external_links_are_collected_not_fetched(self):
        checker = cml.Checker(self.root)
        readme = self.root / "README.md"
        readme.write_text("[a](https://x.invalid/a)\n[b](https://x.invalid/a)\n")
        self.assertEqual(checker.check_file(readme), [])
        self.assertEqual(
            checker.external, {"https://x.invalid/a": ["README.md:1", "README.md:2"]}
        )

    def check_html(self, text):
        (self.root / "site").mkdir(exist_ok=True)
        page = self.root / "site" / "index.html"
        page.write_text(text, encoding="utf-8")
        return cml.Checker(self.root).check_file(page)

    def test_an_html_page_s_ids_are_its_anchors(self):
        text = (
            '<nav><a href="#download">Download</a> <a href="#top">Top</a></nav>\n'
            '<header id="top"></header>\n<section class="x" id="download">\n'
            '<a href="index.html#download">again</a> <a name="old"></a>'
            '<a href="#old">old</a>\n'
        )
        self.assertEqual(self.check_html(text), [])

    def test_an_html_page_s_missing_anchor_is_reported(self):
        text = '<section data-id="nav"></section>\n<a href="#nav">x</a>\n'
        self.assertEqual(
            self.check_html(text),
            ["site/index.html:2: #nav: no heading or anchor #nav in site/index.html"],
        )

    def test_a_tag_that_spans_lines_is_checked_at_its_attribute_line(self):
        text = '<p>\n<a class="b"\n   href="img/missing.webp">x</a>\n<img\n src="x.png">\n'
        self.assertEqual(
            self.check_html(text),
            [
                "site/index.html:3: img/missing.webp: no such file",
                "site/index.html:5: x.png: no such file",
            ],
        )

    def test_html_comments_and_markdown_syntax_are_not_links(self):
        text = (
            '<!-- <a href="gone.html">old</a> -->\n'
            "<style>a[x](y.md){}</style><pre>[no](z.md)</pre>\n"
            '<a href="#a&amp;b">e</a><i id="a&amp;b"></i>\n'
        )
        self.assertEqual(self.check_html(text), [])

    def test_html_is_parsed_not_matched(self):
        # The real src after a data-src, a `>` inside a quoted value, and
        # every srcset candidate are links; `id=` inside a value is no anchor.
        self.assertEqual(
            cml.html_links('<img data-src="a.png" src="b.png">'), [(1, "b.png")]
        )
        self.assertEqual(cml.html_links('<img alt="a > b" src="c.png">'), [(1, "c.png")])
        self.assertEqual(cml.html_anchors('<img alt="x id=fake"><p id=real>'), {"real"})
        text = (
            '<img alt="x > y" data-src="nope.png" src="assets/shot.png"\n'
            '     srcset="assets/shot.png 640w, assets/gone-1280.webp 1280w">\n'
            '<picture><source srcset="assets/gone.avif"></picture>\n'
            '<a href="#fake">x</a><i title="id=fake"></i>\n'
        )
        self.assertEqual(
            self.check_html(text.replace("assets/", "../assets/")),
            [
                "site/index.html:2: ../assets/gone-1280.webp: no such file",
                "site/index.html:3: ../assets/gone.avif: no such file",
                "site/index.html:4: #fake: no heading or anchor #fake in site/index.html",
            ],
        )

    def test_own_github_line_links_check_only_the_file(self):
        base = "https://github.com/yeroo/docxy/blob/main"
        text = (
            f"[a]({base}/docs/guide.md#L3) [b]({base}/docs/guide.md#L3-L9)\n"
            f"[c]({base}/docs/guide.md?plain=1#guide) [d]({base}/docs/gone.md#L3)\n"
        )
        self.assertEqual(
            self.check(text),
            [f"README.md:2: {base}/docs/gone.md#L3: no such file"],
        )

    def test_own_github_links_are_checked_offline(self):
        base = "https://github.com/yeroo/docxy"
        text = (
            f'<a href="{base}/blob/main/docs/guide.md#ui-plugins-1532">ok</a>\n'
            f'<a href="{base}/tree/main/assets">dir</a>\n'
            f'<a href="{base}/blob/main/docs/gone.md">gone</a>\n'
            f'<a href="{base}/blob/main/docs/guide.md#nope">anchor</a>\n'
            f'<a href="{base}/releases/tag/v1.0.0">release</a>\n'
        )
        checker = cml.Checker(self.root)
        (self.root / "site").mkdir()
        page = self.root / "site" / "index.html"
        page.write_text(text, encoding="utf-8")
        problems = checker.check_file(page)
        self.assertEqual(len(problems), 2)
        self.assertEqual(
            problems[0], f"site/index.html:3: {base}/blob/main/docs/gone.md: no such file"
        )
        self.assertIn("#nope in docs/guide.md", problems[1])
        # They are still fetched with --external, as every other http(s) link.
        self.assertEqual(len(checker.external), 5)
        # And from Markdown too.
        self.assertEqual(len(self.check(f"[x]({base}/blob/main/nope.md)\n")), 1)

    def test_main_exits_1_on_a_problem(self):
        readme = self.root / "README.md"
        readme.write_text("[x](nope.md)\n", encoding="utf-8")
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = cml.main([str(readme), "--root", str(self.root)])
        self.assertEqual(code, 1)
        self.assertIn("nope.md: no such file", out.getvalue())


if __name__ == "__main__":
    unittest.main()

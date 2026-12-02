"""Unit tests for scripts/ui-linux-sweep.py's parsing and classification.

    python3 -m unittest discover -s scripts -p 'test_*.py' -v
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location('ui_linux_sweep', HERE / 'ui-linux-sweep.py')
sweep = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sweep)

PASSING = """\
Private X11 display :99; logs: /tmp/x
suite:    /repo/suite/target/release/suite
/repo/uiharness/cases/a.uit
case: first — ok
  ok    open ../fixtures/basic.xlsx

case: second — ok
  ok    drag A1 -> C5

2 cases — 2 passed, 0 failed
evidence: /tmp/run
sandbox:  /tmp/run/sandbox-1-2
"""

# A failing run goes to stderr behind `uiharness: `; suite output interleaves.
FAILING = """\
Private X11 display :99; logs: /tmp/x
some suite log line
uiharness: suite:    /repo/suite/target/release/suite
/repo/uiharness/cases/a.uit
case: first — ok
  ok    open ../fixtures/basic.xlsx

case: second — FAILED
  ok    drag A1 -> C5
  FAIL  assert no fill preview
        expected: no fill armed and nothing previewed
        observed: filling=true, fill_preview=A1:C5

2 cases — 1 passed, 1 failed
evidence: /tmp/run
"""

STEP_ERROR = FAILING.replace('  FAIL  assert no fill preview',
                             '  ERROR shot grid\n        capture failed')


def entry(case, kind='fail', issue='#1'):
    return sweep.Entry('a.uit', case, issue, kind, 1)


def classify(text, code, expected=(), declared=('first', 'second'), timed_out=False):
    return sweep.classify('a.uit', sweep.parse_transcript(text), code, list(declared),
                          {e.case: e for e in expected}, timed_out)


class ScriptCases(unittest.TestCase):
    def test_reads_test_lines_like_the_parser(self):
        text = ('# a comment\n'
                'test plain name\n'
                '  open x.xlsx\n'
                '   TEST   indented and shouted   # trailing comment\n'
                'Test non-breaking space\n'
                'test "quoted # kept" tail # dropped\n'
                'test\n'
                'testing is not a case\n')
        self.assertEqual(sweep.script_cases(text), [
            'plain name', 'indented and shouted', 'non-breaking space', '"quoted # kept" tail'])

    def test_a_terminal_docxy_script_that_opens_a_pdf_needs_docxy_pdf(self):
        self.assertTrue(sweep.opens_pdf('terminal docxy\ntest t\n  open copy:../fixtures/a.pdf\n'))
        self.assertFalse(sweep.opens_pdf('terminal docxy\ntest t\n  open copy:../fixtures/a.docx\n'))
        self.assertFalse(sweep.opens_pdf('test t\n  open copy:../fixtures/a.pdf\n'),
                         'the suite draws its own PDFs')
        self.assertFalse(sweep.opens_pdf('terminal xlsxy\ntest t\n  open a.pdf\n'))
        committed = {p.name for p in sweep.CASES.glob('*.uit')
                     if sweep.opens_pdf(p.read_text(encoding='utf-8'))}
        self.assertIn('terminal-docxy-pdf.uit', committed)
        self.assertIn('terminal-docxy-inputs-typing.uit', committed)

    def test_docxy_pdf_is_beside_the_suite_unless_named(self):
        suite = Path('/build/suite/target/release/suite')
        self.assertEqual(sweep.pdf_child({}, suite, ''),
                         Path('/build/suite/target/release/docxy-pdf'))
        self.assertEqual(sweep.pdf_child({}, suite, '.exe'),
                         Path('/build/suite/target/release/docxy-pdf.exe'))
        self.assertEqual(sweep.pdf_child({'DOCXY_PDF': '/elsewhere/docxy-pdf'}, suite, ''),
                         Path('/elsewhere/docxy-pdf'))

    def test_std_is_staged_for_the_suite_and_for_docxy_pdf(self):
        suite = Path('/build/suite/target/release/suite')
        beside = Path('/build/suite/target/release/docxy-pdf')
        folder = Path('/build/suite/target/release')
        self.assertEqual(sweep.runtime_folders(suite, beside, False, False), [])
        self.assertEqual(sweep.runtime_folders(suite, beside, True, False), [(folder, True)])
        self.assertEqual(sweep.runtime_folders(suite, beside, False, True), [(folder, False)],
                         'a terminal PDF script alone stages beside docxy-pdf, std alone')
        self.assertEqual(sweep.runtime_folders(suite, beside, True, True), [(folder, True)])
        elsewhere = Path('/elsewhere/docxy-pdf')
        self.assertEqual(sweep.runtime_folders(suite, elsewhere, False, True),
                         [(Path('/elsewhere'), False)])
        self.assertEqual(sweep.runtime_folders(suite, elsewhere, True, True),
                         [(folder, True), (Path('/elsewhere'), False)])

    def test_reads_the_terminal_editor_a_script_drives(self):
        self.assertEqual(sweep.script_editor('# note\n\nterminal docxy --vim\ntest t\n'), 'docxy')
        self.assertEqual(sweep.script_editor('terminal yppxy # the plan\n'), 'yppxy')
        self.assertIsNone(sweep.script_editor('test t\n  open x.xlsx\n'))
        self.assertIsNone(sweep.script_editor('test t\nterminal docxy\n'),
                          'only the first line names an editor')
        self.assertIsNone(sweep.script_editor('terminal\n'))
        self.assertIsNone(sweep.script_editor(''), 'no lines: the suite')
        self.assertIsNone(sweep.script_editor('# only a comment\n\n'))
        committed = {p.name: sweep.script_editor(p.read_text(encoding='utf-8'))
                     for p in sweep.CASES.glob('terminal-*.uit')}
        self.assertEqual(sorted(set(committed.values())), ['docxy', 'xlsxy', 'yppxy'])

    def test_reads_the_format_plugins_a_script_starts_with(self):
        self.assertEqual(sweep.script_plugins('# p\nplugin yppx_a  # x\nplugin yppx_b\ntest t\n'),
                         ['yppx_a', 'yppx_b'])
        self.assertEqual(sweep.script_plugins('test t\nplugin yppx_a\n'), [],
                         'only lines before the first case name plugins')
        self.assertEqual(sweep.script_plugins('test t\n  open x.xlsx\n'), [])
        self.assertEqual(
            sweep.script_plugins((sweep.CASES / 'project-plugin.uit').read_text(encoding='utf-8')),
            ['yppx_fixture'])

    def test_reads_the_os_line_a_script_starts_with(self):
        self.assertEqual(sweep.script_os('# w\nos windows  # only\ntest t\n'), ['windows'])
        self.assertEqual(sweep.script_os('OS Linux macos\ntest t\n'), ['linux', 'macos'])
        self.assertIsNone(sweep.script_os('test t\n  open x.xlsx\n'))
        self.assertIsNone(sweep.script_os('test t\nos windows\n'),
                          'only a line before the first case names systems')
        self.assertEqual(sweep.platform_os('win32'), 'windows')
        self.assertEqual(sweep.platform_os('linux'), 'linux')
        self.assertEqual(sweep.platform_os('darwin'), 'macos')
        windows_only = 'os windows\ntest t\n  open x.xlsx\n'
        self.assertTrue(sweep.runs_on(windows_only, 'win32'))
        self.assertFalse(sweep.runs_on(windows_only, 'linux'))
        self.assertFalse(sweep.runs_on(windows_only, 'darwin'))
        self.assertTrue(sweep.runs_on('test t\n  open x.xlsx\n', 'linux'))
        # The committed scripts that name systems (#2195).
        picker = (sweep.CASES / 'open-picker-windows.uit').read_text(encoding='utf-8')
        self.assertEqual(sweep.script_os(picker), ['windows'])
        refused = (sweep.CASES / 'file-keys-open-refused.uit').read_text(encoding='utf-8')
        self.assertEqual(sweep.script_os(refused), ['linux', 'macos'])

    def test_every_committed_script_declares_cases(self):
        for path in sorted(sweep.CASES.glob('*.uit')):
            self.assertTrue(sweep.script_cases(path.read_text(encoding='utf-8')), path.name)


class Transcript(unittest.TestCase):
    def test_parses_cases_steps_and_summary(self):
        t = sweep.parse_transcript(FAILING)
        self.assertEqual(list(t.cases), ['first', 'second'])
        self.assertTrue(t.cases['first'].ok)
        self.assertFalse(t.cases['second'].ok)
        self.assertEqual((t.cases['second'].fail_steps, t.cases['second'].error_steps), (1, 0))
        self.assertEqual(t.summary, (2, 1, 1))

    def test_the_error_prefix_lands_on_the_suite_line_only(self):
        t = sweep.parse_transcript('uiharness: suite:    /repo/suite\n'
                                   '/repo/uiharness/cases/a.uit\n'
                                   'case: only — FAILED\n  ERROR x\n\n'
                                   '1 case — 0 passed, 1 failed\n')
        self.assertEqual(list(t.cases), ['only'])
        self.assertEqual(t.cases['only'].error_steps, 1)
        self.assertEqual(t.summary, (1, 0, 1))

    def test_case_name_containing_the_dash(self):
        t = sweep.parse_transcript('case: a — b — ok\n1 case — 1 passed, 0 failed\n')
        self.assertEqual(list(t.cases), ['a — b'])


class Classify(unittest.TestCase):
    def test_pass(self):
        r = classify(PASSING, 0)
        self.assertEqual((r.status, r.passed, r.failed), (sweep.PASS, 2, 0))

    def test_unlisted_failure_is_new(self):
        r = classify(FAILING, 1)
        self.assertEqual(r.status, sweep.FAIL)
        self.assertEqual(r.new_failures, ['second'])

    def test_listed_failure_is_expected(self):
        r = classify(FAILING, 1, [entry('second', issue='#808')])
        self.assertEqual(r.status, sweep.XFAIL)
        self.assertEqual(r.expected, ['second (#808)'])

    def test_listed_case_that_passes_is_unexpected(self):
        r = classify(PASSING, 0, [entry('second', issue='#976')])
        self.assertEqual(r.status, sweep.XPASS)
        self.assertEqual(r.unexpected_pass, ['second (#976)'])

    def test_new_failure_outranks_unexpected_pass(self):
        r = classify(FAILING, 1, [entry('first')])
        self.assertEqual(r.status, sweep.FAIL)
        self.assertEqual(r.unexpected_pass, ['first (#1)'])

    def test_step_error_is_not_covered_by_a_fail_entry(self):
        r = classify(STEP_ERROR, 1, [entry('second')])
        self.assertEqual(r.status, sweep.FAIL)
        self.assertEqual(r.new_failures, ['second (step error)'])

    def test_error_entry_covers_a_step_error_only(self):
        self.assertEqual(classify(STEP_ERROR, 1, [entry('second', 'error')]).status, sweep.XFAIL)
        self.assertEqual(classify(FAILING, 1, [entry('second', 'error')]).status, sweep.FAIL)

    def test_flaky_entry_may_pass(self):
        r = classify(PASSING, 0, [entry('second', 'flaky')])
        self.assertEqual((r.status, r.unexpected_pass), (sweep.PASS, []))

    def test_flaky_entry_covers_fail_steps_only(self):
        r = classify(FAILING, 1, [entry('second', 'flaky', '#1783')])
        self.assertEqual((r.status, r.expected), (sweep.XFAIL, ['second (#1783)']))
        r = classify(STEP_ERROR, 1, [entry('second', 'flaky')])
        self.assertEqual((r.status, r.new_failures), (sweep.FAIL, ['second (step error)']))

    def test_no_case_lines_is_an_error_even_when_listed(self):
        r = classify('ui-linux: Xvfb did not start\n', 1, [entry('second')])
        self.assertEqual(r.status, sweep.ERROR)

    def test_timeout_is_an_error(self):
        r = classify(PASSING, -15, timed_out=True)
        self.assertEqual((r.status, r.reason), (sweep.ERROR, 'timed out'))

    def test_missing_summary_is_an_error(self):
        text = FAILING.replace('2 cases — 1 passed, 1 failed\n', '')
        self.assertEqual(classify(text, 1, [entry('second')]).status, sweep.ERROR)

    def test_summary_disagreeing_with_case_lines_is_an_error(self):
        text = PASSING.replace('2 cases — 2 passed', '3 cases — 3 passed')
        self.assertEqual(classify(text, 0).status, sweep.ERROR)

    def test_reported_names_must_match_the_script(self):
        r = classify(PASSING, 0, declared=('first', 'second', 'third'))
        self.assertEqual(r.status, sweep.ERROR)
        self.assertIn("missing ['third']", r.reason)
        r = classify(PASSING, 0, declared=('first',))
        self.assertEqual(r.status, sweep.ERROR)
        self.assertIn("extra ['second']", r.reason)

    def test_duplicate_case_lines_are_an_error(self):
        text = PASSING.replace('case: second', 'case: first')
        self.assertEqual(classify(text, 0, declared=('first',)).status, sweep.ERROR)

    def test_exit_code_must_agree_with_the_cases(self):
        self.assertEqual(classify(PASSING, 1).status, sweep.ERROR)
        self.assertEqual(classify(FAILING, 0, [entry('second')]).status, sweep.ERROR)


class ExpectedList(unittest.TestCase):
    def test_parses_entries_comments_and_kind(self):
        entries = sweep.parse_expected(
            '# header\n\n'
            'doc-rulers.uit | ruler case | #808\n'
            'word-tables.uit | a case | #976 | error\n'
            'gantt-scroll.uit | b case | #1783 | flaky\n')
        self.assertEqual([(e.script, e.case, e.issue, e.kind, e.line) for e in entries], [
            ('doc-rulers.uit', 'ruler case', '#808', 'fail', 3),
            ('word-tables.uit', 'a case', '#976', 'error', 4),
            ('gantt-scroll.uit', 'b case', '#1783', 'flaky', 5)])

    def test_rejects_malformed_lines(self):
        for bad in ('doc-rulers.uit | case\n',             # no issue
                    'doc-rulers.uit | case | 808\n',       # issue without #
                    'doc-rulers.uit | case | #808 | odd\n',
                    'doc-rulers.uit | a | b | #808 | fail\n',  # a `|` in the case name
                    'doc-rulers | case | #808\n',
                    'doc-rulers.uit |  | #808\n'):
            with self.subTest(bad=bad), self.assertRaises(sweep.ListError):
                sweep.parse_expected(bad)

    def test_validation_finds_stale_and_duplicate_entries(self):
        with tempfile.TemporaryDirectory() as d:
            cases = Path(d)
            (cases / 'a.uit').write_text('test real case\n  ok\n', encoding='utf-8')
            ok = sweep.Entry('a.uit', 'real case', '#1', 'fail', 1)
            sweep.validate_expected([ok], cases)
            for entries, message in (
                    ([sweep.Entry('gone.uit', 'real case', '#1', 'fail', 2)], 'no script'),
                    ([sweep.Entry('a.uit', 'renamed case', '#1', 'fail', 2)], 'no case'),
                    ([ok, ok], 'listed twice')):
                with self.subTest(message=message):
                    with self.assertRaisesRegex(sweep.ListError, message):
                        sweep.validate_expected(entries, cases)

    def test_committed_list_is_current(self):
        entries = sweep.parse_expected(sweep.EXPECTED.read_text(encoding='utf-8'))
        sweep.validate_expected(entries, sweep.CASES)

    def test_committed_windows_list_is_current(self):
        text = sweep.EXPECTED_WINDOWS.read_text(encoding='utf-8')
        sweep.validate_expected(sweep.parse_expected(text), sweep.CASES)

    def test_windows_reads_its_own_list(self):
        self.assertEqual(sweep.default_expected('win32'), sweep.EXPECTED_WINDOWS)
        self.assertEqual(sweep.default_expected('linux'), sweep.EXPECTED)
        self.assertEqual(sweep.default_expected('darwin'), sweep.EXPECTED)


class Table(unittest.TestCase):
    def test_counts_line(self):
        rs = [sweep.Result('a.uit', sweep.PASS), sweep.Result('b.uit', sweep.XFAIL),
              sweep.Result('c.uit', sweep.ERROR, reason='timed out')]
        text = sweep.table(rs)
        self.assertIn('timed out', text)
        self.assertTrue(text.endswith('3 scripts: 1 pass, 1 xfail, 0 fail, 0 xpass, 1 error\n'))

    def test_skipped_scripts_are_counted_and_say_why(self):
        rs = [sweep.Result('a.uit', sweep.PASS),
              sweep.skipped('w.uit', 'os windows\ntest t\n  open x.xlsx\n')]
        self.assertEqual(rs[1].status, sweep.SKIP)
        text = sweep.table(rs)
        self.assertIn('os windows', text)
        self.assertTrue(text.endswith(
            '2 scripts: 1 pass, 0 xfail, 0 fail, 0 xpass, 0 error, 1 skipped\n'))


class SkipRun(unittest.TestCase):
    """A script for another system is skipped before anything is launched or
    looked for (#2195): no suite, no run directory of its own, exit 0."""

    def test_a_script_for_another_system_is_skipped_and_passes_the_run(self):
        other = 'linux' if sweep.platform_os(sweep.sys.platform) == 'windows' else 'windows'
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            script = d / 'elsewhere.uit'
            script.write_text(f'os {other}\ntest t\n  open x.xlsx\n', encoding='utf-8')
            fake = d / 'uiharness'
            fake.write_text('', encoding='utf-8')
            run = d / 'run'
            with contextlib.redirect_stdout(io.StringIO()) as printed:
                code = sweep.main([str(script), '--uiharness', str(fake),
                                   '--suite', str(d / 'no-suite'), '--run', str(run)])
            self.assertIn('SKIP  os ' + other, printed.getvalue())
            self.assertEqual(code, 0)
            summary = sweep.json.loads((run / 'summary.json').read_text(encoding='utf-8'))
            self.assertEqual([(r['script'], r['status']) for r in summary],
                             [('elsewhere.uit', sweep.SKIP)])
            self.assertFalse((run / 'elsewhere').exists())


class ScriptCommandTests(unittest.TestCase):
    ARGS = (Path('/c/doc-state.uit'), Path('/b/uiharness'), Path('/b/suite'),
            Path('/b'), Path('/r/doc-state'))

    def test_linux_runs_under_the_xvfb_wrapper(self):
        cmd = sweep.script_command('linux', *self.ARGS)
        self.assertEqual(cmd[1], str(sweep.UI_LINUX))
        self.assertEqual(cmd[2:5], ['--logs', str(Path('/r/doc-state/x11')), '--'])
        self.assertEqual(cmd[5:8], [str(Path('/b/uiharness')), 'run', str(Path('/c/doc-state.uit'))])
        self.assertNotIn('--desktop', cmd)

    def test_windows_runs_on_its_own_desktop_without_a_wrapper(self):
        cmd = sweep.script_command('win32', *self.ARGS)
        self.assertEqual(cmd[:4], [str(Path('/b/uiharness')), '--desktop', 'sweep-doc-state', 'run'])
        self.assertNotIn(str(sweep.UI_LINUX), cmd)
        self.assertEqual(cmd[-2:], ['--run', str(Path('/r/doc-state/harness'))])


class KillTreeTests(unittest.TestCase):
    class Proc:
        pid = 4242

    def test_windows_kills_the_process_tree(self):
        calls = []
        sweep.kill_tree(self.Proc(), 'win32', lambda cmd, **kw: calls.append(cmd))
        self.assertEqual(calls, [['taskkill', '/T', '/F', '/PID', '4242']])

    def test_linux_runs_nothing(self):
        calls = []
        sweep.kill_tree(self.Proc(), 'linux', lambda cmd, **kw: calls.append(cmd))
        self.assertEqual(calls, [])


if __name__ == '__main__':
    unittest.main()

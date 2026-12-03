"""Unit tests for scripts/check-dylib-exports.py (#2330, #2337).

The script is loaded as the module `check_dylib_exports`. The tests feed it
`nm`-shaped text and PE images built here, so no library, no `nm` and no
Windows are needed.

    python3 -m unittest discover -s scripts -p 'test_check_dylib_exports.py' -v
"""
import importlib.util
import io
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
import struct
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "check_dylib_exports", str(HERE / "check-dylib-exports.py")
)
cde = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cde)


def nm_lines(n):
    return "".join(f"{i:016x} T _RNvCs{i}_sym\n" for i in range(n))


def pe_image(names, functions=None, pe32_plus=True):
    """A minimal PE image with one section holding an export directory that
    lists `names` (and `functions` addresses, default one per name)."""
    functions = len(names) if functions is None else functions
    e_lfanew = 0x40
    opt_size = 112 + 16 * 8 if pe32_plus else 96 + 16 * 8
    section_va, raw_ptr = 0x1000, 0x400
    # The section: export directory (40), function RVAs, name RVAs, ordinals, strings.
    funcs_at = 40
    names_at = funcs_at + 4 * functions
    ords_at = names_at + 4 * len(names)
    strings_at = ords_at + 2 * len(names)
    strings, offsets = b"", []
    for n in names:
        offsets.append(strings_at + len(strings))
        strings += n.encode() + b"\0"
    body = bytearray(strings_at + len(strings))
    struct.pack_into(
        "<IIHHIIIIIII",
        body,
        0,
        0, 0, 0, 0, 0, 1,
        functions,
        len(names),
        section_va + funcs_at,
        section_va + names_at,
        section_va + ords_at,
    )
    for i, off in enumerate(offsets):
        struct.pack_into("<I", body, names_at + 4 * i, section_va + off)
    body[strings_at:] = strings

    img = bytearray(raw_ptr + len(body))
    img[0:2] = b"MZ"
    struct.pack_into("<I", img, 0x3C, e_lfanew)
    img[e_lfanew : e_lfanew + 4] = b"PE\0\0"
    coff = e_lfanew + 4
    struct.pack_into("<HHIIIHH", img, coff, 0x8664, 1, 0, 0, 0, opt_size, 0x2022)
    opt = coff + 20
    struct.pack_into("<H", img, opt, 0x20B if pe32_plus else 0x10B)
    count_at, dirs_at = (opt + 108, opt + 112) if pe32_plus else (opt + 92, opt + 96)
    struct.pack_into("<I", img, count_at, 16)
    struct.pack_into("<II", img, dirs_at, section_va, len(body))
    sec = opt + opt_size
    img[sec : sec + 8] = b".edata\0\0"
    struct.pack_into("<IIII", img, sec + 8, len(body), section_va, len(body), raw_ptr)
    img[raw_ptr:] = body
    return bytes(img)


def run_main(argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = cde.main(argv)
    return code, out.getvalue(), err.getvalue()


class CountTest(unittest.TestCase):
    def test_counts_defined_symbols_of_every_type(self):
        text = (
            "0000000000001000 T docxy_ext_register_v1\n"
            "0000000000002000 D SOME_STATIC\n"
            "0000000000003000 R SOME_CONST\n"
            "0000000000004000 W weak_defined\n"
        )
        self.assertEqual(len(cde.defined_names(text)), 4)

    def test_leaves_out_undefined_symbols_and_blank_lines(self):
        text = (
            "                 U malloc\n"
            "                 w __gmon_start__\n"
            "                 U <alloc::vec::Vec<T> as core::ops::Drop>::drop\n"
            "\n"
            "0000000000001000 T kept\n"
        )
        self.assertEqual(len(cde.defined_names(text)), 1)

    def test_a_demangled_name_with_spaces_is_one_symbol(self):
        text = "0000000000001000 T <pdfcraft_render::PageText as core::fmt::Debug>::fmt\n"
        self.assertEqual(
            cde.defined_names(text), ["<pdfcraft_render::PageText as core::fmt::Debug>::fmt"]
        )


class EstimateTest(unittest.TestCase):
    """Criterion 1 (#2337): the Linux count, times the profile's ratio, must
    stay within the Windows budget."""

    def boundary(self, profile):
        """The largest Linux count whose estimate is within the budget."""
        n = int(cde.WINDOWS_BUDGET / cde.RATIOS[profile])
        while cde.estimate(n + 1, profile) <= cde.WINDOWS_BUDGET:
            n += 1
        while cde.estimate(n, profile) > cde.WINDOWS_BUDGET:
            n -= 1
        return n

    def test_debug_passes_at_its_boundary_and_fails_one_past(self):
        n = self.boundary("debug")
        self.assertEqual(cde.verdict("lib.so", n, "debug")[1], 0)
        line, code = cde.verdict("lib.so", n + 1, "debug")
        self.assertEqual(code, 1)
        self.assertIn("LNK1189", line)

    def test_the_old_linux_limit_now_fails_in_debug(self):
        # #2337: 60,000 on Linux debug was about 66,600 on Windows, over the
        # cap, yet the old guard passed it.
        self.assertEqual(cde.verdict("lib.so", 60_000, "debug")[1], 1)
        # The ratios CI measured on the PDF engine's move (#2337, run
        # 47107299148: Windows DLL over Linux, one commit) stay under the
        # guard's, so it never passes what Windows refuses; release is
        # floored at 1.00.
        self.assertGreaterEqual(cde.RATIOS["debug"], 39_835 / 37_000)
        self.assertGreaterEqual(cde.RATIOS["release"], 33_730 / 35_995)
        self.assertGreaterEqual(cde.RATIOS["release"], 1.00)
        self.assertEqual(cde.RATIOS, {"debug": 1.09, "release": 1.00})

    def test_the_boundaries_are_the_budget_over_each_ratio(self):
        # floor(62,000 / 1.09) and 62,000 / 1.00.
        self.assertEqual(self.boundary("debug"), 56_880)
        self.assertEqual(self.boundary("release"), 62_000)

    def test_release_uses_its_own_smaller_ratio(self):
        self.assertLess(cde.RATIOS["release"], cde.RATIOS["debug"])
        n = self.boundary("release")
        self.assertGreater(n, self.boundary("debug"))
        self.assertEqual(cde.verdict("lib.so", n, "release")[1], 0)
        self.assertEqual(cde.verdict("lib.so", n + 1, "release")[1], 1)
        line, _ = cde.verdict("lib.so", 1000, "release")
        self.assertIn(f"release x{cde.RATIOS['release']:.2f}", line)

    def test_the_line_says_count_estimate_and_budget(self):
        line, code = cde.verdict("lib.so", 1000, "debug")
        self.assertEqual(code, 0)
        self.assertEqual(
            line,
            f"lib.so: 1000 exported symbols, about {cde.estimate(1000, 'debug')} on Windows "
            f"(debug x{cde.RATIOS['debug']:.2f}; budget 62,000 of 65,535)",
        )

    def test_the_budget_leaves_room_below_the_windows_cap(self):
        self.assertLess(cde.WINDOWS_BUDGET, cde.WINDOWS_CAP)
        self.assertEqual(cde.WINDOWS_CAP, 65_535)

    def test_profile_from_flag_then_path_then_debug(self):
        self.assertEqual(cde.profile_of("t/release/libdocxy_suite.so"), "release")
        self.assertEqual(cde.profile_of("t/debug/libdocxy_suite.so"), "debug")
        # An unknown path takes debug, the larger ratio.
        self.assertEqual(cde.profile_of("somewhere/libdocxy_suite.so"), "debug")
        self.assertEqual(cde.profile_of("release-notes/libdocxy_suite.so"), "debug")
        self.assertEqual(cde.profile_of("t/debug/libdocxy_suite.so", "release"), "release")
        self.assertEqual(cde.profile_of("t/release/deps/libdocxy_suite.so"), "release")

    def test_only_the_profile_folder_names_the_profile(self):
        # A `release` folder above the target dir is not the build's profile.
        self.assertEqual(cde.profile_of("/work/release/x/target/debug/libdocxy_suite.so"), "debug")
        self.assertEqual(cde.profile_of("/work/release/x/target/debug/deps/libdocxy_suite.so"), "debug")
        self.assertEqual(cde.profile_of("/work/debug/x/target/release/libdocxy_suite.so"), "release")


class PeTest(unittest.TestCase):
    """Criterion 2 (#2337): a DLL's own export count, read from its PE image."""

    def test_reads_functions_names_and_name_strings_pe32_plus_and_pe32(self):
        for plus in (True, False):
            img = pe_image(["docxy_ext_register_v1", "_RNvCs1_8pdfcraft6render"], functions=3, pe32_plus=plus)
            self.assertEqual(
                cde.pe_exports(img),
                (3, 2, ["docxy_ext_register_v1", "_RNvCs1_8pdfcraft6render"]),
            )

    def test_a_dll_counts_the_larger_of_functions_and_names_at_ratio_one(self):
        line, code = cde.dll_verdict("x.dll", 61_000, 62_000)
        self.assertEqual(code, 0)
        self.assertIn("62000 exports (functions 61000, names 62000", line)
        self.assertEqual(cde.dll_verdict("x.dll", 62_001, 10)[1], 1)
        self.assertEqual(cde.dll_verdict("x.dll", 10, 62_001)[1], 1)

    def test_no_export_directory_is_zero(self):
        img = bytearray(pe_image(["a"]))
        opt = 0x40 + 4 + 20
        struct.pack_into("<I", img, opt + 112, 0)
        self.assertEqual(cde.pe_exports(bytes(img)), (0, 0, []))

    def test_not_a_pe_says_why(self):
        for bad in (b"", b"\x7fELF....", b"MZ" + b"\0" * 0x3A + b"\x40\0\0\0" + b"XX"):
            with self.assertRaises(cde.NotPe):
                cde.pe_exports(bad)

    def test_main_checks_a_dll_without_nm(self):
        with tempfile.TemporaryDirectory() as d:
            dll = Path(d) / "docxy_suite.dll"
            dll.write_bytes(pe_image(["a", "b", "c"]))
            code, out, _ = run_main([str(dll)])
            self.assertEqual(code, 0)
            self.assertIn("3 exports (functions 3, names 3", out)
            code, _, err = run_main([str(dll), "--budget", "2"])
            self.assertEqual(code, 1)
            self.assertIn("LNK1189", err)
            dll.write_bytes(b"not a dll")
            code, _, err = run_main([str(dll)])
            self.assertEqual(code, 2)
            self.assertIn("not a readable DLL", err)


class ForbidTest(unittest.TestCase):
    """#2337: names of crates that must stay out of the dylib fail it."""

    def test_hits_are_names_holding_a_forbidden_substring(self):
        names = ["gpui::App::new", "pdfcraft_render::PageText::find", "<hayro::X as Y>::z", "lopdfish"]
        self.assertEqual(
            cde.forbidden(names, ["pdfcraft", "hayro"]),
            ["pdfcraft_render::PageText::find", "<hayro::X as Y>::z"],
        )
        self.assertEqual(cde.forbidden(names, []), [])

    def test_the_line_names_the_first_few_and_how_many_more(self):
        hits = [f"pdfcraft::f{i}" for i in range(7)]
        line, code = cde.forbid_verdict("lib.so", hits, ["pdfcraft"])
        self.assertEqual(code, 1)
        self.assertIn("7 exported names contain a forbidden crate (pdfcraft)", line)
        self.assertIn("pdfcraft::f4", line)
        self.assertNotIn("pdfcraft::f5", line)
        self.assertIn("(and 2 more)", line)
        self.assertEqual(cde.forbid_verdict("lib.so", [], ["pdfcraft"]), (None, 0))

    def test_a_dll_is_checked_by_its_export_names(self):
        with tempfile.TemporaryDirectory() as d:
            dll = Path(d) / "docxy_suite.dll"
            dll.write_bytes(pe_image(["ok_one", "_RNvCs1_15pdfcraft_render4find"]))
            code, _, err = run_main([str(dll), "--forbid", "pdfcraft,hayro"])
            self.assertEqual(code, 1)
            self.assertIn("1 exported names contain a forbidden crate", err)
            code, _, _ = run_main([str(dll), "--forbid", "hayro"])
            self.assertEqual(code, 0)

    def test_the_pdf_engine_crates_are_forbidden_by_default(self):
        self.assertEqual(
            cde.DEFAULT_FORBID, ("pdfcraft", "hayro", "lopdf", "craft_", "winprint", "vello")
        )
        with tempfile.TemporaryDirectory() as d:
            dll = Path(d) / "docxy_suite.dll"
            dll.write_bytes(pe_image(["ok_one", "_RNvCs1_8winprint5spool"]))
            code, _, err = run_main([str(dll)])
            self.assertEqual(code, 1)
            self.assertIn("forbidden crate (pdfcraft, hayro, lopdf, craft_, winprint, vello)", err)
            # `--forbid ''` checks none.
            code, _, _ = run_main([str(dll), "--forbid", ""])
            self.assertEqual(code, 0)


class LookupTest(unittest.TestCase):
    """Criterion 3 (#2337): a profile folder or a target dir, never `deps/`."""

    def test_a_file_a_profile_folder_and_a_target_dir(self):
        with tempfile.TemporaryDirectory() as d:
            t = Path(d)
            for prof in ("debug", "release"):
                (t / prof / "deps").mkdir(parents=True)
                (t / prof / "libdocxy_suite.so").write_bytes(b"")
            lib = t / "debug" / "libdocxy_suite.so"
            self.assertEqual(cde.libraries(lib), [(lib, None)])
            self.assertEqual(cde.libraries(t / "release"), [(t / "release" / "libdocxy_suite.so", None)])
            self.assertEqual(
                cde.libraries(t),
                [(t / "debug" / "libdocxy_suite.so", "debug"), (t / "release" / "libdocxy_suite.so", "release")],
            )

    def test_never_deps_and_nothing_found_is_exit_2(self):
        with tempfile.TemporaryDirectory() as d:
            t = Path(d)
            (t / "debug" / "deps").mkdir(parents=True)
            (t / "debug" / "deps" / "libdocxy_suite.so").write_bytes(b"")
            (t / "debug" / "deps" / "docxy_suite.dll").write_bytes(b"")
            self.assertEqual(cde.libraries(t), [])
            self.assertEqual(cde.libraries(t / "debug"), [])
            self.assertEqual(cde.libraries(t / "missing"), [])
            code, _, err = run_main([str(t)])
            self.assertEqual(code, 2)
            self.assertIn("no suite library", err)

    def test_a_target_dir_finds_a_windows_dll_by_name(self):
        with tempfile.TemporaryDirectory() as d:
            t = Path(d)
            (t / "release").mkdir()
            (t / "release" / "docxy_suite.dll").write_bytes(pe_image(["a"]))
            self.assertEqual(cde.libraries(t), [(t / "release" / "docxy_suite.dll", "release")])
            code, out, _ = run_main([str(t)])
            self.assertEqual(code, 0)
            self.assertIn("1 exports", out)


class CommandTest(unittest.TestCase):
    def test_nm_flags_per_platform(self):
        self.assertEqual(cde.nm_command("x", "linux"), ["nm", "-D", "--defined-only", "-C", "x"])
        self.assertEqual(cde.nm_command("x", "darwin"), ["nm", "-gU", "-C", "x"])


if __name__ == "__main__":
    unittest.main()

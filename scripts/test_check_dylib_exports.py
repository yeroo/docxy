"""Unit tests for scripts/check-dylib-exports.py (#2330).

The script is loaded as the module `check_dylib_exports`; the tests feed its
counting `nm`-shaped text, so no library and no `nm` are needed.

    python3 -m unittest discover -s scripts -p 'test_check_dylib_exports.py' -v
"""
import importlib.util
from pathlib import Path
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "check_dylib_exports", str(HERE / "check-dylib-exports.py")
)
cde = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cde)


def nm_lines(n):
    return "".join(f"{i:016x} T _RNvCs{i}_sym\n" for i in range(n))


class CountTest(unittest.TestCase):
    def test_counts_defined_symbols_of_every_type(self):
        text = (
            "0000000000001000 T docxy_ext_register_v1\n"
            "0000000000002000 D SOME_STATIC\n"
            "0000000000003000 R SOME_CONST\n"
            "0000000000004000 W weak_defined\n"
        )
        self.assertEqual(cde.count_exports(text), 4)

    def test_leaves_out_undefined_symbols_and_blank_lines(self):
        text = (
            "                 U malloc\n"
            "                 w __gmon_start__\n"
            "\n"
            "0000000000001000 T kept\n"
        )
        self.assertEqual(cde.count_exports(text), 1)


class VerdictTest(unittest.TestCase):
    def test_under_the_limit_passes_and_says_the_count(self):
        line, code = cde.verdict("lib.so", cde.count_exports(nm_lines(9)), 10)
        self.assertEqual(code, 0)
        self.assertEqual(line, "lib.so: 9 exported symbols (max 10)")

    def test_at_the_limit_passes(self):
        _, code = cde.verdict("lib.so", cde.count_exports(nm_lines(10)), 10)
        self.assertEqual(code, 0)

    def test_over_the_limit_fails_naming_the_cap(self):
        line, code = cde.verdict("lib.so", cde.count_exports(nm_lines(11)), 10)
        self.assertEqual(code, 1)
        self.assertIn("lib.so: 11 exported symbols (max 10)", line)
        self.assertIn("LNK1189", line)

    def test_the_default_max_leaves_room_below_the_windows_cap(self):
        self.assertLess(cde.DEFAULT_MAX, 65_535)


class CommandTest(unittest.TestCase):
    def test_nm_flags_per_platform(self):
        self.assertEqual(cde.nm_command("x", "linux"), ["nm", "-D", "--defined-only", "x"])
        self.assertEqual(cde.nm_command("x", "darwin"), ["nm", "-gU", "x"])


if __name__ == "__main__":
    unittest.main()

"""Regression tests for check-windows-smoke.py (issue #184).

A required case deleted/renamed/ignored in vela-core must not be
substituted by a same-named pass from another test binary in the log.
"""
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("check-windows-smoke.py")
MOD = runpy.run_path(str(SCRIPT))
REQUIRED = MOD["REQUIRED"]
check = MOD["check"]

CORE_LIB = (
    "     Running unittests src\\lib.rs "
    "(target\\release\\build\\vela-core/5eea60d5ce84898f\\out\\"
    "vela_core-5eea60d5ce84898f.exe)"
)
DESKTOP = (
    "     Running unittests src\\main.rs "
    "(target\\release\\build\\vela-desktop/0123456789abcdef\\out\\"
    "vela_desktop-0123456789abcdef.exe)"
)
INTEGRATION = (
    "     Running tests\\windows_orchestration_acceptance.rs "
    "(target\\release\\build\\vela-core/5a6a4839f13e9a0d\\out\\"
    "windows_orchestration_acceptance-5a6a4839f13e9a0d.exe)"
)


def passes(names=REQUIRED):
    return [f"test {name} ... ok" for name in names]


def log(*sections):
    lines = []
    for header, body in sections:
        if header:
            lines.append(header)
        lines.extend(body)
        lines.append("test result: ok. 1 passed; 0 failed")
    return "\n".join(lines)


class CheckWindowsSmokeTest(unittest.TestCase):
    def test_passes_in_core_lib_section_count(self):
        check(log((DESKTOP, ["test tests::other ... ok"]), (CORE_LIB, passes())))

    def test_ansi_coloured_header_counts(self):
        coloured = CORE_LIB.replace("Running", "\x1b[1m\x1b[92mRunning\x1b[0m")
        check(log((coloured, passes())))

    def test_same_names_in_other_binary_do_not_substitute(self):
        with self.assertRaises(SystemExit) as ctx:
            check(log((CORE_LIB, []), (DESKTOP, passes())))
        self.assertIn("passed only outside the vela-core lib tests", str(ctx.exception))

    def test_same_names_in_integration_binary_do_not_substitute(self):
        with self.assertRaises(SystemExit):
            check(log((INTEGRATION, passes()), (CORE_LIB, [])))

    def test_doc_tests_section_does_not_substitute(self):
        with self.assertRaises(SystemExit):
            check(log(("   Doc-tests vela_core", passes()), (CORE_LIB, [])))

    def test_log_without_binary_headers_is_rejected(self):
        with self.assertRaises(SystemExit) as ctx:
            check("\n".join(passes()))
        self.assertIn("no vela-core lib test section", str(ctx.exception))

    def test_one_missing_case_is_named(self):
        with self.assertRaises(SystemExit) as ctx:
            check(log((CORE_LIB, passes(REQUIRED[:-1])), (DESKTOP, passes(REQUIRED[-1:]))))
        self.assertIn(REQUIRED[-1], str(ctx.exception))
        self.assertNotIn(REQUIRED[0], str(ctx.exception).split("missing")[-1])


class RunWindowsReleaseTestsTest(unittest.TestCase):
    def test_merges_stderr_into_log_and_preserves_exit_code(self):
        runner = SCRIPT.with_name("run-windows-release-tests.py")
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "tests.log"
            proc = subprocess.run(
                [
                    sys.executable, str(runner), str(log), "--",
                    sys.executable, "-c",
                    "import sys; print('out', flush=True);"
                    " print('err', file=sys.stderr, flush=True); sys.exit(3)",
                ],
                capture_output=True, text=True,
            )
            self.assertEqual(proc.returncode, 3)
            self.assertEqual(log.read_text().splitlines(), ["out", "err"])
            self.assertEqual(proc.stdout.splitlines(), ["out", "err"])


if __name__ == "__main__":
    unittest.main()

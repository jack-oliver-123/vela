import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("verify-codex-acp-bundle.py")
MOD = runpy.run_path(str(SCRIPT))
PACKAGE, ENTRY, NAME, VERSION = (MOD[k] for k in ("PACKAGE", "ENTRY", "NAME", "VERSION"))


class BundleTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.put("node.exe", "not an executable")
        self.put(ENTRY, "throw new Error('must not execute');")
        self.put(f"{PACKAGE}/package.json", json.dumps(
            {"name": NAME, "version": VERSION, "bin": {"codex-acp": "dist/index.js"}}
        ))
        self.put("package-lock.json", json.dumps(
            {"packages": {PACKAGE: {"version": VERSION}}}
        ))
        self.put("node_modules/dependency/index.js", "synthetic dependency")
        self.sha = MOD["inspect"](self.root)["bundleSha256"]

    def put(self, path, value):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(value, encoding="utf-8")
        return file

    def cli(self, expected=None):
        return subprocess.run([
            sys.executable, "-I", "-B", str(SCRIPT), "--bundle", str(self.root),
            "--expected-sha256", self.sha if expected is None else expected,
        ], capture_output=True, text=True)

    def test_prepare(self):
        result = self.cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["liveValidation"], "NOT RUN")

    def test_reject_changed_runtime_entry_or_installed_dependency(self):
        for name in ("node.exe", ENTRY, "node_modules/dependency/index.js", "package-lock.json"):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b" ")
                self.assertNotEqual(self.cli().returncode, 0)
                path.write_bytes(original)
        self.put("node_modules/extra.js", "extra")
        self.assertNotEqual(self.cli().returncode, 0)

    def test_reject_missing_dependency(self):
        (self.root / "node_modules/dependency/index.js").unlink()
        self.assertNotEqual(self.cli().returncode, 0)

    def test_reject_bad_expected_digest(self):
        self.assertNotEqual(self.cli("").returncode, 0)
        self.assertNotEqual(self.cli("00" * 32).returncode, 0)

    def test_reject_links(self):
        import os
        alias = self.root / "alias"
        os.link(self.root / "node.exe", alias)
        self.assertIn("single-link", self.cli().stderr)
        alias.unlink()
        try:
            alias.symlink_to(self.root / "node.exe")
        except OSError:
            self.skipTest("symlinks unavailable")
        self.assertIn("links and reparse points", self.cli().stderr)

    def test_reject_case_alias(self):
        if (self.root / "NODE.EXE").exists():
            self.skipTest("case distinctions unavailable")
        self.put("NODE.EXE", "alias")
        self.assertIn("ambiguous", self.cli().stderr)


if __name__ == "__main__":
    unittest.main()

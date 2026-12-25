"""Run the Windows release test suite with stderr merged into the log.

Cargo prints the per-binary `Running ...` headers to stderr while
libtest results go to stdout; check-windows-smoke.py needs both in one
interleaved log to attribute passes to the vela-core lib tests
(issue #184). PowerShell pipelines only capture stdout, and cmd.exe
redirection quoting proved unreliable, so merge the streams here.
Output is echoed live and the cargo exit code is preserved.
"""
import subprocess
import sys
from pathlib import Path

COMMAND = [
    "cargo", "test", "--release", "--locked",
    "-p", "vela-desktop", "-p", "vela-core", "-p", "vela-native",
    "--", "--test-threads=1", "--format", "pretty", "--color", "never",
]


def main(argv):
    log = Path(argv[1])
    # Optional explicit command after `--`, used by the regression tests.
    command = argv[3:] if len(argv) > 3 and argv[2] == "--" else COMMAND
    with log.open("wb") as sink:
        proc = subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
        )
        assert proc.stdout is not None
        for line in proc.stdout:
            sink.write(line)
            sink.flush()
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
        return proc.wait()


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

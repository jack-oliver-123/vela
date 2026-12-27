"""Require actual libtest passes from the Windows release suite.

The eight required cases all live in the vela-core library unit tests.
Cargo runs many test binaries into one log (desktop/core/native unit
tests, integration tests, doc tests) and libtest result lines carry no
binary name, so a same-named test in another binary must not substitute
for a deleted, renamed or ignored required case. A pass therefore only
counts inside the `Running unittests src\\lib.rs (...\\vela_core-<hash>.exe)`
section; the workflows merge cargo's stderr (which carries the Running
headers) into the log for this.
"""
import os
import re
import sys
from pathlib import Path

REQUIRED = (
    "tests::acp_fixture_smoke_deny_allow_diff_and_commit",
    "tests::cancelled_approval_is_denied_once_and_never_replayed",
    "tests::terminals_are_interactive_isolated_and_reaped_with_their_task",
    "tests::stopping_a_task_closes_its_terminal",
    "tests::five_managed_tasks_isolate_approvals_ports_checkpoints_and_stop_audits",
    "tests::restart_settles_only_unconfirmed_prompts_and_does_not_replay_them",
    "scheduler_model::tests::failure_does_not_block_an_independent_branch_and_merge_waits_for_retry",
    "scheduler_model::tests::versioned_journal_survives_a_sqlite_transaction_and_reopen_without_relaunch",
)

ANSI = re.compile(r"\x1b\[[0-9;]*m")
HEADER = re.compile(r"^(?:Running|Doc-tests)\s+(.*)$")
CORE_LIB = re.compile(r"^unittests src[/\\]lib\.rs \(.*[/\\]vela_core-[0-9a-f]+\.exe\)$")


def check(log):
    section = None
    saw_core_lib = False
    passed = set()
    elsewhere = set()
    for raw in log.splitlines():
        line = ANSI.sub("", raw).strip()
        header = HEADER.match(line)
        if header:
            section = header.group(1).strip()
            saw_core_lib = saw_core_lib or bool(CORE_LIB.match(section))
            continue
        for name in REQUIRED:
            if line == f"test {name} ... ok":
                if section is not None and CORE_LIB.match(section):
                    passed.add(name)
                else:
                    elsewhere.add(name)
    missing = [name for name in REQUIRED if name not in passed]
    if missing:
        problems = []
        if not saw_core_lib:
            problems.append(
                "no vela-core lib test section "
                "(Running unittests src\\lib.rs ... vela_core-<hash>.exe) in log"
            )
        substituted = [name for name in missing if name in elsewhere]
        if substituted:
            problems.append(
                "passed only outside the vela-core lib tests: "
                + ", ".join(substituted)
            )
        problems.append("missing Windows smoke passes: " + ", ".join(missing))
        raise SystemExit("; ".join(problems))


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_text(encoding="utf-8-sig", errors="replace"))
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as summary:
            print("### Windows smoke (local ACP fixture)", file=summary)
            for name in REQUIRED:
                print(f"- PASS `vela-core lib {name}`", file=summary)

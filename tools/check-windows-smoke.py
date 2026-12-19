"""Require actual libtest passes from the Windows release suite."""
import os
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


def check(log):
    lines = set(log.splitlines())
    missing = [name for name in REQUIRED if f"test {name} ... ok" not in lines]
    if missing:
        raise SystemExit("Missing Windows smoke passes: " + ", ".join(missing))


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_text(encoding="utf-8-sig"))
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        print("### Windows smoke (local ACP fixture)", file=summary)
        for name in REQUIRED:
            print(f"- PASS `{name}`", file=summary)

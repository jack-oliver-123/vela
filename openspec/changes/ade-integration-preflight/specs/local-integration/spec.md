## ADDED Requirements

### Requirement: Inspect local integration without starting it

The review panel SHALL provide explicit read-only inspection of the current managed task and its existing local integration conditions. It MUST NOT execute verification, create a worktree, integrate, submit, approve or initiate any remote Git operation.

#### Scenario: Main worktree already contains the task commit

- **WHEN** the main worktree is on a selected local target branch whose history already contains the current task commit
- **THEN** the preflight reports no independent commits even when the two HEADs differ

#### Scenario: Condition is untrusted, unknown or stale

- **WHEN** the task is untrusted, a read is unavailable, the displayed task changes or the user refreshes Diff
- **THEN** the panel does not retain or present an old ready state
- **AND** it does not display raw configuration, secret values or backend diagnostics

## ADDED Requirements

### Requirement: Attach draft feedback to a working Diff line

The application SHALL distinguish old-side deletions from new-side additions and context. It SHALL allow the operator to create, edit, delete and manually copy per-session review drafts without sending a prompt or external comment.

#### Scenario: Copy feedback without original source
- **WHEN** an operator adds a draft on a text line and manually copies usable drafts
- **THEN** the copy contains only the repository-relative path, old/new side and line number, and the entered comment
- **AND** it does not contain the original diff line or local absolute path

#### Scenario: A refresh changes the working Diff
- **WHEN** a successful refresh returns changed diff content
- **THEN** all previous anchors are explicitly marked stale
- **AND** stale comments remain editable but are not copied

#### Scenario: Open a commit preview or another session
- **WHEN** the operator opens a commit preview or another session
- **THEN** the first session's working tree comments do not appear on that surface
- **AND** reopening the same working session retains its in-window drafts

## ADDED Requirements

### Requirement: Open the quick switch from the application window

The application SHALL expose a quick switch action in the sidebar and on Control+K or Command+K. It SHALL NOT capture the shortcut when an editor, another active modal, or a focused chat with a pending approval owns keyboard input.

#### Scenario: Find a session by project, branch and status
- **WHEN** the operator opens quick switch and searches a project and a branch, then chooses a status
- **THEN** only sessions matching the search and status can be selected
- **AND** choosing a result opens that real session without submitting a prompt or approving any request

#### Scenario: Cancel or compose
- **WHEN** the operator cancels via Escape outside active composition
- **THEN** focus returns to the original control when it still exists
- **AND** Enter during IME composition does not select a result

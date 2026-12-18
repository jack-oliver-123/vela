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

### Requirement: Surface recently opened sessions without replacing task priority

The quick-switch palette SHALL distinguish sessions that the operator explicitly opened and whose transcript loaded in the same connected environment and project. This window-local history MUST NOT become an automatic cross-environment navigation action.

#### Scenario: Successful opens during routine navigation
- **WHEN** the operator explicitly opens two regular sessions from the same project and both transcript reads succeed
- **THEN** the most recently opened session ranks first within the regular group when there is no query or state filter
- **AND** urgent or running groups remain ahead

#### Scenario: Unavailable or changed snapshot
- **WHEN** the session list is unavailable, a transcript fails, the task is removed or another environment or project is selected
- **THEN** the stale or unrelated visit MUST NOT appear as a recently opened session in the current list

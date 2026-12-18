## ADDED Requirements

### Requirement: Manually prepare context for another existing session

A user MAY select another available session in the same project and connected environment. The application SHALL NOT populate the handoff editor from source messages or logs.

#### Scenario: Apply a reviewed handoff to an empty target
- **WHEN** the operator reviews handwritten text and explicitly chooses to place it in the target
- **THEN** the target composer holds that text as a draft
- **AND** no message, agent action, approval or external operation is triggered

#### Scenario: Protect an existing draft
- **WHEN** the target already has draft text
- **THEN** the application SHALL require explicit append confirmation and preserve the old text exactly
- **AND** undo on an untouched result restores the old draft

#### Scenario: Cancel, switch or edit after preview
- **WHEN** the operator cancels, the source or environment changes, or the target draft revision has changed
- **THEN** the old preview SHALL NOT write a draft into any session

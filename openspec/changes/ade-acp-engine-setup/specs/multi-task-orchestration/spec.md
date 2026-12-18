## ADDED Requirements

### Requirement: Preserve external ACP engine arguments

The application SHALL pass one unmodified string per argument field, in visible order. No field SHALL produce no arguments, while a blank field SHALL produce one empty argument.

#### Scenario: Windows path and literal arguments
- **WHEN** an operator enters an argument with a Windows path containing spaces and an empty argument
- **THEN** the application submits the path as one exact argument and the empty string as a separate argument

### Requirement: Separate saving from probing

The application SHALL NOT probe an executable merely because its configuration was saved. Probe actions SHALL refer to one existing profile ID.

#### Scenario: Existing profile probe does not return
- **WHEN** a profile was saved and its explicit probe fails to return a result
- **THEN** the operator can retry the probe on the same profile without registering another one

#### Scenario: Save result is unknown
- **WHEN** registration does not return a profile ID
- **THEN** the operator can check the configuration list before attempting registration again
- **AND** an identical profile can be used without adding a duplicate

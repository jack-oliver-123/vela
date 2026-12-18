export interface EngineSetup {
  name: string;
  command: string;
  args: string[];
}

export function buildEngineSetup(
  name: string,
  command: string,
  rows: readonly { value: string }[],
): EngineSetup | null {
  const args = rows.map(({ value }) => value);
  const clean = { name: name.trim(), command: command.trim(), args };
  return clean.name && clean.command && [clean.name, clean.command, ...args].every((part) => !part.includes('\0'))
    ? clean
    : null;
}

export function hasMatchingEngine(
  engines: readonly { name: string; command: string | null; args: readonly string[] }[],
  setup: EngineSetup,
): boolean {
  return engines.some((engine) =>
    engine.name === setup.name &&
    engine.command === setup.command &&
    engine.args.length === setup.args.length &&
    engine.args.every((arg, index) => arg === setup.args[index]),
  );
}

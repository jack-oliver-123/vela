const shortcuts = {
  b: 'layout.toggleSidebar',
  '\\': 'layout.toggleReview',
} as const;

type CommandId = (typeof shortcuts)[keyof typeof shortcuts];

export function createCommandRegistry(commands: Record<CommandId, () => void>) {
  function execute(id: CommandId) {
    commands[id]();
  }

  function onKeydown(event: KeyboardEvent) {
    if (!event.ctrlKey && !event.metaKey) return;
    const key = event.key.toLowerCase();
    if (key !== 'b' && key !== '\\') return;
    event.preventDefault();
    execute(shortcuts[key]);
  }

  return { execute, onKeydown };
}

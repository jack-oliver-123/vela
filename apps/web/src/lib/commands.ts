export type CommandId = 'layout.toggleSidebar' | 'layout.toggleReview';

const shortcuts = new Map<string, CommandId>([
  ['b', 'layout.toggleSidebar'],
  ['\\', 'layout.toggleReview'],
]);

export function createCommandRegistry(commands: Record<CommandId, () => void>) {
  function execute(id: CommandId) {
    commands[id]();
  }

  function onKeydown(event: KeyboardEvent) {
    if (!event.ctrlKey && !event.metaKey) return;
    const id = shortcuts.get(event.key.toLowerCase());
    if (!id) return;
    event.preventDefault();
    execute(id);
  }

  return { execute, onKeydown };
}

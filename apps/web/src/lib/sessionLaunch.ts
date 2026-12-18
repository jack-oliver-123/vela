export function previewForRepository<T extends { repoId: string }>(preview: T | null, repoId: string | null): T | null {
  return preview?.repoId === repoId ? preview : null;
}

export function canLaunchSession(text: string, trusted: boolean, engineStatus: string | undefined, busy: boolean) {
  return text.trim().length > 0 && trusted && engineStatus === 'verified' && !busy;
}

export async function launchSession(
  create: () => Promise<string>,
  send: (id: string) => Promise<void>,
): Promise<{ id: string; failure?: { cause: unknown } }> {
  const id = await create();
  try {
    await send(id);
    return { id };
  } catch (cause) {
    return { id, failure: { cause } };
  }
}

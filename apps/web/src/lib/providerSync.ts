import { api } from './api';

let inflight: Promise<void> | null = null;

/** Push non-sensitive provider metadata and host-held keys into the WSL
 * core's in-memory cache over the authenticated bridge before a turn.
 * Never writes secrets to the WSL filesystem. */
export function syncProvidersForWsl(): Promise<void> {
  if (inflight) return inflight;
  inflight = (async () => {
    const snapshot = await api.snapshot();
    const env = snapshot.environment;
    if (!env.environment) return;
    const [providers, defaultModel] = await Promise.all([
      api.providers(),
      api.defaultModel(),
    ]);
    await api.syncProviders(
      providers,
      providers.map((provider) => ({ providerId: provider.id, apiKey: null })),
      defaultModel,
    );
  })().finally(() => {
    inflight = null;
  });
  return inflight;
}

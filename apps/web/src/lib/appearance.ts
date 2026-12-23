export type ThemeMode = 'system' | 'light' | 'dark';
export type MaterialMode = 'glass' | 'reduced';

export const THEME_STORAGE_KEY = 'vela.theme';
export const MATERIAL_STORAGE_KEY = 'vela.material';

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function readThemeMode(storage?: StorageLike): ThemeMode {
  try {
    const raw = (storage ?? window.localStorage).getItem(THEME_STORAGE_KEY);
    return raw === 'light' || raw === 'dark' || raw === 'system' ? raw : 'system';
  } catch {
    return 'system';
  }
}

export function writeThemeMode(mode: ThemeMode, storage?: StorageLike): void {
  try {
    (storage ?? window.localStorage).setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // Ignore storage quota or restricted context errors.
  }
}

export function readMaterialMode(storage?: StorageLike): MaterialMode {
  try {
    const raw = (storage ?? window.localStorage).getItem(MATERIAL_STORAGE_KEY);
    return raw === 'reduced' || raw === 'glass' ? raw : 'glass';
  } catch {
    return 'glass';
  }
}

export function writeMaterialMode(mode: MaterialMode, storage?: StorageLike): void {
  try {
    (storage ?? window.localStorage).setItem(MATERIAL_STORAGE_KEY, mode);
  } catch {
    // Ignore storage quota or restricted context errors.
  }
}

export function resolveDarkTheme(theme: ThemeMode, systemDark: boolean): boolean {
  return theme === 'dark' ? true : theme === 'light' ? false : systemDark;
}

export function applyAppearance(
  theme: ThemeMode,
  material: MaterialMode,
  systemDark: boolean,
  target: HTMLElement = document.documentElement,
): boolean {
  const isDark = resolveDarkTheme(theme, systemDark);
  target.classList.toggle('dark', isDark);
  target.setAttribute('data-reduced-transparency', material === 'reduced' ? 'true' : 'false');
  return isDark;
}

export function bindWindowFocus(
  win: Pick<Window, 'addEventListener' | 'removeEventListener'> & {
    document: Pick<Document, 'hasFocus' | 'documentElement'>;
  } = window,
): () => void {
  const root = win.document.documentElement;
  const setFocused = (focused: boolean) => {
    root.setAttribute('data-focused', focused ? 'true' : 'false');
  };
  const onFocus = () => setFocused(true);
  const onBlur = () => setFocused(false);

  setFocused(typeof win.document.hasFocus === 'function' ? win.document.hasFocus() : true);
  win.addEventListener('focus', onFocus);
  win.addEventListener('blur', onBlur);
  return () => {
    win.removeEventListener('focus', onFocus);
    win.removeEventListener('blur', onBlur);
  };
}

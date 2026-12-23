import { describe, expect, it } from 'vitest';
import {
  applyAppearance,
  bindWindowFocus,
  MATERIAL_STORAGE_KEY,
  readMaterialMode,
  readThemeMode,
  resolveDarkTheme,
  THEME_STORAGE_KEY,
  writeMaterialMode,
  writeThemeMode,
} from './appearance';

function memoryStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => {
      map.set(key, value);
    },
  };
}

function fakeElement() {
  const classes = new Set<string>();
  const attrs = new Map<string, string>();
  return {
    classList: {
      toggle: (name: string, force?: boolean) => {
        const next = force ?? !classes.has(name);
        if (next) classes.add(name);
        else classes.delete(name);
        return next;
      },
      contains: (name: string) => classes.has(name),
    },
    setAttribute: (name: string, value: string) => {
      attrs.set(name, value);
    },
    getAttribute: (name: string) => attrs.get(name) ?? null,
  };
}

describe('appearance helpers', () => {
  it('persists and falls back theme and material preferences', () => {
    const storage = memoryStorage();
    expect(readThemeMode(storage)).toBe('system');
    expect(readMaterialMode(storage)).toBe('glass');

    writeThemeMode('dark', storage);
    writeMaterialMode('reduced', storage);
    expect(readThemeMode(storage)).toBe('dark');
    expect(readMaterialMode(storage)).toBe('reduced');

    storage.setItem(THEME_STORAGE_KEY, 'invalid');
    storage.setItem(MATERIAL_STORAGE_KEY, 'blur');
    expect(readThemeMode(storage)).toBe('system');
    expect(readMaterialMode(storage)).toBe('glass');
  });

  it('resolves dark mode and applies html attributes', () => {
    expect(resolveDarkTheme('system', true)).toBe(true);
    expect(resolveDarkTheme('system', false)).toBe(false);
    expect(resolveDarkTheme('light', true)).toBe(false);
    expect(resolveDarkTheme('dark', false)).toBe(true);

    const el = fakeElement();
    expect(applyAppearance('dark', 'reduced', false, el as unknown as HTMLElement)).toBe(true);
    expect(el.classList.contains('dark')).toBe(true);
    expect(el.getAttribute('data-reduced-transparency')).toBe('true');

    expect(applyAppearance('light', 'glass', true, el as unknown as HTMLElement)).toBe(false);
    expect(el.classList.contains('dark')).toBe(false);
    expect(el.getAttribute('data-reduced-transparency')).toBe('false');
  });

  it('tracks window focus and cleans up listeners', () => {
    const listeners = new Map<string, Set<() => void>>();
    const el = fakeElement();
    const fakeWin = {
      document: {
        hasFocus: () => true,
        documentElement: el as unknown as HTMLElement,
      },
      addEventListener: (event: string, fn: () => void) => {
        if (!listeners.has(event)) listeners.set(event, new Set());
        listeners.get(event)!.add(fn);
      },
      removeEventListener: (event: string, fn: () => void) => {
        listeners.get(event)?.delete(fn);
      },
    };

    const dispose = bindWindowFocus(fakeWin as unknown as Window);
    expect(el.getAttribute('data-focused')).toBe('true');

    listeners.get('blur')!.forEach((fn) => fn());
    expect(el.getAttribute('data-focused')).toBe('false');

    listeners.get('focus')!.forEach((fn) => fn());
    expect(el.getAttribute('data-focused')).toBe('true');

    dispose();
    expect(listeners.get('blur')!.size).toBe(0);
    expect(listeners.get('focus')!.size).toBe(0);
  });
});

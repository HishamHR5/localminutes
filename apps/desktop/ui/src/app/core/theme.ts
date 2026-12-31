import { signal } from '@angular/core';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

/** "system" follows the macOS appearance. */
export type ThemeChoice = 'system' | 'light' | 'dark';

const KEY = 'lm-theme';

function read(): ThemeChoice {
  try {
    const v = localStorage.getItem(KEY);
    return v === 'light' || v === 'dark' ? v : 'system';
  } catch {
    return 'system';
  }
}

/** The theme that the user chose. All windows share it (local storage). */
export const themeChoice = signal<ThemeChoice>(read());

/**
 * Applies a choice to this window: the CSS tokens (data-theme on <html>) and
 * the native window (title bar buttons, scroll bars, menus).
 */
function apply(choice: ThemeChoice): void {
  const root = document.documentElement;
  if (choice === 'system') root.removeAttribute('data-theme');
  else root.setAttribute('data-theme', choice);
  if (isTauri()) {
    void getCurrentWindow()
      .setTheme(choice === 'system' ? null : choice)
      .catch(() => undefined);
  }
}

/** Saves and applies a choice. The other windows apply it too. */
export function setThemeChoice(choice: ThemeChoice): void {
  try {
    localStorage.setItem(KEY, choice);
  } catch {
    // No storage: the choice lasts until the window closes.
  }
  themeChoice.set(choice);
  apply(choice);
}

/** Applies the saved choice now and when another window changes it. Call once, before the app starts. */
export function initTheme(): void {
  apply(themeChoice());
  const sync = () => {
    const c = read();
    if (c !== themeChoice()) {
      themeChoice.set(c);
      apply(c);
    }
  };
  window.addEventListener('storage', (e) => {
    if (e.key === KEY) sync();
  });
  // A second check, for windows that do not get the storage event.
  window.addEventListener('focus', sync);
  document.addEventListener('visibilitychange', sync);
}

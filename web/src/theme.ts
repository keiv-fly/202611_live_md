import { el } from './dom';

const storageKey = 'folio/appearance';
const system = matchMedia('(prefers-color-scheme: dark)');
type Theme = 'light' | 'dark';

function readPreference(): Theme | undefined {
  try {
    const saved = localStorage.getItem(storageKey);
    if (saved === 'light' || saved === 'dark') return saved;
  } catch {}
}

let preference = readPreference();
export const isDark = () => document.documentElement.dataset.theme === 'dark';

function updateButton(control: HTMLButtonElement) {
  control.textContent = isDark() ? '☀' : '☾';
  control.title = isDark() ? 'Switch to light theme' : 'Switch to dark theme';
  control.setAttribute('aria-label', control.title);
}

function apply() {
  const theme = preference ?? (system.matches ? 'dark' : 'light');
  if (document.documentElement.dataset.theme === theme) return;
  document.documentElement.dataset.theme = theme;
  document.querySelectorAll<HTMLButtonElement>('button.appearance').forEach(updateButton);
  document.dispatchEvent(new Event('themechange'));
}

apply();
system.addEventListener('change', apply);
window.addEventListener('storage', event => {
  if (event.key !== storageKey && event.key !== null) return;
  preference = readPreference();
  apply();
});

export function themeControl() {
  const control = el('button', 'appearance');
  control.type = 'button';
  updateButton(control);
  control.onclick = () => {
    preference = isDark() ? 'light' : 'dark';
    try { localStorage.setItem(storageKey, preference); } catch {}
    apply();
  };
  return control;
}

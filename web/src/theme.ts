import { el } from './dom';

const storageKey = 'folio/appearance';
const system = matchMedia('(prefers-color-scheme: dark)');
type Preference = 'system' | 'light' | 'dark';
function read(): Preference {
  try {
    const saved = localStorage.getItem(storageKey);
    if (saved === 'light' || saved === 'dark') return saved;
  } catch {}
  return 'system';
}
const choices = [
  ['system', 'System theme', '▣'],
  ['light', 'Light theme', '☀'],
  ['dark', 'Dark theme', '☾'],
] as const;
let preference = read();
export const isDark = () => document.documentElement.dataset.theme === 'dark';
function apply() {
  for (const control of document.querySelectorAll<HTMLElement>('.appearance [data-preference]')) {
    control.setAttribute('aria-pressed', String(control.dataset.preference === preference));
  }
  const theme = preference === 'system' ? (system.matches ? 'dark' : 'light') : preference;
  if (document.documentElement.dataset.theme === theme) return;
  document.documentElement.dataset.theme = theme;
  document.dispatchEvent(new Event('themechange'));
}
apply();
system.addEventListener('change', apply);
window.addEventListener('storage', event => {
  if (event.key !== storageKey && event.key !== null) return;
  preference = read();
  apply();
});
export function themeControl() {
  const group = el('div', 'appearance');
  group.setAttribute('role', 'group');
  group.setAttribute('aria-label', 'Color theme');
  for (const [value, label, icon] of choices) {
    const control = el('button', '', icon);
    control.type = 'button';
    control.title = label;
    control.dataset.preference = value;
    control.setAttribute('aria-label', label);
    control.setAttribute('aria-pressed', String(value === preference));
    control.onclick = () => {
      preference = value;
      try { localStorage.setItem(storageKey, preference); } catch {}
      apply();
    };
    group.append(control);
  }
  return group;
}

import '@vscode/codicons/dist/codicon.css';

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = '', text = '') {
  const node = document.createElement(tag);
  node.className = cls;
  node.textContent = text;
  return node;
}
export function button(label: string, action: () => unknown, cls = '') {
  const b = el('button',cls,label);
  b.type = 'button';
  b.onclick = () => void Promise.resolve().then(action).catch(report);
  return b;
}
export function icon(name: string) {
  const glyph = el('span', 'codicon codicon-' + name);
  glyph.setAttribute('aria-hidden', 'true');
  return glyph;
}
export function markdownIcon() {
  const glyph = el('span', 'md-icon');
  glyph.setAttribute('aria-hidden', 'true');
  return glyph;
}
export function iconButton(name: string, label: string, action: () => unknown, cls = '') {
  const control = button('', action, 'icon-button ' + cls);
  control.append(icon(name));
  control.title = label;
  control.setAttribute('aria-label', label);
  return control;
}
export function report(error: unknown) {
  const node = document.querySelector<HTMLElement>('#notice')!;
  node.textContent = error instanceof Error ? error.message : String(error);
  node.classList.add('show');
  clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => node.classList.remove('show'), 6500);
}
let noticeTimer = 0;
export class HttpError extends Error {
  constructor(public status: number, message: string) { super(message); }
}
export function apiUrl(url: string) {
  const endpoint = new URL('/api/'+url,location.origin);
  for(const key of ['branch','workspace']){
    const value=new URLSearchParams(location.search).get(key);
    if(value)endpoint.searchParams.set(key,value);
  }
  return endpoint;
}
export async function api<T>(url: string, body?: unknown, method = 'POST'): Promise<T> {
  const response = await fetch(apiUrl(url), body === undefined ? {} : {
    method, headers: {'Content-Type':'application/json'}, body:JSON.stringify(body)
  });
  const raw = await response.text();
  if (!response.ok) {
    let message = raw;
    try { const parsed = JSON.parse(raw); message = parsed.error ?? parsed.message ?? raw; } catch { }
    throw new HttpError(response.status, message || response.statusText);
  }
  return (raw ? JSON.parse(raw) : undefined) as T;
}
export function dialog(title: string) {
  const d = el('dialog'), head = el('header');
  const close = iconButton('close', 'Close', () => d.close());
  d.setAttribute('aria-label', title);
  head.append(el('h2','',title),close);
  d.append(head);
  d.onclose = () => d.remove();
  document.body.append(d); d.showModal();
  return d;
}
export function confirmAction(title: string, message: string, action: string): Promise<boolean> {
  const d = dialog(title);
  const actions = el('div', 'delete-actions');
  const cancel = button('Cancel', () => d.close(), 'secondary');
  actions.append(cancel, button(action, () => d.close('confirmed'), 'primary'));
  d.append(el('p', '', message), actions);
  cancel.focus();
  return new Promise(resolve => {
    d.addEventListener('close', () => resolve(d.returnValue === 'confirmed'), { once: true });
  });
}
export function ask(title:string, label:string, initial='', multiline=false): Promise<string | undefined> {
  const d = dialog(title), form = el('form'), field = multiline ? el('textarea') : el('input');
  const caption = el('label','',label);
  field.required = true; field.value = initial; caption.append(field);
  const submit=el('button','primary','Continue'); submit.type='submit';
  form.append(caption,submit); d.append(form); field.focus();
  return new Promise(resolve => {
    form.onsubmit = e=> { e.preventDefault(); if(field.value.trim()){resolve(field.value.trim()); d.close();} };
    d.addEventListener('close',()=>resolve(undefined),{once:true});
  });
}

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
export async function api<T>(url: string, body?: unknown, method = 'POST'): Promise<T> {
  const endpoint = new URL('/api/'+url,location.origin);
  for(const key of ['branch','workspace']){
    const value=new URLSearchParams(location.search).get(key);
    if(value)endpoint.searchParams.set(key,value);
  }
  const response = await fetch(endpoint, body === undefined ? {} : {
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
  const close = button('×',()=>d.close(),'close');
  close.setAttribute('aria-label', 'Close');
  head.append(el('h2','',title),close);
  d.append(head);
  d.onclose = () => d.remove();
  document.body.append(d); d.showModal();
  return d;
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

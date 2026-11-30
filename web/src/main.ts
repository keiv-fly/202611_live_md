import { api, ask, button, dialog, el, HttpError, report } from './dom';
import { loadRust } from './model';
import { Session, modes, type Layout, type Mode } from './editor';
import { comments } from './comments';
import { gitPanel } from './git';
import { settingsPage, settingsUrl } from './admin';
import { themeControl } from './theme';
import { passwordForm } from './password';
import './style.css';

const app = document.querySelector<HTMLElement>('#app')!;
const mark = () => el('span', 'mark', 'F');
function brand() {
  const b = el('span', 'brand');
  b.append(mark(), el('span', '', 'Folio'));
  return b;
}
function login() {
  const frame = el('section', 'login'),
    sheet = el('article', 'sign-in');
  const identity = el('div', 'identity');
  identity.append(brand(), el('span', 'workspace-label', 'Markdown workspace'));
  const form = el('form'),
    title = el('h1', '', 'Sign in'),
    email = el('input'),
    label = el('label', '', 'Email address');
  email.type = 'email';
  email.autocomplete = 'email';
  email.required = true;
  email.placeholder = 'you@company.com';
  label.append(email);
  const passwordLabel = el('label', '', 'Password');
  const password = el('input');
  password.type = 'password';
  password.autocomplete = 'current-password';
  password.required = true;
  passwordLabel.append(password);
  const submit = el('button', 'primary', 'Sign in');
  submit.type = 'submit';
  const info = el('p', 'login-note', 'Use your invited workspace email.');
  let emailLogin = false;
  const useEmail = button('Sign in with an email code', () => {
    emailLogin = true;
    passwordLabel.remove();
    useEmail.remove();
    title.textContent = 'Sign in by email';
    info.textContent = 'Verify your email to set your first password or sign in.';
    submit.textContent = 'Send sign-in code';
    form.append(button('Back to password sign-in', login, 'quiet'));
    email.focus();
  }, 'quiet');
  form.append(title, info, label, passwordLabel, submit, useEmail);
  sheet.append(identity, form);
  frame.append(themeControl(), sheet);
  app.replaceChildren(frame);
  let code: HTMLInputElement | undefined;
  form.onsubmit = async (e) => {
    e.preventDefault();
    submit.disabled = true;
    try {
      if (!emailLogin) {
        await api('password/login', {email: email.value, password: password.value});
        await start();
      } else if (code) {
        await api('verify', { email: email.value, code: code.value });
        await start();
      } else {
        await api('login', { email: email.value });
        email.readOnly = true;
        code = el('input');
        code.required = true;
        code.autocomplete = 'one-time-code';
        code.inputMode = 'numeric';
        const lab = el('label', '', 'Sign-in code');
        lab.append(code);
        submit.before(lab);
        title.textContent = 'Check your email';
        info.textContent = 'Enter the code sent to your workspace email.';
        submit.textContent = 'Open workspace';
        code.focus();

      }
    } catch (error) {
      report(error);
    } finally {
      submit.disabled = false;
    }
  };
  email.focus();
}
type Tab = { path: string; layout: Layout };
type Panel = 'Explorer' | 'Search' | 'Comments' | 'Source Control';
const icons: Record<Panel, string> = {
  Explorer: '▤',
  Search: '⌕',
  Comments: '▢',
  'Source Control': '⑂',
};
function openSettings() {
  location.assign(settingsUrl());
}
type Space = {id:string; name:string; role:'Admin'|'Contributor'};
function workspacePicker(spaces: Space[], current: Space) {
  const picker = el('select','workspace-picker');
  picker.setAttribute('aria-label','Workspace');
  for (const space of spaces) picker.append(new Option(space.name,space.id));
  picker.value=current.id;
  picker.onchange=()=>{
    const url = new URL(location.href);
    url.searchParams.set('workspace', picker.value);
    url.searchParams.delete('branch');
    location.assign(url);
  };
  return picker;
}
function workspace(email: string, spaces:Space[], current:Space) {
  const isAdmin=current.role==='Admin';
  const key =
    'folio/layout/' + email + '/' + (current.id==='default'?'':current.id+'/') + (new URLSearchParams(location.search).get('branch') || '');
  let stored: { tabs?: Tab[]; active?: number } = {};
  try {
    stored = JSON.parse(localStorage.getItem(key) || '{}');
  } catch {}
  const tabs: Tab[] = (stored.tabs || []).filter(
    (t) => typeof t.path === 'string' && modes.includes(t.layout?.mode),
  );
  let active = stored.active ?? -1,
    files: string[] = [], folders:string[] = [],
    session: Session | undefined,
    panel: Panel | null = 'Explorer',
    generation = 0;
  const frame = el('section', 'workspace'),
    top = el('header', 'topbar'),
    body = el('div', 'body'),
    rail = el('nav', 'rail'),
    side = el('aside', 'sidebar'),
    main = el('section', 'work'),
    foot = el('footer', 'status');
  const tabbar = el('nav', 'tabbar'),
    view = el('div', 'view'),
    badge = el('span', 'connection', current.name),
    branch = el('span', 'branch', '⑂ Git'),
    account = button('Settings', openSettings, 'invite');
  account.title = 'Settings for ' + email;
  const grow = el('span', 'grow');
  top.append(
    brand(),
    el('span', 'topline'),
    workspacePicker(spaces,current),
    grow,
    button('⌕  Commands', palette, 'command'),
    themeControl(),
    account,
  );
  foot.append(branch, badge, el('span', 'grow'), el('span', '', 'Markdown'));
  frame.append(top, body, foot);
  body.append(rail, side, main);
  main.append(tabbar, view);
  app.replaceChildren(frame);
  side.id = 'workspace-sidebar';
  for (const p of Object.keys(icons) as Panel[]) {
    const b = button(icons[p], () => setPanel(panel === p ? null : p), 'railbutton');
    b.title = p;
    b.setAttribute('aria-label', p);
    b.setAttribute('aria-controls', side.id);
    b.dataset.panel = p;
    rail.append(b);
  }
  rail.append(el('span', 'grow'));
  const logout = button(
    '↪',
    async () => {
      await api('logout', {});
      session?.dispose();
      window.removeEventListener('keydown', keys);
      login();
    },
    'railbutton',
  );
  logout.title = 'Sign out';
  rail.append(logout);
  const save = () => localStorage.setItem(key, JSON.stringify({ tabs, active }));
  const setBranch = (name: string) => {
    branch.textContent = '⑂ ' + name;
  };
  async function refreshFiles() {
    const tree=await api<{files:string[];folders:string[]}>('files');
    files=tree.files; folders=tree.folders;
  }
  const expanded=new Set<string>();
  async function newFolder(parent='') {
    const path=await ask('New folder','Folder path',parent ? parent+'/' : '');
    if (!path) return;
    await api('folders',{path});
    for(let dir=path;dir;dir=dir.split('/').slice(0,-1).join('/'))expanded.add(dir);
    await refreshFiles();
    await setPanel('Explorer');
  }
  async function newFile(parent='') {
    const path = await ask('New Markdown file', 'File path', (parent ? parent+'/' : '')+'untitled.md');
    if (!path) return;
    const name = /\.md$/i.test(path) ? path : path + '.md';
    await api('files', {
      path: name,
      text: '# ' + name.split('/').pop()!.replace(/\.md$/i, '') + '\n',
    });
    await refreshFiles();
    openFile(name);
  }
  async function renameFile() {
    const path = session?.path;
    if (!path) return;
    const next = await ask('Rename Markdown file', 'New file path', path);
    if (!next || next === path) return;
    session?.dispose();
    session = undefined;
    try {
      await api('rename', { path, newPath: next });
      for (const t of tabs) if (t.path === path) t.path = next;
      await refreshFiles();
    } finally {
      activate(active);
    }
  }
  function deleteFile(path: string) {
    const d = dialog('Delete Markdown file?');
    const actions = el('div', 'delete-actions');
    const cancel = button('Cancel', () => d.close());
    actions.append(cancel, button('Delete file', async () => {
      d.close();
      const { warning } = await api<{ warning: string | null }>('file', { path }, 'DELETE');
      await forgetFile(path);
      if (warning) report(warning);
    }, 'danger'));
    d.append(el('p', '', `${path} and any discussions will be removed. Review and commit the deletion in Source Control.`), actions);
    cancel.focus();
  }
  async function forgetFile(path: string) {
    files = files.filter((file) => file !== path);
    const currentTab = tabs[active];
    for (let i = tabs.length - 1; i >= 0; i--) {
      if (tabs[i].path === path) tabs.splice(i, 1);
    }
    if (currentTab?.path === path) {
      activate(Math.min(active, tabs.length - 1));
    } else {
      active = tabs.indexOf(currentTab);
      save();
      drawTabs();
      await setPanel(panel);
    }
  }
  function openFile(path: string, mode?: Mode, line?: number) {
    for(let dir=path.split('/').slice(0,-1).join('/');dir;dir=dir.split('/').slice(0,-1).join('/'))expanded.add(dir);
    let i = tabs.findIndex((t) => t.path === path && (!mode || t.layout.mode === mode));
    if (i < 0) {
      tabs.push({ path, layout: { mode: mode || 'Source', split: false, classes: ['stage'] } });
      i = tabs.length - 1;
    }
    activate(i);
    if (line !== undefined && session) {
      const opened = session;
      const jump = () => {
        if (session === opened)
          opened.jump(
            opened.cm.state.doc.line(Math.min(opened.cm.state.doc.lines, Math.max(1, line))).from,
          );
      };
      if (opened.provider.synced) jump();
      else opened.provider.once('sync', jump);
    }
  }
  function drawTabs() {
    tabbar.replaceChildren();
    tabs.forEach((t, i) => {
      const tab = el('span', 'tab ' + (i === active ? 'active' : ''));
      const name = button(t.path.split('/').pop()!, () => activate(i), 'tab-name');
      name.title = t.path + ' · ' + t.layout.mode;
      const close = button(
        '×',
        () => {
          tabs.splice(i, 1);
          activate(i < active ? active - 1 : Math.min(active, tabs.length - 1));
        },
        'tabclose',
      );
      close.title = 'Close ' + t.path;
      tab.append(name, close);
      tabbar.append(tab);
    });
    tabbar.append(button('＋', newFile, 'tabclose'));
  }
  function activate(i: number) {
    session?.dispose();
    session = undefined;
    active = i;
    save();
    drawTabs();
    view.replaceChildren();
    badge.textContent = current.name;
    const tab = tabs[i];
    if (tab) {
      badge.textContent = 'Connecting…';
      session = new Session(tab.path, email, tab.layout, save, (s) => (badge.textContent = s));
      session.provider.on('closed', ({ code }) => {
        if (code === 4404) void forgetFile(tab.path).catch(report);
      });
      view.append(session.root);
    } else {
      const empty = el('div', 'welcome');
      empty.append(
        mark(),
        el('h1', '', 'Open a Markdown file'),
        button('Create file', newFile, 'primary'),
      );
      view.append(empty);
    }
    void setPanel(panel).catch(report);
  }
  async function setPanel(p: Panel | null) {
    panel = p;
    const stamp = ++generation;
    rail
      .querySelectorAll<HTMLElement>('[data-panel]')
      .forEach((b) => {
        const expanded = b.dataset.panel === p;
        b.classList.toggle('active', expanded);
        b.setAttribute('aria-expanded', String(expanded));
      });
    side.hidden = p === null;
    if (p === null) {
      side.replaceChildren();
      return;
    }
    const head = el('header', 'sidehead'),
      box = el('div', 'panelbody');
    head.append(el('h2', '', p));
    side.replaceChildren(head, box);
    if (p === 'Explorer') {
      head.append(button('File +', newFile, 'smallbtn'),button('Folder +',newFolder,'smallbtn'));
      const header = el('div', 'sectionlabel', 'Workspace files');
      box.append(header);
      const parents=new Map<string,HTMLElement>([['',box]]);
      for(const path of folders){
        const parts=path.split('/'), name=parts.pop()!;
        const details=el('details','tree-folder'),summary=el('summary','',name);
        details.open=expanded.has(path);
        details.ontoggle=()=>{ if(details.open)expanded.add(path);else expanded.delete(path); };
        const children=el('div','tree-children');
        children.append(button('File +',()=>newFile(path),'smallbtn'), button('Folder +',()=>newFolder(path),'smallbtn'));
        details.append(summary,children);
        parents.get(parts.join('/'))?.append(details);
        parents.set(path,children);
      }
      for(const path of files){
        const parts=path.split('/'), name=parts.pop()!;
        const item=button(name,()=>openFile(path),'file '+(session?.path===path?'current':''));
        item.prepend(el('span','md-icon','M↓'));
        item.title=path;
        const row = el('div', 'file-row');
        const remove = button('Delete', () => deleteFile(path), 'smallbtn danger');
        remove.setAttribute('aria-label', 'Delete ' + path);
        row.append(item, remove);
        parents.get(parts.join('/'))?.append(row);
      }
      if(!files.length && !folders.length)box.append(el('p','empty','Create a file or folder.'));
    } else if (p === 'Search') {
      const input = el('input');
      input.type = 'search';
      input.placeholder = 'Search workspace';
      input.setAttribute('aria-label', 'Search workspace');
      const results = el('div', 'results');
      box.append(input, results);
      input.focus();
      let timer = 0,
        seq = 0;
      input.oninput = () => {
        clearTimeout(timer);
        const token = ++seq,
          q = input.value.trim();
        if (!q) {
          results.replaceChildren();
          return;
        }
        timer = window.setTimeout(async () => {
          try {
            const data = await api<{ results: { path: string; line: number; text: string }[] }>(
              'search?q=' + encodeURIComponent(q),
            );
            if (stamp !== generation || seq !== token) return;
            results.replaceChildren();
            for (const r of data.results) {
              const row = button('', () => openFile(r.path, undefined, r.line), 'searchresult');
              row.append(el('strong', '', r.path + ' · ' + r.line), el('span', '', r.text));
              results.append(row);
            }
            if (!data.results.length) results.append(el('p', 'empty', 'No matching passages.'));
          } catch (e) {
            report(e);
          }
        }, 140);
      };
    } else if (p === 'Comments') {
      if (session) await comments(box, session);
      else box.append(el('p', 'empty', 'Open a file to see its discussions.'));
    } else await gitPanel(box, setBranch, openFile, isAdmin);
  }
  function palette() {
    const d = dialog('Commands'),
      input = el('input');
    input.placeholder = 'Find an action or file';
    const list = el('div', 'palette');
    const path = session?.path;
    d.append(input, list);
    const items: [string, () => unknown][] = [
      ['Settings', openSettings],
      ['Change password', openSettings],
      ['Create Markdown file', newFile],
      ['Rename current file', renameFile],
      ...(path ? [['Delete current file', () => deleteFile(path)] as [string, () => unknown]] : []),
      ...(isAdmin ? [['Workspace admin', () => location.assign(settingsUrl('workspace'))] as [string, () => unknown]] : []),
      ...modes.map((m) => ['View: ' + m, () => session?.setMode(m)] as [string, () => unknown]),
      ['Toggle split panes', () => session?.setSplit()],
      ['Copy selection as Markdown', () => session?.copy()],
      ...Object.keys(icons).map((p) => [p, () => setPanel(p as Panel)] as [string, () => unknown]),
      ...files.map((p) => [p, () => openFile(p)] as [string, () => unknown]),
    ];
    function draw() {
      list.replaceChildren();
      for (const [name, act] of items.filter(([s]) =>
        s.toLowerCase().includes(input.value.toLowerCase()),
      ))
        list.append(
          button(
            name,
            () => {
              d.close();
              return act();
            },
            'paletteitem',
          ),
        );
    }
    input.oninput = draw;
    input.onkeydown = (e) => {
      if (e.key === 'Enter') list.querySelector('button')?.click();
    };
    draw();
    input.focus();
  }
  function keys(e: KeyboardEvent) {
    if (e.ctrlKey || e.metaKey) {
      if (e.key.toLowerCase() === 'p') {
        e.preventDefault();
        palette();
      }
      if (e.shiftKey && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        void setPanel('Search');
      }
    }
  }
  window.addEventListener('keydown', keys);
  void refreshFiles()
    .then(() => {
      for (let i = tabs.length - 1; i >= 0; i--)
        if (!files.includes(tabs[i].path)) tabs.splice(i, 1);
      if (tabs.length) activate(Math.max(0, Math.min(active, tabs.length - 1)));
      else if (files.length) openFile(files[0]);
      else activate(-1);
    })
    .catch(report);
}
async function start() {
  const token = new URLSearchParams(location.hash.slice(1)).get('invite');
  if (token) {
    const frame = el('section', 'login'),
      sheet = el('article', 'sign-in');
    sheet.append(
      brand(),
      el('h1', '', 'Workspace invitation'),
      button(
        'Accept invitation',
        async () => {
          await api('redeem', { token });
          history.replaceState(null, '', location.pathname + location.search);
          await start();
        },
        'primary',
      ),
    );
    frame.append(themeControl(), sheet);
    app.replaceChildren(frame);
    return;
  }
  let user: { email: string; isAdmin: boolean; needsPassword: boolean };
  try {
    user = await api('me');
  } catch (e) {
    if (e instanceof HttpError && e.status === 401) {
      login();
      return;
    }
    throw e;
  }
  if (user.needsPassword) {
    const frame = el('section', 'login'), sheet = el('article', 'sign-in');
    sheet.append(brand(), el('h1', '', 'Set your initial password'), el('p', 'login-note', user.email),
      passwordForm(true, () => { void start().catch(report); }),
      button('Sign out', async () => { await api('logout', {}); login(); }, 'quiet'));
    frame.append(themeControl(), sheet);
    app.replaceChildren(frame);
    return;
  }
  const {workspaces:spaces}=await api<{workspaces:Space[]}>('workspaces');
  const requested=new URLSearchParams(location.search).get('workspace');
  const current=spaces.find(s=>s.id===(requested || 'default'));
  if (location.pathname === '/admin') {
    location.replace(settingsUrl(current?.role === 'Admin' ? 'workspace' : 'account'));
    return;
  }
  if (location.pathname === '/settings' && (current || !spaces.length)) {
    app.replaceChildren(settingsPage(user.email, current?.role === 'Admin', user.isAdmin,
      current ? workspacePicker(spaces, current) : undefined));
    return;
  }
  if(!current){
    if(spaces.length && !requested){ const url = new URL(location.href); url.searchParams.set('workspace', spaces[0].id); location.replace(url); return; }
    const area=el('section','admin-panel');
    area.append(el('h1','','No access to this workspace'));
    for(const space of spaces)area.append(button(space.name,()=>location.assign('/?workspace='+encodeURIComponent(space.id))));
    area.append(button('Account settings', () => location.assign('/settings')), button('Sign out',async()=>{await api('logout',{}); login();}));
    app.replaceChildren(area);
    return;
  }
  await loadRust();
  workspace(user.email, spaces,current);
}
void start().catch((e) => {
  app.replaceChildren(
    el('h1', 'startup', 'Workspace unavailable'),
    el('p', 'startup', e.message),
    button('Retry', start, 'primary'),
  );
});

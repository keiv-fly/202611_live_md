import { api, ask, button, confirmAction, el, icon } from './dom';
import { passwordForm } from './password';

type Directory = {
  members: string[];
  roles: Record<string,string>;
  invitations: { email: string; expires: number; role:string }[];
};

export function settingsUrl(section = 'account') {
  const url = new URL('/settings', location.origin);
  url.search = location.search;
  url.searchParams.set('section', section);
  return url;
}

export function settingsPage(email:string, workspaceAdmin:boolean, globalAdmin:boolean, picker?:HTMLSelectElement) {
  document.title = 'Settings · Folio';
  const panel = el('section', 'admin-panel');
  const back = el('a', 'quiet back', 'Workspace');
  back.prepend(icon('arrow-left'));
  const workspace = new URL('/', location.origin);
  workspace.search = location.search;
  workspace.searchParams.delete('section');
  back.href = workspace.href;
  panel.append(back, el('h1', '', 'Settings'));

  const nav = el('nav', 'settings-nav');
  nav.setAttribute('aria-label', 'Settings sections');
  const sections = [['account', 'Account']];
  if (workspaceAdmin) sections.push(['workspace', 'Workspace admin']);
  if (globalAdmin) sections.push(['global', 'Global admin']);
  const requested = new URLSearchParams(location.search).get('section');
  const selected = sections.find(([id]) => id === requested) ?? sections[0];
  for (const [id, title] of sections) {
    const link = el('a', '', title);
    link.href = settingsUrl(id).href;
    if (id === selected[0]) link.setAttribute('aria-current', 'page');
    nav.append(link);
  }
  panel.append(nav);
  if (selected[0] === 'account') {
    const feedback = el('p', 'admin-feedback');
    feedback.setAttribute('role', 'status');
    panel.append(el('h2', '', 'Change password'), el('p', 'quiet', email),
      passwordForm(false, () => { feedback.textContent = 'Password changed.'; }), feedback);
  } else if (selected[0] === 'workspace' && picker) {
    panel.append(workspaceLabel(picker), remoteSettings());
  } else if (selected[0] === 'global') {
    panel.append(button('New workspace', async () => {
      const name = await ask('New workspace', 'Workspace name');
      if (!name) return;
      const {id} = await api<{id:string}>('workspaces', {name});
      location.assign('/settings?workspace=' + encodeURIComponent(id) + '&section=global');
    }, 'admin-action'));
    if (picker) panel.append(el('h2', '', 'Workspace access'), workspaceLabel(picker), memberSettings(email));
  }
  return panel;
}

function workspaceLabel(picker:HTMLSelectElement) {
  const label = el('label', 'settings-workspace', 'Workspace');
  label.append(picker);
  return label;
}

function memberSettings(owner:string) {
  const panel = el('section');
  const form = el('form', 'admin-invite');
  const label = el('label', '', 'Member email');
  const email = el('input');
  email.type = 'email';
  email.required = true;
  email.placeholder = 'collaborator@example.com';
  label.append(email);
  const send = el('button', 'primary', 'Send invitation');
  send.type = 'submit';
  const add = el('button', 'primary', 'Assign role');
  add.type = 'submit';
  const role=el('select'), roleLabel=el('label','','Workspace role');
  for(const value of ['Contributor','Admin'])role.append(new Option(value,value));
  roleLabel.append(role);
  form.append(label,roleLabel,add,send);
  const hint = el('p', 'login-note', 'Assign role grants access without emailing the member. Choose Send invitation to email them.');
  const feedback = el('p', 'admin-feedback');
  feedback.setAttribute('role', 'status');
  const directory = el('div', 'directory');
  panel.append(form, hint, feedback, directory);

  function section(title: string, count: number) {
    const block = el('section');
    const heading = el('h3', '', title);
    heading.append(el('span', 'count', String(count)));
    block.append(heading);
    directory.append(block);
    return block;
  }
  function row(address: string, detail: string, actions: HTMLButtonElement[] = []) {
    const item = el('div', 'person');
    const identity = el('div');
    identity.append(el('strong', '', address), el('small', '', detail));
    const controls = el('div', 'person-actions');
    controls.append(...actions);
    item.append(identity, controls);
    return item;
  }
  async function refresh() {
    const { members, invitations, roles } = await api<Directory>('admin/users');
    directory.replaceChildren();
    const team = section('Members', members.length);
    for (const address of members) {
      const isOwner = address === owner;
      const actions = [
        button('Send invitation', () => mutate('invite', address, 'Invitation sent to ' + address + '.', false, roles[address]), 'admin-action'),
      ];
      if (!isOwner) actions.push(
        button(roles[address]==='Admin'?'Make Contributor':'Make Admin',()=>mutate('admin/members/add', address, 'Role updated.',false,roles[address]==='Admin'?'Contributor':'Admin'),'admin-action'),
        button('Remove', async () => {
          if (await confirmAction('Remove member?', 'Remove ' + address + ' from this workspace?', 'Remove'))
            return mutate('admin/members/remove', address, 'Access removed for ' + address + '.');
        }, 'admin-action danger'),
      );
      team.append(row(address, isOwner ? 'Global admin · Admin' : roles[address], actions));
    }
    const pending = section('Invitations', invitations.length);
    if (!invitations.length) pending.append(el('p', 'empty', 'No outstanding invitations.'));
    for (const invite of invitations) {
      const expired = invite.expires * 1000 <= Date.now();
      const date = new Date(invite.expires * 1000).toLocaleDateString(undefined, {dateStyle: 'medium'});
      pending.append(row(invite.email, (expired ? 'Expired ' : 'Expires ') + date, [
        button('Resend', () => mutate('invite', invite.email, 'Invitation resent to ' + invite.email + '.',false,invite.role), 'admin-action'),
        button('Revoke', async () => {
          if (await confirmAction('Revoke invitation?', 'Revoke the invitation for ' + invite.email + '?', 'Revoke'))
            return mutate('admin/invitations/revoke', invite.email, 'Invitation revoked.');
        }, 'admin-action danger'),
      ]));
    }
  }
  let busy = false;
  function setBusy(value: boolean) {
    busy = value;
    panel.setAttribute('aria-busy', String(value));
    for (const control of panel.querySelectorAll<HTMLInputElement | HTMLButtonElement>('.admin-invite input, .admin-invite button, .directory button'))
      control.disabled = value;
  }
  async function load() {
    setBusy(true);
    try {
      await refresh();
    } catch (error) {
      directory.replaceChildren(el('p', 'empty', String(error)), button('Retry', load, 'admin-action'));
    } finally {
      setBusy(false);
    }
  }
  async function mutate(endpoint: string, address: string, success: string, clear = false, assignedRole=role.value) {
    if (busy) return;
    setBusy(true);
    feedback.textContent = endpoint === 'invite' ? 'Sending invitation…' : 'Updating access…';
    try {
      await api(endpoint, { email: address, role:assignedRole });
      feedback.textContent = success;
      if (clear) email.value = '';
    } catch (error) {
      feedback.textContent = error instanceof Error ? error.message : String(error);
    } finally {
      await load();
    }
  }
  form.onsubmit = (event) => {
    event.preventDefault();
    const address = email.value.trim();
    if (event.submitter === send)
      void mutate('invite', address, 'Invitation sent to ' + address + '.', true);
    else
      void mutate('admin/members/add', address, 'Role assigned to ' + address + '. Choose Send invitation to email them.', true);
  };
  void load();
  return panel;
}

function remoteSettings() {
  const section = el('section');
  section.id = 'remotes';
  const list = el('p', 'login-note');
  const form = el('form', 'password-form');
  const nameLabel = el('label', '', 'Remote name'), name = el('input');
  name.required = true;
  name.value = 'origin';
  nameLabel.append(name);
  const urlLabel = el('label', '', 'GitHub repository URL'), url = el('input');
  url.required = true;
  url.type = 'url';
  url.placeholder = 'https://github.com/team/notes.git';
  urlLabel.append(url);
  const submit = el('button', 'primary', 'Save remote');
  const feedback = el('p', 'admin-feedback');
  feedback.setAttribute('role', 'status');
  form.append(nameLabel, urlLabel, submit, feedback);
  section.append(el('h2', '', 'Source control remotes'), list, form,
    el('p', 'login-note', 'Enter an existing remote name to change its URL, or a new name to add one. Save the remote before setting its token.'));
  const credentialForm = el('form', 'password-form');
  const target = el('select'), targetLabel = el('label', '', 'Repository');
  targetLabel.append(target);
  const token = el('input'), tokenLabel = el('label', '', 'Fine-grained GitHub token');
  token.type = 'password';
  token.autocomplete = 'new-password';
  token.required = true;
  tokenLabel.append(token);
  const save = el('button', 'primary', 'Save token');
  const status = el('p', 'admin-feedback');
  status.setAttribute('role', 'status');
  const remove = button('Remove token', async () => {
    if (await confirmAction('Remove token?', 'Remove the saved token for ' + target.selectedOptions[0].textContent + '?', 'Remove'))
      await updateCredential(null);
  }, 'admin-action');
  credentialForm.append(targetLabel, tokenLabel, save, remove, status);
  section.append(el('h3', '', 'Git credentials'),
    el('p', 'login-note', 'Workspace members use this token for Pull and Push. Select only this repository on GitHub. Grant Contents read access for Pull or read and write access for Push.'),
    credentialForm);
  type Credential = {name:string; url:string; configured:boolean};
  let credentials:Credential[] = [];
  function showCredential() {
    const selected = credentials.find(item => item.name === target.value);
    token.value = '';
    save.disabled = token.disabled = !selected;
    remove.disabled = !selected?.configured;
    status.textContent = selected ? (selected.configured ? 'Token saved.' : 'No token saved.') : 'Add a GitHub HTTPS remote to set a token.';
  }
  target.onchange = showCredential;
  async function updateCredential(value:string|null) {
    const selected = credentials.find(item => item.name === target.value);
    if (!selected) return;
    credentialForm.inert = true;
    try {
      await api('admin/remotes/credential', {name:selected.name, url:selected.url, token:value});
      selected.configured = value !== null;
      showCredential();
    } catch (error) { status.textContent = String(error); }
    finally { credentialForm.inert = false; }
  }
  credentialForm.onsubmit = event => {
    event.preventDefault();
    void updateCredential(token.value.trim());
  };
  showCredential();
  async function refresh() {
    const settings = await api<{remotes:string[]; credentials:Credential[]}>('admin/remotes');
    const {remotes} = settings;
    const previous = target.value;
    credentials = settings.credentials;
    target.replaceChildren(...credentials.map(item => new Option(item.name + ' · ' + item.url, item.name)));
    if (credentials.some(item => item.name === previous)) target.value = previous;
    showCredential();
    list.textContent = remotes.length ? 'Configured remotes: ' + remotes.join(', ') : 'No remotes configured.';
    if (remotes.length && !remotes.includes(name.value)) name.value = remotes[0];
  }
  form.onsubmit = async event => {
    event.preventDefault();
    submit.disabled = true;
    try {
      await api('admin/remotes', {name:name.value, url:url.value});
      feedback.textContent = 'Remote saved. Select it in Source Control to pull or push.';
      url.value = '';
      await refresh();
    } catch (error) { feedback.textContent = String(error); }
    finally { submit.disabled = false; }
  };
  void refresh().catch(error => { feedback.textContent = String(error); });
  return section;
}

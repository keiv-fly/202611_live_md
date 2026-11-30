import { api, button, el } from './dom';

type Directory = {
  members: string[];
  invitations: { email: string; expires: number }[];
};

export function adminPage(owner: string) {
  document.title = 'Workspace admin · Folio';
  const panel = el('section', 'admin-panel');
  const back = el('a', 'quiet', '← Workspace');
  back.href = '/' + location.search;
  panel.append(back, el('h1', '', 'Workspace admin'));
  panel.setAttribute('aria-label', 'Workspace admin');
  const form = el('form', 'admin-invite');
  const label = el('label', '', 'Member email');
  const email = el('input');
  email.type = 'email';
  email.required = true;
  email.placeholder = 'collaborator@example.com';
  label.append(email);
  const send = el('button', 'primary', 'Send invitation');
  send.type = 'submit';
  const add = el('button', 'primary', 'Add member');
  add.type = 'submit';
  form.append(label, add, send);
  const hint = el('p', 'login-note', 'Added members can request a sign-in code. Send an invitation to email them a sign-in link.');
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
    const { members, invitations } = await api<Directory>('admin/users');
    directory.replaceChildren();
    const team = section('Members', members.length);
    for (const address of members) {
      const isOwner = address === owner;
      team.append(row(address, isOwner ? 'Workspace owner' : 'Member', isOwner ? [] : [
        button('Remove', () => {
          if (confirm('Remove ' + address + ' from this workspace and sign them out?'))
            return mutate('admin/members/remove', address, 'Access removed for ' + address + '.');
        }, 'admin-action danger'),
      ]));
    }
    const pending = section('Invitations', invitations.length);
    if (!invitations.length) pending.append(el('p', 'empty', 'No outstanding invitations.'));
    for (const invite of invitations) {
      const expired = invite.expires * 1000 <= Date.now();
      const date = new Date(invite.expires * 1000).toLocaleDateString(undefined, {dateStyle: 'medium'});
      pending.append(row(invite.email, (expired ? 'Expired ' : 'Expires ') + date, [
        button('Resend', () => mutate('invite', invite.email, 'Invitation resent to ' + invite.email + '.'), 'admin-action'),
        button('Revoke', () => {
          if (confirm('Revoke the invitation for ' + invite.email + '?'))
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
  async function mutate(endpoint: string, address: string, success: string, clear = false) {
    if (busy) return;
    setBusy(true);
    feedback.textContent = endpoint === 'invite' ? 'Sending invitation…' : 'Updating access…';
    try {
      await api(endpoint, { email: address });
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
      void mutate('admin/members/add', address, address + ' can now sign in using an email code.', true);
  };
  const remotes = remoteSettings();
  panel.append(remotes);
  void load();
  if (location.hash === '#remotes') requestAnimationFrame(() => remotes.scrollIntoView());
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
  const submit = el('button', 'primary', 'Add remote');
  const feedback = el('p', 'admin-feedback');
  feedback.setAttribute('role', 'status');
  form.append(nameLabel, urlLabel, submit, feedback);
  section.append(el('h2', '', 'Source control remotes'), list, form,
    el('p', 'login-note', 'Use the repository for your workspace documents. Pushes and private repositories require Git credentials on the server.'));
  async function refresh() {
    const {remotes} = await api<{remotes:string[]}>('admin/remotes');
    list.textContent = remotes.length ? 'Configured remotes: ' + remotes.join(', ') : 'No remotes configured.';
    if (remotes.includes(name.value)) name.value = '';
  }
  form.onsubmit = async event => {
    event.preventDefault();
    submit.disabled = true;
    try {
      await api('admin/remotes', {name:name.value, url:url.value});
      feedback.textContent = 'Remote added. Select it in Source Control to pull or push.';
      url.value = '';
      await refresh();
    } catch (error) { feedback.textContent = String(error); }
    finally { submit.disabled = false; }
  };
  void refresh().catch(error => { feedback.textContent = String(error); });
  return section;
}

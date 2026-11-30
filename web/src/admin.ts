import { api, button, dialog, el } from './dom';

type Directory = {
  members: string[];
  invitations: { email: string; expires: number }[];
};

export function openAdmin(owner: string) {
  const panel = dialog('Workspace admin');
  panel.classList.add('admin-panel');
  panel.setAttribute('aria-label', 'Workspace admin');
  const form = el('form', 'admin-invite');
  const label = el('label', '', 'Invite by email');
  const email = el('input');
  email.type = 'email';
  email.required = true;
  email.placeholder = 'collaborator@example.com';
  label.append(email);
  const send = el('button', 'primary', 'Send invitation');
  send.type = 'submit';
  form.append(label, send);
  const feedback = el('p', 'admin-feedback');
  feedback.setAttribute('role', 'status');
  const directory = el('div', 'directory');
  panel.append(form, feedback, directory);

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
    for (const control of panel.querySelectorAll<HTMLInputElement | HTMLButtonElement>('form input, form button, .directory button'))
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
    void mutate('invite', address, 'Invitation sent to ' + address + '.', true);
  };
  void load().then(() => { if (panel.open) email.focus(); });
}

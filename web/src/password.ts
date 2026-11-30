import { api, el } from './dom';

export function passwordForm(initial: boolean, done: () => void) {
  const form = el('form', 'password-form');
  function field(label: string, autocomplete: string) {
    const wrapper = el('label', '', label);
    const input = el('input');
    input.type = 'password';
    input.autocomplete = autocomplete as AutoFill;
    input.required = true;
    wrapper.append(input);
    form.append(wrapper);
    return input;
  }
  const current = initial ? undefined : field('Current password', 'current-password');
  const password = field('New password (at least 12 characters)', 'new-password');
  password.minLength = 12;
  const confirm = field('Confirm new password', 'new-password');
  const feedback = el('p', 'admin-feedback');
  feedback.setAttribute('role', 'status');
  const submit = el('button', 'primary', initial ? 'Set password' : 'Change password');
  form.append(feedback, submit);
  form.onsubmit = async event => {
    event.preventDefault();
    if (password.value !== confirm.value) {
      feedback.textContent = 'The passwords do not match.';
      confirm.focus();
      return;
    }
    submit.disabled = true;
    try {
      await api('password', {currentPassword: current?.value, password: password.value});
      form.reset();
      done();
    } catch (error) {
      feedback.textContent = error instanceof Error ? error.message : String(error);
    } finally { submit.disabled = false; }
  };
  return form;
}

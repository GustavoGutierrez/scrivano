// Popup: shows whether Scrivano is reachable, recording and set to auto-record.

const t = (key) => chrome.i18n.getMessage(key) || key;

for (const element of document.querySelectorAll('[data-i18n]')) {
  element.textContent = t(element.dataset.i18n);
}
document.documentElement.lang = chrome.i18n.getUILanguage();

function setValue(id, text, kind) {
  const element = document.getElementById(id);
  element.textContent = text;
  element.className = kind;
}

const HINTS = {
  host_missing: 'HINT_HOST_MISSING',
  app_not_running: 'HINT_APP_NOT_RUNNING',
  host_disconnected: 'HINT_APP_NOT_RUNNING',
  terms_not_accepted: 'HINT_TERMS_NOT_ACCEPTED',
};

function render(status, domHealth) {
  const running = Boolean(status && status.app_running);
  setValue('app', t(running ? 'VALUE_RUNNING' : 'VALUE_NOT_RUNNING'), running ? 'ok' : 'warning');
  setValue(
    'recording',
    t(running && status.recording ? 'VALUE_YES' : 'VALUE_NO'),
    running && status.recording ? 'ok' : 'off',
  );
  setValue(
    'auto',
    t(running && status.auto_record_enabled ? 'VALUE_ON' : 'VALUE_OFF'),
    running && status.auto_record_enabled ? 'ok' : 'off',
  );
  if (!domHealth || !domHealth.inCall) {
    setValue('speakers', t('VALUE_NO_CALL'), 'off');
  } else if (domHealth.speaker && domHealth.participants) {
    setValue('speakers', t('VALUE_WORKING'), 'ok');
  } else {
    setValue('speakers', t('VALUE_UNAVAILABLE'), 'warning');
  }
  const hint = document.getElementById('hint');
  // Running apps report a reason only when they refuse to record (terms not accepted).
  const key = status && HINTS[status.reason];
  hint.hidden = !key;
  hint.textContent = key ? t(key) : '';
}

render(null, null);
chrome.runtime
  .sendMessage({ kind: 'get_status' })
  .then((reply) => render(reply && reply.status, reply && reply.domHealth))
  .catch(() => render(null, null));
chrome.storage.session.onChanged.addListener((changes) => {
  chrome.storage.session
    .get(['status', 'domHealth'])
    .then((value) => render(value.status, value.domHealth))
    .catch(() => {});
  return changes;
});

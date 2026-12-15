// Small, dismissible notice inside Meet while Scrivano records: a reminder to tell the
// participants. Built with DOM APIs and textContent only (no HTML strings), inside a
// closed shadow root, styled through the CSSOM (not blocked by the page's CSP).

const COLORS = {
  surface: '#191F23',
  text: '#F3F6F7',
  border: '#2E383F',
  action: '#45E3A0',
  onAction: '#09241B',
};

function style(element, rules) {
  Object.assign(element.style, rules);
  return element;
}

export function createConsentNotice(doc, { text, dismissLabel }) {
  let host = null;
  let dismissed = false;

  function build() {
    host = doc.createElement('div');
    style(host, {
      position: 'fixed',
      top: '16px',
      left: '50%',
      transform: 'translateX(-50%)',
      zIndex: '2147483647',
    });
    const root = host.attachShadow({ mode: 'closed' });
    const box = style(doc.createElement('div'), {
      display: 'flex',
      alignItems: 'center',
      gap: '12px',
      maxWidth: '480px',
      padding: '10px 12px 10px 16px',
      background: COLORS.surface,
      color: COLORS.text,
      border: '1px solid ' + COLORS.border,
      borderRadius: '8px',
      font: '14px/1.4 system-ui, sans-serif',
      boxShadow: '0 4px 16px rgba(0,0,0,0.35)',
    });
    box.setAttribute('role', 'status');
    const label = doc.createElement('span');
    label.textContent = text;
    const button = style(doc.createElement('button'), {
      flex: 'none',
      minHeight: '32px',
      padding: '0 12px',
      border: 'none',
      borderRadius: '8px',
      background: COLORS.action,
      color: COLORS.onAction,
      font: 'inherit',
      cursor: 'pointer',
    });
    button.type = 'button';
    button.textContent = dismissLabel;
    button.addEventListener('click', () => {
      dismissed = true;
      hide();
    });
    box.append(label, button);
    root.append(box);
  }

  function show() {
    if (dismissed || !doc.body) return;
    if (!host) build();
    if (!host.isConnected) doc.body.append(host);
  }

  function hide() {
    if (host && host.isConnected) host.remove();
  }

  return {
    /** Shows the notice while `recording`; a new recording shows it again. */
    update(recording) {
      if (recording) {
        show();
      } else {
        dismissed = false;
        hide();
      }
    },
    hide,
    /** Removes the notice for good (the extension was reloaded or updated). */
    destroy() {
      dismissed = true;
      hide();
      host = null;
    },
  };
}

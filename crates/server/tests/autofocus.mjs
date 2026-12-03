// Tests for web/autofocus.js: unfocused printable keys, dead keys, paste, modifiers, editable targets, and overlays.
import { initAutofocus, isEditable, isPasteKey, isPrintableKey, isVisible } from '../../../web/autofocus.js';

const fails = [];
const check = (what, want, got) => {
  if (JSON.stringify(want) !== JSON.stringify(got)) {
    fails.push(`${what}\n  want ${JSON.stringify(want)}\n  got  ${JSON.stringify(got)}`);
  }
};

function makeEl(tag, opts = {}) {
  const listeners = new Map();
  const el = {
    tagName: tag.toUpperCase(),
    nodeType: 1,
    isConnected: opts.isConnected ?? true,
    hidden: opts.hidden ?? false,
    disabled: opts.disabled ?? false,
    readOnly: opts.readOnly ?? false,
    isContentEditable: opts.isContentEditable ?? false,
    role: opts.role ?? null,
    value: opts.value ?? '',
    selectionStart: opts.selectionStart ?? (opts.value?.length ?? 0),
    selectionEnd: opts.selectionEnd ?? (opts.value?.length ?? 0),
    focusCalls: [],
    inputEvents: 0,
    closest(sel) {
      if (sel === '[hidden]') return opts.hiddenAncestor ? {} : null;
      if (this.isContentEditable && sel.includes('[contenteditable]')) return this;
      if (this.role && sel.includes(`[role="${this.role}"]`)) return this;
      if (['INPUT', 'TEXTAREA', 'SELECT'].includes(this.tagName) && sel.includes(this.tagName.toLowerCase())) return this;
      return opts.closest?.(sel) ?? null;
    },
    getClientRects() {
      return opts.zeroRect ? [] : [{ width: 100, height: 40 }];
    },
    focus(arg) {
      this.focusCalls.push(arg);
      if (opts.doc) opts.doc.activeElement = this;
    },
    setRangeText(text, start, end) {
      this.value = this.value.slice(0, start) + text + this.value.slice(end);
      this.selectionStart = this.selectionEnd = start + text.length;
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    dispatchEvent(ev) {
      if (ev.type === 'input') this.inputEvents++;
      for (const fn of listeners.get(ev.type) || []) fn(ev);
      return !ev.defaultPrevented;
    },
  };
  return el;
}

function makeDoc() {
  const listeners = new Map();
  const body = makeEl('body');
  const doc = {
    body,
    documentElement: makeEl('html'),
    activeElement: body,
    dialogOpen: false,
    querySelector(sel) {
      if (sel === 'dialog[open]') return this.dialogOpen ? {} : null;
      return null;
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = listeners.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    fire(type, ev) {
      const e = { defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...ev };
      for (const fn of [...(listeners.get(type) || [])]) fn(e);
      return e;
    },
  };
  return doc;
}

// 1. Key classification: printable, dead keys, IME, non-printable, modifiers.
check('printable letter', true, isPrintableKey({ key: 'a' }));
check('printable uppercase with shift', true, isPrintableKey({ key: 'A', shiftKey: true }));
check('printable slash', true, isPrintableKey({ key: '/' }));
check('printable non-ascii', true, isPrintableKey({ key: '\u00e9' }));
check('printable emoji astral char', true, isPrintableKey({ key: '\u{1f600}' }));
check('dead key allowed', true, isPrintableKey({ key: 'Dead' }));
check('space ignored', false, isPrintableKey({ key: ' ' }));
check('enter ignored', false, isPrintableKey({ key: 'Enter' }));
check('escape ignored', false, isPrintableKey({ key: 'Escape' }));
check('arrow ignored', false, isPrintableKey({ key: 'ArrowDown' }));
check('backspace ignored', false, isPrintableKey({ key: 'Backspace' }));
check('tab ignored', false, isPrintableKey({ key: 'Tab' }));
check('ctrl+c ignored', false, isPrintableKey({ key: 'c', ctrlKey: true }));
check('meta+c ignored', false, isPrintableKey({ key: 'c', metaKey: true }));
check('alt+a ignored', false, isPrintableKey({ key: 'a', altKey: true }));
check('composing ignored', false, isPrintableKey({ key: 'a', isComposing: true }));
check('ime 229 ignored', false, isPrintableKey({ key: 'Process', keyCode: 229 }));
check('defaultPrevented ignored', false, isPrintableKey({ key: 'a', defaultPrevented: true }));

// 2. Paste key classification.
check('ctrl+v paste', true, isPasteKey({ key: 'v', ctrlKey: true, code: 'KeyV' }));
check('meta+v paste', true, isPasteKey({ key: 'V', metaKey: true, shiftKey: true, code: 'KeyV' }));
check('cyrillic ctrl+v via KeyV', true, isPasteKey({ key: '\u043c', ctrlKey: true, code: 'KeyV' }));
check('dvorak ctrl+k on physical KeyV not paste', false, isPasteKey({ key: 'k', ctrlKey: true, code: 'KeyV' }));
check('ctrl+c not paste', false, isPasteKey({ key: 'c', ctrlKey: true, code: 'KeyC' }));
check('meta+c not paste', false, isPasteKey({ key: 'c', metaKey: true, code: 'KeyC' }));
check('plain v not paste', false, isPasteKey({ key: 'v', code: 'KeyV' }));
check('alt+ctrl+v not paste', false, isPasteKey({ key: 'v', ctrlKey: true, altKey: true, code: 'KeyV' }));
check('ctrl+meta+v not paste', false, isPasteKey({ key: 'v', ctrlKey: true, metaKey: true, code: 'KeyV' }));

// 3. Editable target detection.
check('body not editable', false, isEditable(makeEl('body')));
check('button not editable', false, isEditable(makeEl('button')));
check('input editable', true, isEditable(makeEl('input')));
check('textarea editable', true, isEditable(makeEl('textarea')));
check('select editable', true, isEditable(makeEl('select')));
check('contenteditable editable', true, isEditable(makeEl('div', { isContentEditable: true })));
check('text node inside contenteditable editable', true, isEditable({ nodeType: 3, parentElement: makeEl('div', { isContentEditable: true }) }));
check('text node inside message not editable', false, isEditable({ nodeType: 3, parentElement: makeEl('p') }));
check('role=textbox editable', true, isEditable(makeEl('div', { role: 'textbox' })));

// 4. Visibility checks.
check('visible textarea', true, isVisible(makeEl('textarea')));
check('hidden textarea', false, isVisible(makeEl('textarea', { hidden: true })));
check('disabled textarea', false, isVisible(makeEl('textarea', { disabled: true })));
check('readonly textarea', false, isVisible(makeEl('textarea', { readOnly: true })));
check('hidden ancestor', false, isVisible(makeEl('textarea', { hiddenAncestor: true })));
check('zero client rects', false, isVisible(makeEl('textarea', { zeroRect: true })));

// 5. End-to-end keydown and paste routing.
const doc = makeDoc();
const mainInput = makeEl('textarea', { doc });
const sideInput = makeEl('textarea', { doc });
const pastedImages = [];
let overlay = false;
let active = { el: mainInput, pasteFiles: (fs) => { if (!fs?.length) return false; pastedImages.push(...fs); return true; } };

const stop = initAutofocus({
  doc,
  hasOverlay: () => overlay,
  activeComposer: () => active,
});

// Printable key focuses synchronously without preventDefault so browser inserts the char once.
const e1 = doc.fire('keydown', { key: 'h', target: doc.body });
check('printable focuses main', mainInput, doc.activeElement);
check('printable does not preventDefault', false, e1.defaultPrevented);
check('focus used preventScroll', [{ preventScroll: true }], mainInput.focusCalls);

// Second key when already focused in textarea does not re-focus.
doc.fire('keydown', { key: 'i', target: mainInput });
check('already focused does not re-focus', 1, mainInput.focusCalls.length);

// Button focused + letter focuses composer; button focused + Space or Escape does not.
const btn = makeEl('button', { doc });
doc.activeElement = btn;
doc.fire('keydown', { key: ' ', target: btn });
check('space on button stays on button', btn, doc.activeElement);
doc.fire('keydown', { key: 'Escape', target: btn });
check('escape on button stays on button', btn, doc.activeElement);
doc.fire('keydown', { key: 'c', ctrlKey: true, target: btn });
check('ctrl+c stays on button', btn, doc.activeElement);
doc.fire('keydown', { key: 'x', target: btn });
check('letter on button focuses main', mainInput, doc.activeElement);

// Focused input / select / contenteditable never loses focus.
for (const other of [makeEl('input', { doc }), makeEl('select', { doc }), makeEl('div', { doc, isContentEditable: true })]) {
  doc.activeElement = other;
  doc.fire('keydown', { key: 'a', target: other });
  check(`keeps focus on ${other.tagName}`, other, doc.activeElement);
  doc.fire('keydown', { key: 'v', ctrlKey: true, code: 'KeyV', target: other });
  check(`keeps focus on ctrl+v in ${other.tagName}`, other, doc.activeElement);
}

// Overlay or open <dialog> blocks autofocus.
doc.activeElement = doc.body;
overlay = true;
doc.fire('keydown', { key: 'a', target: doc.body });
check('overlay blocks keydown', doc.body, doc.activeElement);
doc.fire('paste', { target: doc.body, clipboardData: { getData: () => 'hello' } });
check('overlay blocks paste', doc.body, doc.activeElement);
overlay = false;

doc.dialogOpen = true;
doc.fire('keydown', { key: 'a', target: doc.body });
check('dialog[open] blocks keydown', doc.body, doc.activeElement);
doc.dialogOpen = false;

// Ctrl+V focuses composer on keydown; subsequent paste on composer is not duplicated by document paste listener.
doc.activeElement = doc.body;
const kv = doc.fire('keydown', { key: 'v', ctrlKey: true, code: 'KeyV', target: doc.body });
check('ctrl+v focuses composer', mainInput, doc.activeElement);
check('ctrl+v does not preventDefault', false, kv.defaultPrevented);
const nativePaste = doc.fire('paste', { target: mainInput, clipboardData: { getData: () => 'pasted' } });
check('paste on focused composer ignored by fallback', false, nativePaste.defaultPrevented);
check('no duplicate insert when composer already target', '', mainInput.value);

// Non-keyboard paste (e.g. Edit -> Paste) on body inserts text once and fires input.
doc.activeElement = doc.body;
mainInput.value = 'hi ';
mainInput.selectionStart = mainInput.selectionEnd = 3;
const menuPaste = doc.fire('paste', { target: doc.body, clipboardData: { getData: () => 'there' } });
check('menu paste focuses composer', mainInput, doc.activeElement);
check('menu paste prevents default', true, menuPaste.defaultPrevented);
check('menu paste inserts text at caret', 'hi there', mainInput.value);
check('menu paste dispatches input', 1, mainInput.inputEvents);

// Non-keyboard paste with image file attaches file instead of inserting text.
doc.activeElement = doc.body;
const imgFile = { type: 'image/png', name: 'shot.png' };
const imgPaste = doc.fire('paste', { target: doc.body, clipboardData: { files: [imgFile], getData: () => 'ignored' } });
check('image paste prevents default', true, imgPaste.defaultPrevented);
check('image paste forwards file', [imgFile], pastedImages);
check('image paste does not insert text', 'hi there', mainInput.value);

// Switching active composer (e.g. side thread / worker page) routes to that composer.
doc.activeElement = doc.body;
active = { el: sideInput, pasteFiles: () => false };
doc.fire('keydown', { key: 'y', target: doc.body });
check('side page composer gets focus', sideInput, doc.activeElement);

// Disabled or absent composer does nothing.
doc.activeElement = doc.body;
sideInput.disabled = true;
doc.fire('keydown', { key: 'z', target: doc.body });
check('disabled composer ignored', doc.body, doc.activeElement);
sideInput.disabled = false;
active = null;
doc.fire('keydown', { key: 'z', target: doc.body });
check('null composer ignored', doc.body, doc.activeElement);

stop();

if (fails.length) {
  console.log(fails.join('\n'));
  console.log(`autofocus: ${fails.length} failed`);
  process.exit(1);
}

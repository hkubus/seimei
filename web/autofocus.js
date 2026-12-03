// Route unfocused printable typing and paste into whichever composer is visible.

const EDITABLE = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="searchbox"], [role="combobox"]';

export function isEditable(node) {
  const el = node?.nodeType === 3 ? node.parentElement : node;
  if (!el) return false;
  const tag = el.tagName?.toUpperCase();
  if (!tag || tag === 'BODY' || tag === 'HTML') return false;
  if (el.isContentEditable) return true;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  return !!el.closest?.(EDITABLE);
}

// Single printable characters (excluding Space, which scrolls and activates buttons) and dead keys.
export function isPrintableKey(e) {
  if (!e || e.defaultPrevented || e.isComposing || e.keyCode === 229) return false;
  if (e.ctrlKey || e.metaKey || e.altKey) return false;
  if (e.key === 'Dead') return true;
  if (typeof e.key !== 'string' || !e.key) return false;
  const chars = [...e.key];
  if (chars.length !== 1) return false;
  const cp = chars[0].codePointAt(0);
  return cp > 0x20 && cp !== 0x7f;
}

// Ctrl+V / Cmd+V (and Shift variants), including physical KeyV on non-Latin keyboard layouts.
export function isPasteKey(e) {
  if (!e || e.defaultPrevented || e.isComposing || e.keyCode === 229) return false;
  if (e.altKey || Boolean(e.ctrlKey) === Boolean(e.metaKey)) return false;
  const key = typeof e.key === 'string' ? e.key : '';
  return key.toLowerCase() === 'v' || (e.code === 'KeyV' && !/^[a-z]$/i.test(key));
}

export function isVisible(el) {
  if (!el || !el.isConnected || el.hidden || el.disabled || el.readOnly) return false;
  if (el.closest?.('[hidden]')) return false;
  if (typeof el.getClientRects === 'function' && el.getClientRects().length === 0) return false;
  if (typeof getComputedStyle === 'function') {
    const s = getComputedStyle(el);
    if (s.display === 'none' || s.visibility === 'hidden' || s.pointerEvents === 'none') return false;
  }
  return true;
}

export function insertText(el, text) {
  const start = el.selectionStart ?? el.value.length;
  const end = el.selectionEnd ?? el.value.length;
  if (typeof el.setRangeText === 'function') {
    el.setRangeText(text, start, end, 'end');
  } else {
    el.value = el.value.slice(0, start) + text + el.value.slice(end);
    const pos = start + text.length;
    el.setSelectionRange?.(pos, pos);
  }
  el.dispatchEvent(new Event('input', { bubbles: true }));
}

export function initAutofocus({ activeComposer, hasOverlay, doc = document } = {}) {
  const pick = () => {
    if (hasOverlay?.()) return null;
    if (doc.querySelector?.('dialog[open]')) return null;
    const target = activeComposer?.();
    if (!target?.el || !isVisible(target.el)) return null;
    return target;
  };

  const onKeydown = (e) => {
    if (!isPrintableKey(e) && !isPasteKey(e)) return;
    if (isEditable(doc.activeElement) || isEditable(e.target)) return;
    const target = pick();
    if (!target) return;
    // Focus synchronously before the default action so the browser inserts the key or paste once.
    target.el.focus({ preventScroll: true });
  };

  const onPaste = (e) => {
    if (e.defaultPrevented) return;
    if (isEditable(doc.activeElement) || isEditable(e.target)) return;
    const target = pick();
    if (!target) return;
    target.el.focus({ preventScroll: true });
    if (target.pasteFiles?.(e.clipboardData?.files)) {
      e.preventDefault();
      return;
    }
    const text = e.clipboardData?.getData?.('text/plain');
    if (text) {
      e.preventDefault();
      insertText(target.el, text);
    }
  };

  doc.addEventListener('keydown', onKeydown);
  doc.addEventListener('paste', onPaste);
  return () => {
    doc.removeEventListener('keydown', onKeydown);
    doc.removeEventListener('paste', onPaste);
  };
}

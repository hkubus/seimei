// Event-driven floating pill for live edits and finished turns scrolled above the chat viewport.

// True only when node is mounted, visible in layout, and completely above container's top edge.
export function isAboveViewport(node, container, margin = 2) {
  if (!node || !container || !node.isConnected || container.hidden) return false;
  if (node.closest?.('[hidden]')) return false;
  const view = container.getBoundingClientRect?.();
  const rect = node.getBoundingClientRect?.();
  if (!view || !rect || view.height <= 0 || rect.height <= 0) return false;
  return rect.bottom <= view.top + margin;
}

// Compact label for the unread-above pill: singular names the event, plural counts them.
export function pingLabel(entries) {
  if (!entries || entries.length === 0) return '';
  if (entries.length === 1) {
    return entries[0].kind === 'finished' ? 'task finished' : 'updated above';
  }
  let allFinished = true;
  for (const e of entries) {
    if (e.kind !== 'finished') {
      allFinished = false;
      break;
    }
  }
  return allFinished ? `${entries.length} tasks finished` : `${entries.length} updated above`;
}

// Manages the unread-above queue, lazy IntersectionObserver, smooth jump, and pill visibility.
export function createOffscreenPing({
  container,
  pill,
  labelEl,
  goBtn,
  closeBtn,
  isActive = null,
  onJump = null,
  flashNode = null,
  ObserverCtor = null,
} = {}) {
  const items = new Map();
  const nodeToKey = new Map();
  let observer = null;

  function teardownObserverIfEmpty() {
    if (items.size === 0 && observer) {
      observer.disconnect();
      observer = null;
    }
  }

  function deleteKey(key) {
    const entry = items.get(key);
    if (!entry) return false;
    items.delete(key);
    if (nodeToKey.get(entry.node) === key) nodeToKey.delete(entry.node);
    observer?.unobserve(entry.node);
    return true;
  }

  function pruneDisconnected() {
    let changed = false;
    for (const [key, entry] of [...items.entries()]) {
      if (!entry.node?.isConnected) {
        if (deleteKey(key)) changed = true;
      }
    }
    return changed;
  }

  function ensureObserver() {
    if (observer) return observer;
    const Ctor = ObserverCtor || (typeof IntersectionObserver === 'function' ? IntersectionObserver : null);
    if (!Ctor || !container) return null;
    // threshold 0 clears a row as soon as any part enters the viewport, including tall messages.
    observer = new Ctor((entries) => {
      let changed = false;
      for (const io of entries) {
        const key = nodeToKey.get(io.target);
        if (key === undefined) continue;
        const scrolledPastBelow = Boolean(
          io.rootBounds && io.rootBounds.height > 0
          && io.boundingClientRect && io.boundingClientRect.top >= io.rootBounds.bottom
        );
        if (io.isIntersecting || !io.target.isConnected || scrolledPastBelow) {
          if (deleteKey(key)) changed = true;
        }
      }
      if (changed) sync();
    }, { root: container, threshold: 0 });
    return observer;
  }

  function position() {
    if (!pill || pill.hidden || !container) return;
    const r = container.getBoundingClientRect?.();
    if (r && r.height > 0) pill.style.top = `${Math.round(r.top + 10)}px`;
  }

  function sync() {
    pruneDisconnected();
    teardownObserverIfEmpty();
    const show = items.size > 0 && (!isActive || isActive());
    if (!pill) return;
    if (!show) {
      if (!pill.hidden) pill.hidden = true;
      return;
    }
    const text = pingLabel([...items.values()]);
    if (labelEl) labelEl.textContent = text;
    goBtn?.setAttribute?.('aria-label', `Jump to ${text}`);
    const wasHidden = pill.hidden;
    pill.hidden = false;
    if (wasHidden) position();
  }

  function notify(node, kind = 'updated', key = null) {
    if (!node || !node.isConnected) return false;
    if (isActive && !isActive()) return false;
    const k = key != null ? String(key) : node;
    if (!isAboveViewport(node, container)) {
      const removedNode = removeNode(node);
      const removedKey = deleteKey(k);
      if (removedKey && !removedNode) sync();
      return false;
    }
    // Re-keying the same DOM node across chained edits keeps one entry and one observer binding.
    const prevKey = nodeToKey.get(node);
    let nextKind = kind;
    if (prevKey !== undefined && prevKey !== k) {
      if (items.get(prevKey)?.kind === 'updated') nextKind = 'updated';
      items.delete(prevKey);
    }
    const existing = items.get(k);
    if (existing) {
      if (existing.node !== node) {
        if (nodeToKey.get(existing.node) === k) nodeToKey.delete(existing.node);
        observer?.unobserve(existing.node);
        nodeToKey.set(node, k);
        ensureObserver()?.observe(node);
      }
      // Keep 'updated' if either event was an in-place edit (e.g. edited reply followed by turn_done).
      nextKind = existing.kind === 'updated' || nextKind === 'updated' ? 'updated' : 'finished';
      items.set(k, { key: k, node, kind: nextKind });
    } else {
      items.set(k, { key: k, node, kind: nextKind });
      nodeToKey.set(node, k);
      ensureObserver()?.observe(node);
    }
    sync();
    return true;
  }

  function removeNode(node) {
    if (!node) return false;
    const key = nodeToKey.get(node);
    if (key === undefined) return false;
    const removed = deleteKey(key);
    if (removed) sync();
    return removed;
  }

  function removeKey(key) {
    if (key == null) return false;
    const removed = deleteKey(String(key));
    if (removed) sync();
    return removed;
  }

  // Pick the entry closest above the viewport so repeated taps step upward without skipping rows.
  function pickNextTarget() {
    let best = null;
    let bestBottom = -Infinity;
    for (const entry of items.values()) {
      const rect = entry.node.getBoundingClientRect?.();
      const b = rect ? rect.bottom : 0;
      if (!best || b >= bestBottom) {
        best = entry;
        bestBottom = b;
      }
    }
    return best;
  }

  function jump() {
    pruneDisconnected();
    const target = pickNextTarget();
    if (!target) {
      sync();
      return null;
    }
    deleteKey(target.key);
    if (onJump) {
      onJump(target.node, target);
    } else {
      target.node.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
      flashNode?.(target.node);
    }
    sync();
    return target;
  }

  function dismiss() {
    if (items.size === 0 && !observer) return;
    items.clear();
    nodeToKey.clear();
    teardownObserverIfEmpty();
    sync();
  }

  function refreshVisibility() {
    let changed = pruneDisconnected();
    if (!isActive || isActive()) {
      for (const [key, entry] of [...items.entries()]) {
        if (!isAboveViewport(entry.node, container)) {
          if (deleteKey(key)) changed = true;
        }
      }
    }
    if (changed) sync();
    else {
      sync();
      position();
    }
  }

  const onGoClick = () => jump();
  const onCloseClick = (e) => {
    e?.stopPropagation?.();
    dismiss();
  };
  goBtn?.addEventListener?.('click', onGoClick);
  closeBtn?.addEventListener?.('click', onCloseClick);

  function destroy() {
    goBtn?.removeEventListener?.('click', onGoClick);
    closeBtn?.removeEventListener?.('click', onCloseClick);
    dismiss();
  }

  return {
    notify,
    removeNode,
    removeKey,
    jump,
    dismiss,
    sync,
    position,
    refreshVisibility,
    count: () => items.size,
    hasObserver: () => !!observer,
    entries: () => [...items.values()],
    destroy,
  };
}

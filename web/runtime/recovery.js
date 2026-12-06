// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Index the small labels separately so opening the editor never reads every stored font.
const MAX_CHECKPOINTS = 8;
const CHECKPOINT_AGE = 7 * 24 * 60 * 60 * 1000;
const lock = key => 'runebender-draft-' + key;

function openDrafts() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open('runebender-recovery', 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore('labels');
      request.result.createObjectStore('sources');
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function read(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

// Scalar keys contain complete packages, [id] contains draft text, and [id, path] contains
// the latest replacement for that file. Array keys sort after strings in IndexedDB.
const draftParts = id => IDBKeyRange.bound([id], [id, []]);
const draftFiles = id => IDBKeyRange.bound([id, ''], [id, []]);
function deleteDraft(labels, sources, id) {
  labels.delete(id);
  sources.delete(id);
  sources.delete(draftParts(id));
}

// IDB commits both stores together. An interrupted or quota-denied write leaves the last
// complete checkpoint readable, including when a closed tab's draft moves to a new session.
function write(db, edit) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(['labels', 'sources'], 'readwrite');
    tx.oncomplete = resolve;
    tx.onabort = () => reject(tx.error || new Error('Storage transaction aborted'));
    const labels = tx.objectStore('labels'), sources = tx.objectStore('sources');
    const inventory = labels.getAll();
    inventory.onsuccess = () => {
      try {
        edit(labels, sources, inventory.result);
      } catch (error) {
        reject(error);
        tx.abort();
      }
    };
  });
}

function retainDrafts(labels, sources, all, active, checkpoint) {
  let count = all.length + Number(checkpoint !== undefined && !all.some(item => item.id === checkpoint));
  const removable = all.filter(item => item.id !== checkpoint && !active.has(lock(item.id)))
    .sort((a, b) => a.savedAt - b.savedAt);
  const cutoff = Date.now() - CHECKPOINT_AGE;
  for (const item of removable) {
    if (count <= MAX_CHECKPOINTS && item.savedAt >= cutoff) break;
    deleteDraft(labels, sources, item.id);
    count--;
  }
  if (checkpoint !== undefined && count > MAX_CHECKPOINTS) {
    throw new Error('All local recovery slots are in use by open tabs');
  }
}

async function activeDrafts(locks) {
  try { return new Set((await locks?.query())?.held.map(entry => entry.name)); }
  catch { return new Set(); }
}

export function fontRecovery({ capture, restore, warn, ephemeral = false }) {
  if (ephemeral) return { observe() {}, flush() {}, newDocument() {}, async offer() { return false; } };
  const id = Array.from(crypto.getRandomValues(new Uint32Array(4)), n => n.toString(16).padStart(8, '0')).join('');
  let database, observed, committed, timer, deadline, retry = false, hasRecord = false, generation = 0;
  let writes = Promise.resolve();
  let lockProtected = false;
  const open = () => database ??= openDrafts().catch(error => { database = undefined; throw error; });
  const report = error => warn(String(error?.message || error));

  function cancel() {
    clearTimeout(timer);
    timer = undefined;
    deadline = undefined;
  }
  function clear() {
    cancel();
    observed = undefined;
    committed = undefined;
    retry = false;
    generation++;
    if (hasRecord) {
      hasRecord = false;
      open().then(db => write(db, (labels, sources) => deleteDraft(labels, sources, id))).catch(report);
    }
  }
  function flush() {
    if (timer === undefined && !retry) return;
    cancel();
    retry = false;
    const current = generation, snapshot = observed;
    const { featureDraft, master } = snapshot;
    function failed(error) {
      if (current !== generation || observed !== snapshot) return;
      retry = true;
      report(error);
    }
    try {
      const { name, revision, base, files } = capture(committed);
      const label = { id, name, revision, master, savedAt: Date.now(), lockProtected };
      writes = writes.then(async () => {
        const db = await open();
        const active = await activeDrafts(navigator.locks);
        if (current !== generation) return;
        let written = false;
        await write(db, (labels, sources, all) => {
          if (current !== generation) return;
          // A checkpoint may have been cleared in another tab since the last write.
          let savedBase = base;
          if (!savedBase && !all.some(item => item.id === id)) {
            if (observed !== snapshot) return;
            const saved = capture(undefined);
            if (saved.revision !== revision) return;
            savedBase = saved.base;
          }
          retainDrafts(labels, sources, all, active, id);
          hasRecord = true;
          labels.put(label, id);
          if (savedBase) {
            sources.delete(draftParts(id));
            sources.put({ base: savedBase }, id);
          } else {
            for (const [path, bytes] of files) {
              // A structured clone of a view also copies its underlying allocation.
              sources.put([path, bytes.slice()], [id, path]);
            }
          }
          sources.put({ featureDraft }, [id]);
          written = true;
        });
        if (written && current === generation) committed = { name, revision };
      }).catch(failed);
    } catch (error) { failed(error); }
  }
  function observe(state, keepDownload) {
    if (state.revision == null) {
      if (observed && !keepDownload) clear();
      return;
    }
    if (observed && observed.revision === state.revision && observed.featureDraft === state.featureDraft &&
        observed.master === state.master) return;
    observed = { revision: state.revision, featureDraft: state.featureDraft, master: state.master };
    // During continuous input, checkpoint at least once every eight seconds.
    deadline ??= performance.now() + 8000;
    clearTimeout(timer);
    timer = setTimeout(flush, Math.max(0, Math.min(900, deadline - performance.now())));
  }

  async function offer() {
    let db;
    try { db = await open(); } catch { return false; } // Report storage failure on the first edit.
    let locks = navigator.locks;
    if (locks) {
      // The browser releases this lock on navigation, tab close, or process death.
      try {
        await new Promise((resolve, reject) => {
          locks.request(lock(id), () => { lockProtected = true; resolve(); return new Promise(() => {}); }).catch(reject);
        });
      } catch { locks = null; }
    }
    const active = await activeDrafts(locks);
    await write(db, (labels, sources, all) => retainDrafts(labels, sources, all, active));
    const all = await read(db.transaction('labels').objectStore('labels').getAll());
    const choices = all.filter(item => !active.has(lock(item.id))).sort((a, b) => b.savedAt - a.savedAt);
    if (!choices.length) return false;
    const dialog = document.querySelector('#recovery');
    const picker = dialog.querySelector('#drafts');
    picker.querySelector('.checkpoint-choices').replaceChildren(...choices.map((item, index) => {
      const choice = document.createElement('input');
      choice.type = 'radio';
      choice.name = 'checkpoint';
      choice.value = item.id;
      choice.checked = index === 0;
      const label = document.createElement('label');
      label.append(choice, item.name + ' · ' + new Date(item.savedAt).toLocaleString());
      return label;
    }));
    const selected = () => picker.querySelector('input:checked').value;
    // A checkpoint written without a lifetime lock may still belong to a running editor.
    const canRemove = () => Boolean(locks && choices.find(item => item.id === selected())?.lockProtected);
    const discard = dialog.querySelector('[value="discard"]');
    const showActions = () => {
      discard.disabled = !canRemove();
      discard.title = discard.disabled ? 'Another tab may own this checkpoint. You can recover a copy.' : '';
    };
    picker.onchange = showActions;
    showActions();
    const decision = new Promise(resolve => dialog.addEventListener('close', resolve, { once: true }));
    dialog.showModal();
    await decision;
    const action = dialog.returnValue;
    if (action === 'clear') {
      if (window.confirm('Clear recovery checkpoints for this site? Open editor tabs may write new checkpoints as you edit.')) {
        await write(db, (labels, sources) => { labels.clear(); sources.clear(); });
      }
      return false;
    }
    if (action !== 'restore' && action !== 'discard') return false;
    const old = selected();
    async function use() {
      if (action === 'discard') {
        if (!canRemove()) return false;
        await write(db, (labels, sources) => deleteDraft(labels, sources, old));
        return false;
      }
      const tx = db.transaction(['labels', 'sources']);
      const store = tx.objectStore('sources');
      const [label, source, draft, files] = await Promise.all([
        read(tx.objectStore('labels').get(old)), read(store.get(old)),
        read(store.get([old])), read(store.getAll(draftFiles(old))),
      ]);
      if (!label || !source) throw new Error('This checkpoint was already handled in another tab');
      // Older versions kept one complete bundle and the feature draft at the scalar key.
      const base = source.base ?? source.bytes;
      const featureDraft = draft ? draft.featureDraft : source.featureDraft;
      const revision = restore(label, base, files, featureDraft);
      hasRecord = true;
      const active = await activeDrafts(locks);
      await write(db, (labels, sources, all) => {
        // Without Web Locks the other tab may still own this record. Restore a copy.
        if (canRemove()) {
          deleteDraft(labels, sources, old);
          all = all.filter(item => item.id !== old);
        }
        retainDrafts(labels, sources, all, active, id);
        labels.put({ ...label, id, revision, lockProtected }, id);
        sources.put({ base }, id);
        sources.put({ featureDraft }, [id]);
        for (const file of files) sources.put(file, [id, file[0]]);
      });
      committed = { name: label.name, revision };
      observed = { revision, featureDraft, master: label.master };
      return true;
    }
    if (!locks) return use();
    return locks.request(lock(old), { ifAvailable: true }, held => {
      if (!held) throw new Error('This checkpoint is in use in another tab');
      return use();
    });
  }
  return { observe, flush, newDocument: clear, offer };
}

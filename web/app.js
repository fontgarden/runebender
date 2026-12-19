import init, * as wasm from './pkg/runebender_browser.js';
const { BrowserEditor, fontRecovery, GpuPresenter } = wasm;
const canvas = document.querySelector('#app');
// Keep this canvas as the input and accessibility target across presenter changes.
let context;
const options = new URLSearchParams(location.search);
const requested = options.get('renderer') || (GpuPresenter ? 'auto' : 'cpu');
const ephemeral = options.get('ephemeral') === '1';
let backend = 'cpu', presenter, surface, switching = false, repaint = true, surfaceId = 0;
const textInput = document.querySelector('#text-input');
const semantics = document.querySelector('#semantics');
const accessibility = wasm.accessibilityBridge(semantics, textInput, canvas, (id, kind, a = 0, b = 0) => {
  if (deferIfReentering(() => { editor?.access_action(id, kind, a, b); schedule(); })) return;
  runWasm(() => editor?.access_action(id, kind, a, b));
  schedule();
});
let composing = false;
const loading = document.querySelector('#loading');
let editor, pending = false, stopped = false, started = false, scale = 1, lastTick = 0, move;
let wasmDepth = 0;
const deferred = [];
function runWasm(fn) {
  wasmDepth++;
  try {
    return fn();
  } finally {
    wasmDepth--;
    if (wasmDepth === 0 && deferred.length) {
      const queued = deferred.splice(0);
      queueMicrotask(() => {
        for (const task of queued) {
          if (!stopped) task();
        }
      });
    }
  }
}
function deferIfReentering(fn) {
  if (wasmDepth > 0) {
    deferred.push(fn);
    return true;
  }
  return false;
}
let lastDown = { time: 0, x: 0, y: 0, count: 0 };
const heldKeys = new Map();
const measurements = { frames: 0, renderMs: [], width: 0, height: 0, scale: 1 };
const platform = navigator.userAgentData?.platform || navigator.platform;
const useSuper = /^(Mac|iPhone|iPad|iPod)/i.test(platform);
const mods = e => (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.altKey ? 4 : 0) | (e.metaKey ? 8 : 0);
function fail(error) {
  stopped = true;
  loading.hidden = false;
  document.querySelector('#status').textContent = started
    ? 'Runebender encountered an error'
    : 'Runebender could not start';
  document.querySelector('#error').textContent = String(error);
  console.error(error?.stack || error);
}
// Fonts on disk: the File System Access API reads and writes the folder the user picks.
const folder = { handle: null, name: null, portable: false, busy: false, generation: 0, queuedSave: null,
  baseline: new Map(), pendingWrite: null, pendingCopy: null };
const hasFolders = typeof window.showDirectoryPicker === 'function';
const recovery = fontRecovery({
  ephemeral,
  capture(previous) {
    const name = folder.name || previous?.name || JSON.parse(editor.state()).source.split('/').pop();
    const revision = editor.recovery_revision();
    const delta = previous?.revision === undefined ? undefined : editor.recovery_delta(previous.revision);
    if (delta === undefined) return { name, revision, base: editor.recovery_bundle() };
    return { name, revision, files: unbundle(delta).files };
  },
  restore(label, base, replacements, featureDraft) {
    const files = new Map(unbundle(base).files);
    for (const [path, bytes] of replacements) files.set(path, bytes);
    const error = editor.open_bundle(null, bundle(Array.from(files)));
    if (error) throw new Error(error);
    editor.restore_draft(label.master, featureDraft);
    // A checkpoint always opens as an independent copy, even if the original folder changed.
    Object.assign(folder, { name: label.name, handle: null, portable: true, archiveDownload: false });
    return editor.recovery_revision();
  },
  warn(message) {
    if (!editor || stopped) return;
    if (deferIfReentering(() => { if (editor && !stopped) { runWasm(() => editor.host_result('recovery', false, message)); schedule(); } })) return;
    runWasm(() => editor.host_result('recovery', false, message));
    schedule();
  },
});
function bundle(files) {
  let offset = 0;
  const manifest = new TextEncoder().encode(JSON.stringify(files.map(([path, bytes]) => {
    const entry = [path, offset, bytes.byteLength];
    offset += bytes.byteLength;
    return entry;
  })));
  const out = new Uint8Array(4 + manifest.length + offset);
  new DataView(out.buffer).setUint32(0, manifest.length, true);
  out.set(manifest, 4);
  let at = 4 + manifest.length;
  for (const [, bytes] of files) { out.set(bytes, at); at += bytes.byteLength; }
  return out;
}
function unbundle(bytes) {
  const length = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  const manifest = JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + length)));
  const data = bytes.subarray(4 + length);
  return { files: manifest.files.map(([path, offset, size]) => [path, data.subarray(offset, offset + size)]), prune: manifest.prune };
}
const MAX_FOLDER_FILES = 32_768;
const MAX_FOLDER_BYTES = 256 * 1024 * 1024;
const MAX_FOLDER_DEPTH = 64;
function checkFolderDepth(depth) {
  if (depth >= MAX_FOLDER_DEPTH) {
    throw new Error(`A source folder can contain at most ${MAX_FOLDER_DEPTH} nested folders`);
  }
}
async function readSourceFile(path, file, input) {
  if (input.files.length >= MAX_FOLDER_FILES) throw new Error(`A source folder can contain at most ${MAX_FOLDER_FILES} files`);
  if (file.size > MAX_FOLDER_BYTES - input.bytes) throw new Error('A source folder can contain at most 256 MiB of files');
  input.bytes += file.size;
  input.files.push([path, new Uint8Array(await file.arrayBuffer())]);
}
async function readTree(directory, prefix, input, depth = 0) {
  checkFolderDepth(depth);
  for await (const [name, handle] of directory.entries()) {
    if (skipEntry(name)) continue;
    if (handle.kind === 'file') await readSourceFile(prefix + name, await handle.getFile(), input);
    else await readTree(handle, `${prefix}${name}/`, input, depth + 1);
  }
}
// Include project sidecars and nested masters, leaving out Git internals and Finder metadata.
const skipEntry = name => name === '.git' || name === '.DS_Store';
async function writeFile(directory, path, bytes, before, progress) {
  const parts = path.split('/');
  let at = directory;
  for (const part of parts.slice(0, -1)) at = await at.getDirectoryHandle(part, { create: true });
  const newFile = before === undefined;
  const file = await at.getFileHandle(parts.at(-1), { create: newFile });
  let writable;
  try {
    writable = await file.createWritable();
    await writable.write(bytes);
    await writable.close();
  } catch (error) {
    // Release the handle so a subsequent Save can retry this file.
    if (writable) await writable.abort().catch(() => {});
    // A new file handle can leave an empty file even if the first content write fails.
    if (newFile && (await file.getFile().catch(() => null))?.size === 0) {
      progress.baseline.set(path, new Uint8Array());
      progress.published.add(path);
    }
    throw error;
  }
}
async function existingFile(directory, path) {
  const parts = path.split('/');
  try {
    for (const part of parts.slice(0, -1)) directory = await directory.getDirectoryHandle(part);
    const file = await directory.getFileHandle(parts.at(-1));
    const current = await file.getFile();
    if (current.size > MAX_FOLDER_BYTES) throw new Error(`${path} exceeds the 256 MiB source file limit`);
    return new Uint8Array(await current.arrayBuffer());
  } catch (error) {
    if (error.name === 'NotFoundError') return undefined;
    throw error;
  }
}
function sameBytes(a, b) {
  if (a === b) return true;
  if (a === undefined || b === undefined || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}
// Omission means deletion only for files the editor manages in this package.
function desiredFiles(files, prune, baseline) {
  const desired = new Map(files);
  const glyphDirectories = new Set(prune);
  const optionalTables = new Set();
  for (const directory of glyphDirectories) {
    if (directory !== 'glyphs' && !directory.endsWith('/glyphs')) continue;
    const prefix = directory.slice(0, -'glyphs'.length);
    for (const name of ['features.fea', 'groups.plist', 'kerning.plist']) optionalTables.add(prefix + name);
  }
  for (const path of baseline.keys()) {
    const managedGlyph = path.endsWith('.glif') && glyphDirectories.has(path.slice(0, path.lastIndexOf('/')));
    if (!desired.has(path) && (managedGlyph || optionalTables.has(path))) {
      desired.set(path, undefined);
    }
  }
  return desired;
}
async function writeChanges(directory, files, prune, progress) {
  const { baseline, published } = progress;
  let activePath;
  // Check every proposed change before writing the first file.
  try {
    const changes = [];
    for (const [path, bytes] of desiredFiles(files, prune, baseline)) {
      activePath = path;
      const before = baseline.get(path);
      if (sameBytes(before, bytes)) continue;
      const current = await existingFile(directory, path);
      if (!sameBytes(current, before) && !sameBytes(current, bytes)) {
        throw new Error(`${path} changed outside Runebender. Save As to a different folder or reopen the project.`);
      }
      changes.push([path, bytes]);
    }
    for (const [path, bytes] of changes) {
      activePath = path;
      // Recheck immediately before each write and remember each completed change for a retry.
      const current = await existingFile(directory, path);
      if (!sameBytes(current, bytes)) {
        if (!sameBytes(current, baseline.get(path))) throw new Error(`${path} changed during Save. Save As to a different folder or reopen the project.`);
        if (bytes === undefined) {
          const parts = path.split('/');
          let parent = directory;
          for (const part of parts.slice(0, -1)) parent = await parent.getDirectoryHandle(part);
          await parent.removeEntry(parts.at(-1));
        } else {
          await writeFile(directory, path, bytes, current, progress);
        }
        published.add(path);
      }
      if (bytes === undefined) baseline.delete(path);
      else baseline.set(path, bytes.slice());
    }
  } catch (error) {
    if (!published.size) throw error;
    const count = published.size === 1 ? '1 file' : `${published.size} files`;
    throw new Error(
      `The folder was partially saved (${count} written or removed). ` +
      `Could not save ${activePath}: ${error.message}. ` +
      'Your edits remain pending. Retry Save or use Download Editable Sources for a backup.',
      { cause: error },
    );
  }
}
const handleStore = {
  open: () => new Promise((resolve, reject) => {
    const request = indexedDB.open('runebender', 1);
    request.onupgradeneeded = () => request.result.createObjectStore('handles');
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  }),
  async get() {
    if (ephemeral) return null;
    try {
      const db = await this.open();
      return await new Promise((resolve, reject) => {
        const tx = db.transaction('handles');
        tx.oncomplete = tx.onabort = () => db.close();
        const request = tx.objectStore('handles').get('font');
        request.onsuccess = () => resolve(request.result ?? null);
        request.onerror = () => reject(request.error);
      });
    } catch { return null; }
  },
  async set(handle) {
    if (ephemeral) return;
    try {
      const db = await this.open();
      try {
        await new Promise((resolve, reject) => {
          const tx = db.transaction('handles', 'readwrite');
          tx.oncomplete = resolve;
          tx.onabort = () => reject(tx.error);
          if (handle) tx.objectStore('handles').put(handle, 'font');
          else tx.objectStore('handles').delete('font');
        });
      } finally { db.close(); }
    } catch { /* remembering the folder is a convenience */ }
  },
};
async function openSources(name, files, directory) {
  // A picker or directory read may finish after the user has made another edit.
  if (JSON.parse(editor.state()).modified) throw new Error('Save the current font before opening another folder');
  const ufoName = name.toLowerCase().endsWith('.ufo') && files.some(([path]) => path === 'metainfo.plist') ? name : null;
  const error = editor.open_bundle(ufoName, bundle(files));
  if (error) throw new Error(error);
  recovery.newDocument();
  folder.name = name;
  folder.portable = !directory;
  folder.archiveDownload = false;
  folder.handle = directory;
  folder.generation++;
  folder.baseline = directory ? new Map(files) : new Map();
  folder.pendingWrite = null;
  folder.pendingCopy = null;
  await handleStore.set(directory);
}
async function openFolder(directory) {
  const input = { files: [], bytes: 0 };
  await readTree(directory, '', input);
  await openSources(directory.name, input.files, directory);
}
async function importFolder(offerPicker) {
  const dialog = document.querySelector('#source-import');
  const input = document.querySelector('#source-folder');
  input.value = '';
  const selection = new Promise((resolve, reject) => {
    input.onchange = () => dialog.close('selected');
    input.oncancel = () => dialog.close();
    dialog.onclose = () => {
      input.onchange = input.oncancel = dialog.onclose = null;
      if (dialog.returnValue === 'selected' && input.files.length) resolve(Array.from(input.files));
      else reject(new DOMException('Folder selection cancelled', 'AbortError'));
    };
  });
  dialog.returnValue = '';
  dialog.showModal();
  if (offerPicker && navigator.userActivation?.isActive) {
    // An embedded host may deny a programmatic picker. The visible input still works.
    try { input.click(); } catch { /* choose the folder from the dialog */ }
  }
  const selected = await selection;
  input.value = '';
  const root = selected[0].webkitRelativePath.split('/')[0];
  const source = { files: [], bytes: 0 };
  for (const file of selected) {
    const [name, ...parts] = file.webkitRelativePath.split('/');
    if (!root || name !== root || !parts.length) throw new Error('Choose one project folder');
    if (parts.some(skipEntry)) continue;
    checkFolderDepth(parts.length - 1);
    await readSourceFile(parts.join('/'), file, source);
  }
  await openSources(root, source.files, null);
}
async function chooseFolder() {
  if (!hasFolders) return importFolder(true);
  try {
    const directory = await window.showDirectoryPicker({ id: 'runebender-font', mode: 'read' });
    await openFolder(directory);
  } catch (error) {
    if (error.name === 'NotAllowedError' || error.name === 'SecurityError') return importFolder(false);
    throw error;
  }
}
async function saveFolder(intoNewFolder) {
  let directory = folder.handle;
  if (intoNewFolder || !directory) {
    directory = await window.showDirectoryPicker({ id: 'runebender-font', mode: 'readwrite' });
    intoNewFolder = true;
  }
  const bytes = editor.save_bundle(intoNewFolder);
  if (!bytes.length) return false;
  const { files, prune } = unbundle(bytes);
  const currentFolder = folder.handle && (!intoNewFolder || await directory.isSameEntry(folder.handle));
  let progress;
  if (currentFolder) {
    progress = folder.pendingWrite ??= { baseline: new Map(folder.baseline), published: new Set() };
  } else {
    if (!folder.pendingCopy || !await directory.isSameEntry(folder.pendingCopy.directory)) {
      folder.pendingCopy = { directory, baseline: new Map(), published: new Set() };
    }
    progress = folder.pendingCopy;
  }
  await writeChanges(directory, files, prune, progress);
  folder.baseline = progress.baseline;
  folder.pendingWrite = null;
  if (!currentFolder) folder.pendingCopy = null;
  folder.handle = directory;
  folder.name = directory.name;
  folder.archiveDownload = false;
  await handleStore.set(directory);
  return true;
}
function downloadSources(permissionDenied) {
  const bytes = editor.source_zip();
  if (!bytes.length) return;
  const name = folder.name || JSON.parse(editor.state()).source.split('/').pop() || 'Runebender';
  const filename = name + '.zip';
  const url = URL.createObjectURL(new Blob([bytes], { type: 'application/zip' }));
  const link = document.createElement('a');
  link.download = filename;
  link.href = url;
  try {
    document.body.append(link);
    link.click();
  } finally {
    link.remove();
    // The browser may start reading the blob after the click handler returns.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
  recovery.flush();
  folder.archiveDownload = true;
  // A copy of a writable project leaves any edits pending for its source folder.
  const kind = permissionDenied ? 'download-denied' : folder.handle ? 'download-copy' : 'download';
  editor.host_result(kind, true, filename);
}
async function saveSources(intoNewFolder) {
  if (folder.portable || !hasFolders) {
    downloadSources(false);
    return;
  }
  try {
    if (await saveFolder(intoNewFolder)) editor.host_result('save', true, '');
  } catch (error) {
    if (!['NotAllowedError', 'SecurityError', 'NoModificationAllowedError'].includes(error.name)) throw error;
    downloadSources(true);
  }
}
function compilerWorker() {
  let worker, nextId = 0;
  const pending = new Map();

  function start() {
    const current = new Worker(wasm.exportWorkerUrl, { type: 'module' });
    const stop = error => {
      if (current !== worker) return;
      worker = undefined;
      current.terminate();
      for (const request of pending.values()) request.reject(error);
      pending.clear();
    };
    current.onmessage = ({ data: { id, bytes, error, fatal } }) => {
      if (current !== worker) return;
      if (fatal) { stop(error); return; }
      const request = pending.get(id);
      if (!request) return;
      pending.delete(id);
      if (error !== undefined) request.reject(error);
      else request.resolve(bytes);
    };
    current.onerror = event => stop(event.message || 'The font compiler worker stopped');
    current.onmessageerror = () => stop('Could not read the font compiler response');
    return current;
  }

  return (operation, snapshot) => new Promise((resolve, reject) => {
    const current = worker ??= start();
    const id = nextId++;
    pending.set(id, { resolve, reject });
    try {
      current.postMessage({ id, operation, bindingsUrl: wasm.bindingsUrl, snapshot }, [snapshot.buffer]);
    } catch (error) {
      pending.delete(id);
      reject(error);
    }
  });
}
// Background QA must leave the editor's preview queue responsive.
const compilePreview = compilerWorker();
const compileOutput = compilerWorker();

async function downloadExport(name, snapshot) {
  const format = name.endsWith('.woff2') ? 'woff2' : 'ttf';
  const bytes = await compileOutput(format, snapshot);
  const url = URL.createObjectURL(new Blob([bytes], { type: `font/${format}` }));
  const link = document.createElement('a');
  link.download = name;
  link.href = url;
  try { link.click(); } finally { setTimeout(() => URL.revokeObjectURL(url), 60_000); }
}
async function hostRequest(request) {
  if (folder.busy) {
    if (request === 'save') folder.queuedSave = folder.generation;
    return;
  }
  folder.busy = true;
  const kind = request === 'open' ? 'open' : 'save';
  try {
    if (request === 'open') {
      await chooseFolder();
      editor.host_result('open', true, '');
    } else if (request === 'download') downloadSources(false);
    else await saveSources(request === 'save-as');
  } catch (error) {
    editor.host_result(kind, false, error?.name === 'AbortError' ? '' : String(error?.message ?? error));
  } finally {
    finishFolderRequest();
  }
}
function finishFolderRequest() {
  folder.busy = false;
  const queued = folder.queuedSave;
  folder.queuedSave = null;
  if (queued === folder.generation) void hostRequest('save');
  schedule();
}
canvas.addEventListener('dragover', e => e.preventDefault());
canvas.addEventListener('drop', async e => {
  e.preventDefault();
  const item = e.dataTransfer.items[0];
  if (!editor || !item?.getAsFileSystemHandle || folder.busy) return;
  folder.busy = true;
  try {
    if (JSON.parse(editor.state()).modified) throw new Error('Save the current font before opening another folder');
    const handle = await item.getAsFileSystemHandle();
    if (handle?.kind === 'directory') { await openFolder(handle); editor.host_result('open', true, ''); }
    else editor.host_result('open', false, 'drop a UFO folder, or a folder with a designspace');
  } catch (error) {
    editor.host_result('open', false, String(error?.message ?? error));
  } finally {
    finishFolderRequest();
  }
});
let previewTimer;
let imeActive = false;
function keyboardViewport() {
  const viewport = window.visualViewport;
  // At pinch zoom the user controls the viewport. During ordinary text entry, lay the
  // editor out above an overlay keyboard (iOS can shrink only the visual viewport).
  const unzoomed = viewport && Math.abs(viewport.scale - 1) < 0.01;
  const height = imeActive && unzoomed && viewport.height < document.documentElement.clientHeight
    ? `max(1px, calc(${viewport.height}px - var(--notice-bar-height)))` : '';
  if (canvas.style.height !== height) {
    canvas.style.height = height;
    if (surface) surface.style.height = height;
    resize();
  }
  if (imeActive && unzoomed) accessibility.revealField();
}
window.visualViewport?.addEventListener('resize', keyboardViewport);
function pollPreview() {
  if (!editor || stopped) return;
  if (deferIfReentering(pollPreview)) return;
  runWasm(() => editor.host_result('poll-preview', true, ''));
  schedule();
}
function feedback() {
  const state = JSON.parse(runWasm(() => editor.feedback()));
  if (state.previewWaiting && !previewTimer) {
    previewTimer = setTimeout(() => { previewTimer = undefined; pollPreview(); }, 250);
  }
  recovery.observe(state, folder.archiveDownload);
  canvas.style.cursor = state.cursor;
  if (state.request) hostRequest(state.request);
  if (state.clipboard != null && navigator.clipboard) {
    navigator.clipboard.writeText(state.clipboard).catch(() => {});
  }
  if (state.ime) {
    textInput.style.left = `${state.imePosition[0]}px`;
    const viewport = window.visualViewport;
    const bottom = viewport ? viewport.offsetTop + viewport.height : innerHeight;
    textInput.style.top = `${Math.max(viewport?.offsetTop || 0, Math.min(state.imePosition[1], bottom - textInput.offsetHeight))}px`;
  }
  const hadInput = document.activeElement === textInput;
  accessibility.feedback(state, composing);
  if (imeActive !== state.ime) {
    imeActive = state.ime;
    keyboardViewport();
  }
  if (!hadInput && document.activeElement === textInput) runWasm(() => editor.text(3, ''));
  return state;
}
async function selectPresenter(choices) {
  switching = true;
  try {
    surface?.remove();
    presenter?.free();
    presenter = surface = undefined;
    for (const choice of choices) {
      if (choice === 'cpu') {
        context ??= canvas.getContext('2d', { alpha: false });
        backend = 'cpu';
        break;
      }
      const candidate = document.createElement('canvas');
      candidate.className = 'gpu-surface';
      candidate.style.height = canvas.style.height;
      candidate.setAttribute('aria-hidden', 'true');
      candidate.width = canvas.width;
      candidate.height = canvas.height;
      try {
        if (!GpuPresenter) throw new Error('Build with ./web/build.sh --gpu to enable GPU presentation');
        presenter = await GpuPresenter.open(candidate, choice, ++surfaceId);
      } catch (error) {
        if (choices.length === 1) throw error;
        console.warn(choice + ' unavailable:', error);
        continue;
      }
      candidate.addEventListener('webglcontextlost', event => {
        event.preventDefault();
        // Never free the active presenter synchronously while `presenter.paint` may be on the stack.
        if (candidate === surface) queueMicrotask(() => recoverPresenter('WebGL context lost'));
      });
      canvas.after(candidate);
      surface = candidate;
      backend = choice;
      break;
    }
    repaint = true;
  } finally {
    switching = false;
  }
  schedule();
}
function recoverPresenter(reason) {
  if (switching || !presenter || stopped) return;
  if (deferIfReentering(() => recoverPresenter(reason))) return;
  console.warn(backend + ' fallback:', reason);
  selectPresenter(backend === 'webgpu' ? ['webgl2', 'cpu'] : ['cpu']).catch(fail);
}
window.addEventListener('runebender-device-lost', event => {
  if (backend === 'webgpu' && event.detail === surfaceId) recoverPresenter('WebGPU device lost');
});
function draw(now) {
  pending = false;
  if (stopped || switching || !editor) return;
  if (deferIfReentering(schedule)) return;
  try {
    flushMove();
    const state = feedback();
    const elapsed = lastTick ? now - lastTick : 16;
    lastTick = now;
    // A focused field requests ticks between caret blinks. Masonry requests a redraw
    // only when its appearance or accessibility tree changes.
    const start = performance.now();
    const animationDirty = state.animate && runWasm(() => editor.advance_animation(elapsed));
    if (repaint || state.dirty || animationDirty) {
      if (presenter) {
        try { runWasm(() => presenter.paint(editor, 0)); }
        catch (error) {
          if (measurements.frames === 0 && requested === backend) throw error;
          queueMicrotask(() => recoverPresenter(error));
          return;
        }
      } else {
        runWasm(() => editor.paint_cpu(context, 0));
      }
      repaint = false;
      measurements.frames++;
      measurements.renderMs.push(performance.now() - start);
      if (measurements.renderMs.length > 120) measurements.renderMs.shift();
    }
    const next = feedback();
    if (next.dirty || next.animate) schedule();
  } catch (error) { fail(error); }
}
function schedule() {
  if (editor && !pending && !stopped && !document.hidden) {
    pending = true;
    requestAnimationFrame(draw);
  }
}
function resize() {
  if (deferIfReentering(resize)) return;
  const rect = canvas.getBoundingClientRect();
  const nextScale = window.devicePixelRatio || 1;
  const width = Math.max(1, Math.round(rect.width * nextScale));
  const height = Math.max(1, Math.round(rect.height * nextScale));
  if (canvas.width === width && canvas.height === height && scale === nextScale) return;
  scale = nextScale;
  canvas.width = width;
  canvas.height = height;
  Object.assign(measurements, { width, height, scale });
  if (surface) { surface.width = width; surface.height = height; }
  if (editor) runWasm(() => editor.resize(width, height, scale));
  schedule();
}
function sample(e) {
  const rect = canvas.getBoundingClientRect();
  return { x: (e.clientX - rect.left) * canvas.width / rect.width,
    y: (e.clientY - rect.top) * canvas.height / rect.height,
    button: e.button, buttons: e.buttons, modifiers: mods(e) };
}
let activePointer;
const touches = new Map();
let pinching = false;
function flushMove() {
  if (move && editor && wasmDepth === 0) {
    const next = move;
    move = undefined;
    runWasm(() => editor.pointer(next, 'move', 0, scale));
  }
}
function cancelPointer() {
  move = undefined;
  if (activePointer) {
    const ptr = activePointer;
    activePointer = undefined;
    if (!deferIfReentering(() => { if (editor && !stopped) { runWasm(() => editor.pointer(ptr, 'cancel', 0, scale)); schedule(); } })) {
      runWasm(() => editor.pointer(ptr, 'cancel', 0, scale));
    }
  }
  lastDown.count = 0;
  schedule();
}
function touchPair() {
  if (touches.size !== 2) return null;
  const [a, b] = touches.values();
  return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, distance: Math.hypot(a.x - b.x, a.y - b.y) };
}
canvas.addEventListener('pointerdown', e => {
  if (!editor) return;
  e.preventDefault();
  const at = sample(e);
  canvas.setPointerCapture(e.pointerId);
  if (e.pointerType === 'touch') {
    touches.set(e.pointerId, at);
    if (touches.size > 1) {
      if (!pinching) cancelPointer();
      pinching = true;
      return;
    }
  }
  if (pinching || (activePointer && e.pointerId !== activePointer.pointerId)) return;
  flushMove();
  canvas.focus({ preventScroll: true });
  activePointer = e;
  const same = lastDown.type === e.pointerType && e.timeStamp - lastDown.time < 450
    && Math.hypot(at.x - lastDown.x, at.y - lastDown.y) < 6 * scale;
  const count = same ? lastDown.count % 3 + 1 : 1;
  lastDown = { type: e.pointerType, time: e.timeStamp, x: at.x, y: at.y, count };
  runWasm(() => editor.pointer(e, 'down', count, scale));
  schedule();
});
canvas.addEventListener('pointermove', e => {
  if (!editor) return;
  if (pinching) {
    if (!touches.has(e.pointerId)) return;
    const previous = touchPair();
    touches.set(e.pointerId, sample(e));
    const next = touchPair();
    if (previous?.distance > 0 && next?.distance > 0) {
      editor.pinch(next.x, next.y, next.distance / previous.distance - 1);
      schedule();
    }
    return;
  }
  if (activePointer && e.pointerId !== activePointer.pointerId) return;
  if (touches.has(e.pointerId)) touches.set(e.pointerId, sample(e));
  move = e;
  schedule();
});
canvas.addEventListener('pointerleave', e => {
  if (!editor || activePointer || pinching) return;
  move = undefined;
  editor.pointer(e, 'leave', 0, scale);
  schedule();
});
function endPointer(e) {
  if (!editor) return;
  touches.delete(e.pointerId);
  if (pinching) {
    if (!touches.size) pinching = false;
    return;
  }
  if (activePointer?.pointerId !== e.pointerId) return;
  if (e.type === 'pointerup') {
    flushMove();
    runWasm(() => editor.pointer(e, 'up', lastDown.count, scale));
    activePointer = undefined;
    schedule();
  } else {
    cancelPointer();
  }
}
for (const name of ['pointerup', 'pointercancel', 'lostpointercapture']) {
  canvas.addEventListener(name, endPointer);
}
canvas.addEventListener('contextmenu', e => e.preventDefault());
canvas.addEventListener('wheel', e => {
  if (!editor) return;
  e.preventDefault();
  flushMove();
  const unit = e.deltaMode === 1 ? 20 : e.deltaMode === 2 ? canvas.clientHeight : 1;
  // Wheel distances are logical browser pixels; pointer positions are physical.
  const at = sample(e);
  runWasm(() => editor.scroll(at.x, at.y, -e.deltaX * unit * scale, -e.deltaY * unit * scale, mods(e)));
  schedule();
}, { passive: false });
for (const target of [canvas, textInput, semantics]) for (const name of ['keydown', 'keyup']) target.addEventListener(name, e => {
  // The focused HTML text control lives inside its semantic widget.
  if (target === semantics && e.target === textInput) return;
  if (e.key === 'Tab' && (target !== textInput || accessibility.mirroredValue !== null)) return;
  if (target === semantics) {
    const plainActivation = (e.key === 'Enter' || e.key === ' ') && !mods(e);
    // A key pressed on the canvas must also reach the canvas on release after focus moves.
    if (e.target.dataset.click && plainActivation && !heldKeys.has(e.code)) {
      e.preventDefault();
      if (name === 'keydown' && !e.repeat) e.target.click();
      return;
    }
  }
  if (!editor || e.key === 'F5' || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'r')) return;
  // macOS text fields use Control-K to delete to the end of the line.
  if (useSuper && target === textInput && accessibility.mirroredValue !== null &&
      mods(e) === 2 && e.key.toLowerCase() === 'k') return;
  // Browser clipboard shortcuts must reach their trusted copy/cut/paste event.
  if ((e.ctrlKey || e.metaKey) && (e.key.toLowerCase() === 'v' ||
      (target === textInput && accessibility.mirroredValue !== null && ['c', 'x'].includes(e.key.toLowerCase())))) return;
  if (e.isComposing || composing || e.key === 'Process' || e.key === 'Dead') return;
  e.preventDefault();
  if (name === 'keydown') heldKeys.set(e.code, e.key); else heldKeys.delete(e.code);
  // Masonry targets Wasm, where TextArea expects Control for Select All.
  // Keep Meta for editor shortcuts outside a focused text field.
  const selectAll = useSuper && target === textInput && accessibility.mirroredValue !== null &&
    mods(e) === 8 && e.key.toLowerCase() === 'a';
  runWasm(() => editor.key(name === 'keydown', e.key, e.code, selectAll ? 2 : mods(e), e.repeat));
  schedule();
});
function blur() {
  if (!editor || stopped) return;
  if (deferIfReentering(blur)) return;
  flushMove();
  for (const [code, key] of heldKeys) runWasm(() => editor.key(false, key, code, 0, false));
  heldKeys.clear();
  cancelPointer();
  touches.clear();
  pinching = false;
  runWasm(() => editor.focus(false));
  schedule();
}
function ownsFocus(el) {
  return el === canvas || el === textInput || accessibility.contains(el);
}
for (const target of [canvas, semantics, textInput]) {
  target.addEventListener('focusout', e => {
    if (target === semantics && e.target === textInput) return;
    if (ownsFocus(e.relatedTarget)) return;
    // Replacing an active semantic node can temporarily move focus to the body.
    // Wait until the new tree has restored focus before deactivating the editor.
    queueMicrotask(() => { if (!ownsFocus(document.activeElement)) blur(); });
  });
  target.addEventListener('focusin', e => {
    if (target === semantics && e.target === textInput) return;
    if (!editor) return;
    if (deferIfReentering(() => { if (editor) { runWasm(() => editor.focus(true)); schedule(); } })) return;
    runWasm(() => editor.focus(true));
    schedule();
  });
}
textInput.addEventListener('select', () => { if (!composing) accessibility.selection(); });
let replacedByComposition, compositionEndValue;
textInput.addEventListener('compositionstart', () => {
  accessibility.selection();
  replacedByComposition = textInput.value.slice(textInput.selectionStart, textInput.selectionEnd);
  composing = true;
});
textInput.addEventListener('compositionupdate', e => { editor.text(1, e.data); schedule(); });
textInput.addEventListener('compositionend', e => {
  // Cancelling the candidate restores any selection which the first preedit replaced.
  editor.text(2, e.data || replacedByComposition || '');
  replacedByComposition = undefined;
  composing = false;
  // Some engines deliver a final input event after compositionend.
  compositionEndValue = textInput.value;
  if (accessibility.mirroredValue === null) textInput.value = '';
  schedule();
});
function pressKey(key) {
  editor.key(true, key, key, 0, false);
  editor.key(false, key, key, 0, false);
}
// Software keyboards, replacement suggestions and dictation can bypass keydown.
let valueBeforeInput;
textInput.addEventListener('beforeinput', e => {
  if (!editor || composing || e.isComposing) return;
  if (e.inputType === 'insertFromComposition') {
    if (e.cancelable) e.preventDefault();
    return;
  }
  compositionEndValue = undefined;
  valueBeforeInput = textInput.value;
  if (!e.cancelable) return;
  accessibility.selection();
  if (['insertText', 'insertReplacementText'].includes(e.inputType) && e.data != null) {
    editor.text(2, e.data);
  } else {
    const key = { deleteContentBackward: 'Backspace', deleteContentForward: 'Delete',
      insertLineBreak: 'Enter', insertParagraph: 'Enter' }[e.inputType];
    if (!key) return;
    pressKey(key);
  }
  e.preventDefault();
  valueBeforeInput = undefined;
  schedule();
});
textInput.addEventListener('input', e => {
  if (!editor || composing || e.isComposing || e.inputType === 'insertFromComposition') return;
  if (compositionEndValue !== undefined && textInput.value === compositionEndValue) {
    compositionEndValue = undefined;
    return;
  }
  const old = valueBeforeInput ?? accessibility.mirroredValue ?? '';
  const next = textInput.value;
  valueBeforeInput = undefined;
  if (old === next) return;
  // Recover the actual replacement range, including browser autocorrection outside the caret.
  // Compare code points so the replacement never splits a UTF-16 surrogate pair.
  const before = Array.from(old), after = Array.from(next);
  let start = 0, prefix = 0, end = before.length, stop = after.length;
  while (start < end && start < stop && before[start] === after[start]) {
    prefix += before[start++].length;
  }
  let suffix = 0;
  while (end > start && stop > start && before[end - 1] === after[stop - 1]) {
    suffix += before[--end].length;
    stop--;
  }
  accessibility.replaceRange(prefix, old.length - suffix);
  editor.text(2, after.slice(start, stop).join(''));
  if (accessibility.mirroredValue === null) textInput.value = '';
  schedule();
});
for (const kind of ['copy', 'cut']) textInput.addEventListener(kind, e => {
  if (!editor || !e.clipboardData || accessibility.mirroredValue === null) return;
  const { selectionStart, selectionEnd, value } = textInput;
  if (selectionStart === selectionEnd) return;
  e.clipboardData.setData('text/plain', value.slice(selectionStart, selectionEnd));
  e.preventDefault();
  if (kind === 'cut' && !textInput.readOnly) {
    accessibility.selection();
    pressKey('Backspace');
    schedule();
  }
});
for (const target of [canvas, textInput]) target.addEventListener('paste', e => {
  if (!editor || !e.clipboardData) return;
  e.preventDefault();
  if (target === textInput) accessibility.selection();
  editor.text(0, e.clipboardData.getData('text/plain'));
  schedule();
});
window.addEventListener('blur', blur);
window.addEventListener('resize', resize);
document.addEventListener('visibilitychange', () => {
  if (document.hidden) recovery.flush();
  else { lastTick = 0; resize(); schedule(); }
});
new ResizeObserver(resize).observe(canvas);
function watchResolution() {
  const query = matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
  query.addEventListener('change', () => { resize(); watchResolution(); }, { once: true });
}
watchResolution();
// Some hosts change devicePixelRatio without a resize or media-query event.
// This checks one number; it never repaints an unchanged or hidden canvas.
setInterval(() => {
  if (!document.hidden && (window.devicePixelRatio || 1) !== scale) resize();
}, 250);
try {
  await init();
  resize();
  if (!['cpu', 'auto', 'webgpu', 'webgl2'].includes(requested)) throw new Error('Unknown renderer: ' + requested);
  await selectPresenter(requested === 'auto' ? ['webgpu', 'webgl2', 'cpu'] : [requested]);
  editor = new BrowserEditor(canvas.width, canvas.height, scale, useSuper);
  // Expose the worker bridge right after constructing `BrowserEditor` so background previews
  // spawned during startup never race against `window.runebender` being undefined.
  window.runebender = {
    downloadExport,
    compilePreview: snapshot => compilePreview('preview', snapshot),
    previewFinished: pollPreview,
    checkGoogleFonts: snapshot => compileOutput('qa', snapshot),
    exportFinished: () => {
      if (!editor || stopped) return;
      if (deferIfReentering(() => window.runebender.exportFinished())) return;
      runWasm(() => editor.host_result('export-finished', true, ''));
      schedule();
    },
    state: () => JSON.parse(runWasm(() => editor.state())),
    metrics: () => ({ ...measurements, backend, renderMs: [...measurements.renderMs] }),
  };
  let recovered = false;
  try {
    recovered = await recovery.offer();
  } catch (error) {
    runWasm(() => editor.host_result('recovery', false, String(error?.message ?? error)));
    recovered = folder.portable;
  }
  // Reopen a remembered folder only when the user hasn't recovered an independent draft.
  const remembered = hasFolders && !recovered ? await handleStore.get() : null;
  if (remembered) {
    try {
      if (await remembered.queryPermission({ mode: 'read' }) === 'granted') await openFolder(remembered);
    } catch (error) { runWasm(() => editor.host_result('open', false, String(error?.message ?? error))); }
  }
  // Antigravity sidecar bridge: auto-load workspace font and publish live state snapshots.
  if (options.get('sidecar') === '1' && options.get('token')) {
    const sidecarToken = options.get('token');
    const authHeaders = { Authorization: `Bearer ${sidecarToken}` };
    try {
      const res = await fetch('/api/workspace', { headers: authHeaders });
      if (res.ok) {
        const ws = await res.json();
        if (ws.ok && Array.isArray(ws.files) && ws.files.length > 0) {
          const decoded = ws.files.map(([rel, b64]) => {
            const raw = atob(b64);
            const buf = new Uint8Array(raw.length);
            for (let i = 0; i < raw.length; i++) buf[i] = raw.charCodeAt(i);
            return [rel, buf];
          });
          const err = editor.open_bundle(null, bundle(decoded));
          if (!err) {
            Object.assign(folder, { name: ws.name || 'workspace', handle: null, portable: true });
          }
        }
      }
    } catch (sidecarError) { console.warn('sidecar workspace load skipped:', sidecarError); }
    let lastPublished = '';
    setInterval(() => {
      if (stopped || !editor) return;
      const snapshot = editor.state();
      if (snapshot === lastPublished) return;
      lastPublished = snapshot;
      fetch('/api/editor-state', {
        method: 'POST',
        headers: { ...authHeaders, 'Content-Type': 'application/json' },
        body: snapshot,
      }).catch(() => {});
    }, 600);
  }
  // Test hook insertion point for prepare.py --test-site.
  draw(performance.now());
  if (!stopped) {
    started = true;
    loading.hidden = true;
  }
  canvas.focus({ preventScroll: true });
} catch (error) { fail(error); }

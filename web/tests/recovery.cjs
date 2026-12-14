// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

const clickControl = require('./canvas-control.cjs');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');

const fixture = path.join(__dirname, '../../assets/font-sources/variable-fonts/HOIShapes');
const url = process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/';
const testUrl = process.env.RUNEBENDER_TEST_URL || 'http://127.0.0.1:4326/target/test-site/';
const boxPath = master => `HOIShapes-${master}.ufo/glyphs/box.glif`;

async function openBox(page) {
  await page.mouse.dblclick(425, 150, { delay: 100 });
  await page.waitForFunction(() => {
    const state = window.runebender.state();
    return state.mode === 'editor' && state.glyph === 'box';
  });
  return page.evaluate(() => window.runebender.state().points);
}

// Observe a committed checkpoint through a separate transaction, or check that all records were cleared.
async function checkpointAfter(revision) {
  const database = await new Promise((resolve, reject) => {
    const request = indexedDB.open('runebender-recovery');
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  try {
    const transaction = database.transaction(['labels', 'sources']);
    const read = request => new Promise((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    const sources = transaction.objectStore('sources');
    const [labels, keys, records] = await Promise.all([
      read(transaction.objectStore('labels').getAll()), read(sources.getAllKeys()), read(sources.getAll()),
    ]);
    if (revision === 'empty') return labels.length === 0 && keys.length === 0;
    const label = labels.find(label => label.name === 'HOIShapes' && label.revision > revision);
    if (!label) return null;
    const source = records[keys.indexOf(label.id)];
    if (!source?.base) return null;
    const digest = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)));
    let featureDraft;
    const edits = {};
    for (const [i, key] of keys.entries()) {
      if (!Array.isArray(key) || key[0] !== label.id) continue;
      if (key.length === 1) featureDraft = records[i].featureDraft;
      else {
        const [entry, bytes] = records[i];
        if (entry !== key[1]) throw new Error('Recovery overlay has inconsistent file names');
        edits[entry] = await digest(bytes);
      }
    }
    return { revision: label.revision, master: label.master, base: await digest(source.base), edits, featureDraft };
  } finally {
    database.close();
  }
}

// Inspect the independently downloaded source archive, including metadata and binary sidecars.
function checkRecoveredFiles(zip, outlines) {
  const points = JSON.parse(execFileSync('python3', ['-c', `
import json, pathlib, sys, zipfile, xml.etree.ElementTree as et
root = pathlib.Path(sys.argv[1])
edited = json.loads(sys.argv[3])
with zipfile.ZipFile(sys.argv[2]) as archive:
    actual = {i.filename for i in archive.infolist() if not i.is_dir()}
    originals = {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file() and p.name != '.DS_Store'}
    assert actual == originals, (actual - originals, originals - actual)
    changed = {p for p in actual if archive.read(p) != (root / p).read_bytes()}
    assert changed == set(edited), changed
    print(json.dumps({p: [[float(n.attrib['x']), float(n.attrib['y'])] for n in et.fromstring(archive.read(p)).iter('point')] for p in edited}))
`, fixture, zip, JSON.stringify(Object.keys(outlines))], { encoding: 'utf8' }));
  assert.deepEqual(points, outlines, 'the saved archive contains the recovered points for both masters');
}

// Create a real version-one database with the complete serialized font stored under the draft ID.
async function verifyLegacyRestore(browser) {
  const paths = fs.readdirSync(fixture, { recursive: true })
    .filter(file => fs.statSync(path.join(fixture, file)).isFile() && path.basename(file) !== '.DS_Store');
  const buffers = [];
  let offset = 0;
  const files = paths.map(file => {
    const bytes = fs.readFileSync(path.join(fixture, file));
    const entry = [file.split(path.sep).join('/'), offset, bytes.length];
    offset += bytes.length;
    buffers.push(bytes);
    return entry;
  });
  const manifest = Buffer.from(JSON.stringify({ files, prune: [] }));
  const length = Buffer.alloc(4);
  length.writeUInt32LE(manifest.length);
  const bytes = Buffer.concat([length, manifest, ...buffers]).toString('base64');
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  try {
    const page = await context.newPage();
    const bootstrap = new URL('recovery-test-bootstrap', testUrl).href;
    await page.route(bootstrap, route => route.fulfill({ contentType: 'text/html', body: '' }));
    await page.goto(bootstrap);
    await page.evaluate(async encoded => {
      const db = await new Promise((resolve, reject) => {
        const request = indexedDB.open('runebender-recovery', 1);
        request.onupgradeneeded = () => {
          request.result.createObjectStore('labels');
          request.result.createObjectStore('sources');
        };
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      const tx = db.transaction(['labels', 'sources'], 'readwrite');
      const id = 'legacy-draft';
      tx.objectStore('labels').put({ id, name: 'HOIShapes', revision: 41, master: 2, savedAt: Date.now(), lockProtected: true }, id);
      tx.objectStore('sources').put({ bytes: Uint8Array.from(atob(encoded), c => c.charCodeAt(0)), featureDraft: null }, id);
      await new Promise((resolve, reject) => {
        tx.oncomplete = resolve;
        tx.onabort = () => reject(tx.error);
      });
      db.close();
    }, bytes);
    await page.goto(testUrl);
    await page.getByRole('button', { name: 'Recover', exact: true }).click();
    await page.waitForFunction(() => window.runebender?.state().source === 'HOIShapes.designspace');
    assert.equal(await page.evaluate(() => window.runebender.state().modified), true);
    assert.deepEqual((await openBox(page))[0], [690, 280], 'legacy checkpoints retain the selected drawing master');
    const migrated = await waitForCheckpoint(page, -1);
    await page.mouse.click(650, 350);
    await page.keyboard.press('Control+a');
    await page.keyboard.press('ArrowRight');
    const next = await waitForCheckpoint(page, migrated.revision);
    assert.deepEqual(next.base, migrated.base, 'later edits reuse the restored legacy baseline');
    assert.deepEqual(Object.keys(next.edits), [boxPath('Bold')]);
    await page.evaluate(() => {
      if (!window.runebender.saveFiles()) throw new Error('could not prepare the source save');
      window.runebender.saved();
    });
    await page.waitForFunction(() => !window.runebender.state().modified);
    await page.waitForFunction(checkpointAfter, 'empty');
  } finally {
    await context.close();
  }
}

async function verifyRecoveryGovernance(browser) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  try {
    const page = await context.newPage();
    const bootstrap = new URL('recovery-test-bootstrap', url).href;
    await page.route(bootstrap, route => route.fulfill({ contentType: 'text/html', body: '' }));
    await page.goto(bootstrap);
    await page.evaluate(async () => {
      const db = await new Promise((resolve, reject) => {
        const request = indexedDB.open('runebender-recovery', 1);
        request.onupgradeneeded = () => {
          request.result.createObjectStore('labels');
          request.result.createObjectStore('sources');
        };
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
      const tx = db.transaction(['labels', 'sources'], 'readwrite');
      const now = Date.now();
      for (let i = 0; i < 11; i++) {
        const id = `fixture-${i}`;
        const savedAt = i < 10 ? now - i * 1000 : now - 8 * 24 * 60 * 60 * 1000;
        tx.objectStore('labels').put({ id, name: id, savedAt, lockProtected: true }, id);
        tx.objectStore('sources').put({ base: new Uint8Array([i]) }, id);
      }
      await new Promise((resolve, reject) => {
        tx.oncomplete = resolve;
        tx.onabort = () => reject(tx.error);
      });
      db.close();
    });

    const ephemeral = await context.newPage();
    await ephemeral.addInitScript(() => {
      window.indexedDBCalls = 0;
      indexedDB.open = () => { window.indexedDBCalls++; throw new Error('ephemeral session opened IndexedDB'); };
    });
    const privateUrl = new URL(url);
    privateUrl.searchParams.set('ephemeral', '1');
    await ephemeral.goto(privateUrl.href);
    await ephemeral.waitForFunction(() => window.runebender);
    assert.equal(await ephemeral.locator('#recovery').isVisible(), false);
    await ephemeral.mouse.dblclick(425, 150, { delay: 100 });
    await ephemeral.waitForFunction(() => window.runebender.state().mode === 'editor');
    await ephemeral.mouse.click(650, 350);
    await ephemeral.keyboard.press('Control+a');
    await ephemeral.keyboard.press('ArrowRight');
    await ephemeral.waitForFunction(() => window.runebender.state().modified);
    await ephemeral.waitForTimeout(1000);
    assert.equal(await ephemeral.evaluate(() => window.indexedDBCalls), 0);
    await ephemeral.close();

    await page.goto(url);
    const options = page.getByRole('group', { name: 'Local checkpoint' }).getByRole('radio');
    await options.first().waitFor({ state: 'attached' });
    assert.deepEqual(await options.evaluateAll(elements => elements.map(el => el.value)),
      Array.from({ length: 8 }, (_, i) => `fixture-${i}`), 'only the latest unexpired checkpoints are offered');
    assert.equal(await options.first().isChecked(), true, 'the most recent checkpoint is selected');
    await options.first().focus();
    await page.keyboard.press('ArrowDown');
    assert.equal(await options.nth(1).isChecked(), true, 'arrow keys select another checkpoint');
    page.once('dialog', dialog => dialog.accept());
    await page.getByRole('button', { name: 'Clear local recovery data', exact: true }).click();
    await page.waitForFunction(checkpointAfter, 'empty');
  } finally {
    await context.close();
  }
}

async function waitForCheckpoint(page, revision, featureDraft) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    const checkpoint = await page.evaluate(checkpointAfter, revision);
    if (checkpoint && (featureDraft === undefined || checkpoint.featureDraft === featureDraft)) return checkpoint;
    await page.waitForTimeout(150);
  }
  const last = await page.evaluate(checkpointAfter, -1);
  const note = await page.evaluate(() => window.runebender.state().note);
  throw new Error(`No complete checkpoint after revision ${revision}. Last revision ${last?.revision}, draft ${JSON.stringify(last?.featureDraft)}, editor note ${note}`);
}

(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.RUNEBENDER_CHROME });
  try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
    await context.addInitScript(() => { window.showDirectoryPicker = undefined; });
    const errors = [];
    context.on('page', page => page.on('pageerror', error => errors.push(error.message)));

    const original = await context.newPage();
    await original.goto(url);
    await original.waitForFunction(() => window.runebender);
    await original.locator('#app').focus();
    const [chooser] = await Promise.all([
      original.waitForEvent('filechooser'),
      original.keyboard.press('Control+o'),
    ]);
    await chooser.setFiles(fixture);
    await original.waitForFunction(() => window.runebender.state().source === 'HOIShapes.designspace');
    const before = await openBox(original);
    await original.mouse.click(650, 350);
    await original.keyboard.press('Control+a');
    await original.keyboard.press('ArrowRight');
    await original.waitForFunction(() => window.runebender.state().modified);
    const firstEdit = await original.evaluate(() => window.runebender.state().points);
    assert.notDeepEqual(firstEdit, before);
    const first = await waitForCheckpoint(original, -1);
    assert.deepEqual(first.edits, {}, 'the first checkpoint is self-contained');

    // Fail the metadata write after staging both the new label and GLIF in the real transaction.
    await original.evaluate(() => {
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (...args) {
        if (this.name === 'sources' && Array.isArray(args[1]) && args[1].length === 1) {
          IDBObjectStore.prototype.put = put;
          throw new DOMException('Test quota exhausted', 'QuotaExceededError');
        }
        return put.apply(this, args);
      };
    });
    await original.keyboard.press('ArrowRight');
    await original.waitForFunction(() => window.runebender.state().note.includes('Test quota exhausted'));
    const edited = await original.evaluate(() => window.runebender.state().points);
    assert.notDeepEqual(edited, firstEdit);
    assert.deepEqual(await original.evaluate(checkpointAfter, -1), first, 'a failed write preserves the previous label and bytes');
    // A visibility transition retries the outstanding checkpoint without another edit or Save.
    await original.evaluate(() => {
      Object.defineProperty(document, 'hidden', { value: true, configurable: true });
      try { document.dispatchEvent(new Event('visibilitychange')); } finally { delete document.hidden; }
    });
    const retry = await waitForCheckpoint(original, first.revision);
    assert.deepEqual(retry.base, first.base, 'an ordinary point edit retains the same complete baseline');
    assert.deepEqual(Object.keys(retry.edits), [boxPath('Regular')], 'only the edited GLIF is in the overlay');

    // Undo the last nudge after its GLIF was committed, then edit the same glyph in a second master.
    await original.keyboard.press('Control+z');
    const regular = await original.evaluate(() => window.runebender.state().points);
    assert.notDeepEqual(regular, edited);
    const undone = await waitForCheckpoint(original, retry.revision);
    assert.deepEqual(undone.base, first.base);
    assert.notDeepEqual(undone.edits[boxPath('Regular')], retry.edits[boxPath('Regular')]);
    await original.keyboard.press('Escape');
    await original.waitForFunction(() => window.runebender.state().mode === 'overview');
    await original.mouse.click(337, 16); // View → Next Master
    await original.mouse.click(429, 146);
    assert.deepEqual((await openBox(original))[0], [690, 280]);
    await original.mouse.click(650, 350);
    await original.keyboard.press('Control+a');
    await original.keyboard.press('ArrowUp');
    const bold = await original.evaluate(() => window.runebender.state().points);
    assert.notDeepEqual(bold[0], [690, 280]);
    const both = await waitForCheckpoint(original, undone.revision);
    assert.deepEqual(both.base, first.base);
    assert.deepEqual(Object.keys(both.edits).sort(), [boxPath('Bold'), boxPath('Regular')]);
    assert.deepEqual(both.edits[boxPath('Regular')], undone.edits[boxPath('Regular')]);

    // Supply a real directory handle through the drop event's DataTransferItem boundary.
    await original.evaluate(async () => {
      const directory = await navigator.storage.getDirectory();
      const event = new Event('drop', { bubbles: true, cancelable: true });
      Object.defineProperty(event, 'dataTransfer', {
        value: { items: [{ getAsFileSystemHandle: async () => directory }] },
      });
      document.querySelector('canvas').dispatchEvent(event);
    });
    await original.waitForFunction(() => window.runebender.state().note.includes('Save the current font'));
    assert.deepEqual(await original.evaluate(() => window.runebender.state().points), bold);

    const second = await context.newPage();
    await second.goto(url);
    await second.waitForFunction(() => window.runebender || document.querySelector('#recovery').open);
    assert.equal(await second.locator('#recovery').isVisible(), false, 'an active tab owns its own draft');
    await second.close();
    const lockless = await context.newPage();
    await lockless.addInitScript(() => Object.defineProperty(navigator, 'locks', { value: undefined }));
    await lockless.goto(url);
    const locklessDialog = lockless.locator('#recovery');
    await locklessDialog.waitFor({ state: 'visible' });
    assert.equal(await locklessDialog.getByRole('button', { name: 'Discard selected checkpoint' }).isDisabled(), true);
    await lockless.evaluate(() => document.querySelector('#recovery').close('discard'));
    await lockless.waitForFunction(() => window.runebender);
    assert.deepEqual(await original.evaluate(checkpointAfter, -1), both, 'a tab without locks cannot discard another tab’s checkpoint');
    await lockless.close();
    await original.close();

    const reopened = await context.newPage();
    await reopened.goto(url);
    const dialog = reopened.locator('#recovery');
    await dialog.waitFor({ state: 'visible' });
    assert.equal(await dialog.getByRole('radio', { name: /HOIShapes/ }).isChecked(), true,
      'the recovered session is the selected checkpoint');
    await dialog.getByRole('button', { name: 'Recover', exact: true }).click();
    await reopened.waitForFunction(() => window.runebender?.state().source === 'HOIShapes.designspace');
    const recovered = await reopened.evaluate(() => window.runebender.state());
    assert.equal(recovered.source, 'HOIShapes.designspace');
    assert.equal(recovered.modified, true, 'recovery keeps unsaved edits marked dirty');
    assert.deepEqual(await openBox(reopened), bold, 'the closed tab’s active master and unsaved outline were restored');
    const [download] = await Promise.all([
      reopened.waitForEvent('download'),
      reopened.keyboard.press('Control+s'),
    ]);
    assert.equal(download.suggestedFilename(), 'HOIShapes.zip');
    assert.equal(await download.failure(), null);
    checkRecoveredFiles(await download.path(), { [boxPath('Regular')]: regular, [boxPath('Bold')]: bold });

    // Add an unapplied feature draft to the recovered project while the Bold master is active.
    await reopened.keyboard.press('Escape');
    await reopened.waitForFunction(() => window.runebender.state().mode === 'overview');
    await clickControl(reopened, 'button', 'Features');
    await clickControl(reopened, 'textbox', 'OpenType Feature Code');
    await reopened.waitForFunction(() => document.activeElement.id === 'text-input');
    const draft = 'languagesystem DFLT dflt;';
    await reopened.keyboard.type(draft);
    await waitForCheckpoint(reopened, -1, draft);
    await reopened.close();

    const features = await context.newPage();
    // Keep Apply visible below the feature editor and both generator rows.
    await features.setViewportSize({ width: 1280, height: 1024 });
    await features.goto(url);
    await features.getByRole('button', { name: 'Recover', exact: true }).click();
    await features.waitForFunction(() => window.runebender?.state().source === 'HOIShapes.designspace');
    await features.locator('#app').focus();
    await features.keyboard.press('Control+s');
    await features.waitForFunction(() => window.runebender.state().note.includes('Apply or Revert feature edits'));
    const withDraft = await waitForCheckpoint(features, -1, draft);
    await clickControl(features, 'button', 'Features');
    await clickControl(features, 'button', 'Apply');
    const appliedCheckpoint = await waitForCheckpoint(features, withDraft.revision, null);
    assert.notDeepEqual(appliedCheckpoint.base, withDraft.base, 'applying features refreshes the complete baseline');
    assert.deepEqual(appliedCheckpoint.edits, {}, 'a full replacement clears overlays from the old baseline');
    await features.close();
    const afterApply = await context.newPage();
    await afterApply.goto(url);
    await afterApply.getByRole('button', { name: 'Recover', exact: true }).click();
    await afterApply.waitForFunction(() => window.runebender?.state().source === 'HOIShapes.designspace');
    await afterApply.locator('#app').focus();
    const [applied] = await Promise.all([afterApply.waitForEvent('download'), afterApply.keyboard.press('Control+s')]);
    const featureFiles = JSON.parse(execFileSync('python3', ['-c',
      'import json,sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); print(json.dumps({p:z.read(p).decode() for p in z.namelist() if p.endswith("/features.fea")}))',
      await applied.path()], { encoding: 'utf8' }));
    assert.deepEqual(featureFiles, { 'HOIShapes-Regular.ufo/features.fea': draft },
      'Apply writes the recovered shared text to the default source');
    assert.deepEqual(await openBox(afterApply), bold, 'the active drawing master is still Bold after recovery');
    assert.deepEqual(errors, []);
    await context.close();
    await verifyLegacyRestore(browser);
    await verifyRecoveryGovernance(browser);
    console.log('Recovery passed for repeated edits, undo, edits in two masters, feature drafts, transaction retry, unchanged source bytes, and legacy checkpoints.');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });

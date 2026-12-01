// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Replay the 31 ms baseline workload using the running editor, including its real IDB writes.
const assert = require('node:assert/strict');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const url = process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/';

async function instrument(fullOnly) {
  const loader = performance.getEntriesByType('resource').find(entry =>
    new URL(entry.name).pathname.endsWith('/runebender_browser.js'));
  const { BrowserEditor } = await import(loader.name);
  window.captures = [];
  for (const [method, kind] of [['recovery_bundle', 'full'], ['recovery_delta', 'delta']]) {
    const original = BrowserEditor.prototype[method];
    if (!original) continue;
    BrowserEditor.prototype[method] = function (...args) {
      if (kind === 'delta' && fullOnly) return undefined;
      const start = performance.now();
      const bytes = original.apply(this, args);
      const elapsedMs = performance.now() - start;
      if (bytes !== undefined) {
        window.captures.push({ kind, start, elapsedMs, bytes: bytes.byteLength, bundle: bytes });
      }
      return bytes;
    };
  }
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function (...args) {
    if (this.name === 'labels') {
      const capture = window.captures.at(-1);
      this.transaction.addEventListener('complete', () => {
        capture.commitMs = performance.now() - capture.start;
        const bytes = capture.bundle;
        const length = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
        const manifest = JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + length)));
        capture.files = manifest.files.length;
        delete capture.bundle;
      }, { once: true });
    }
    return put.apply(this, args);
  };
}

async function sample(browser, fullOnly) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  try {
    await page.goto(url);
    await page.waitForFunction(() => window.runebender);
    const state = () => page.evaluate(() => window.runebender.state());
    const font = await state();
    assert.equal(font.source, 'VirtuaGrotesk.designspace');
    assert.equal(font.glyph_count, 863);
    await page.evaluate(instrument, fullOnly);
    await page.mouse.dblclick(410, 150, { delay: 100 });
    await page.waitForFunction(() => window.runebender.state().glyph === 'exclam');
    await page.mouse.click(650, 350);
    await page.keyboard.press('Control+a');
    const selected = (await state()).selected_points;
    for (let i = 0; i < 6; i++) {
      const before = await state();
      await page.keyboard.press('ArrowRight');
      const after = await state();
      assert.notDeepEqual(after.points, before.points);
      assert.ok(after.modified);
      await page.waitForFunction(count =>
        window.captures.length === count && window.captures.at(-1).commitMs !== undefined, i + 1);
    }
    const [first, ...samples] = await page.evaluate(() =>
      window.captures.map(({ kind, elapsedMs, commitMs, bytes, files }) => ({ kind, elapsedMs, commitMs, bytes, files })));
    assert.equal(first.kind, 'full');
    assert.ok(first.files > 1000);
    for (const capture of samples) {
      assert.equal(capture.kind, fullOnly ? 'full' : 'delta');
      assert.equal(capture.files, fullOnly ? first.files : 1);
    }
    const times = samples.map(item => item.elapsedMs).sort((a, b) => a - b);
    return { mode: fullOnly ? 'full' : 'incremental', chrome: browser.version(),
      backend: await page.evaluate(() => window.runebender.metrics().backend),
      source: font.source, glyphs: font.glyph_count, selected, first, medianMs: times[2], samples };
  } finally {
    await page.close();
  }
}

(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.RUNEBENDER_CHROME });
  try {
    for (const fullOnly of [true, false]) console.log(JSON.stringify(await sample(browser, fullOnly)));
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });

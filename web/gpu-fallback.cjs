// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Compare compositor screenshots and exercise device loss with the editor still open.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { chromium, firefox, webkit } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const { createFamily, openFolder, openGlyph, verifySource } = require('./portable-source.cjs');

const base = process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/';
const proofDir = process.env.RUNEBENDER_PROOFS;
const state = page => page.evaluate(() => window.runebender.state());

async function newPage(browser) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await page.addInitScript(() => {
    window.showDirectoryPicker = async () => { throw new DOMException('Portable source test', 'NotAllowedError'); };
    if (window.GPUAdapter) {
      const request = GPUAdapter.prototype.requestDevice;
      GPUAdapter.prototype.requestDevice = async function (...args) {
        const device = await request.apply(this, args);
        window.testGpuDevice = device;
        window.testGpuAdapter = this.info?.description || this.info?.architecture;
        return device;
      };
    }
  });
  page.on('filechooser', () => {});
  return page;
}

async function painted(page, renderer, frames = 0) {
  await page.waitForFunction(([renderer, frames]) => {
    const m = window.runebender?.metrics();
    return document.querySelector('#error')?.textContent || (m?.backend === renderer && m.frames > frames);
  }, [renderer, frames]);
  assert.equal(await page.locator('#error').textContent(), '');
  // Wait until the submitted frame has reached the browser compositor.
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

async function capture(page, renderer, view) {
  await painted(page, renderer);
  const png = await page.screenshot();
  if (proofDir) fs.writeFileSync(path.join(proofDir, renderer + '-' + view + '.png'), png);
  return png.toString('base64');
}

async function compare(page, reference, image, region, checkHandles = false) {
  // Compare both whole-region color and local high-contrast edges. A blank grid or
  // missing outline must fail even when its background covers most of the region.
  const stats = await page.evaluate(async ({ reference, image, region }) => {
    async function pixels(base64) {
      const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
      const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
      const [x, y, width, height] = region;
      const ctx = new OffscreenCanvas(width, height).getContext('2d');
      ctx.drawImage(bitmap, -x, -y);
      bitmap.close();
      return ctx.getImageData(0, 0, width, height).data;
    }
    const [a, b] = await Promise.all([pixels(reference), pixels(image)]);
    const [, , width, height] = region;
    const diff = (a, b, i, j) => Math.max(Math.abs(a[i] - b[j]), Math.abs(a[i + 1] - b[j + 1]),
      Math.abs(a[i + 2] - b[j + 2]));
    let delta = 0, edges = 0, missed = 0, handles = 0, missedHandles = 0;
    for (let y = 1; y < height - 1; y++) for (let x = 1; x < width - 1; x++) {
      const i = 4 * (y * width + x);
      const distance = diff(a, b, i, i);
      delta += distance;
      // Blue on-curve nodes and purple control points stand out on the Gray canvas.
      if (a[i + 2] - Math.min(a[i], a[i + 1]) > 50) {
        handles++;
        if (distance > 36) missedHandles++;
      }
      if (Math.max(diff(a, a, i, i - 4), diff(a, a, i, i - width * 4)) < 28) continue;
      edges++;
      if (distance > 36) missed++;
    }
    return { mean: delta / ((width - 2) * (height - 2)), edges, missed: missed / edges, handles, missedHandles };
  }, { reference, image, region });
  assert.ok(stats.edges > 100 && stats.mean < 3 && stats.missed < 0.08,
    'visible geometry differs: ' + JSON.stringify({ region, ...stats }));
  if (checkHandles) assert.ok(stats.handles > 100 && stats.missedHandles < stats.handles * 0.05,
    'outline handles differ: ' + JSON.stringify(stats));
  return stats;
}

async function main() {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'runebender-gpu-'));
  if (proofDir) fs.mkdirSync(proofDir, { recursive: true });
  const family = path.join(scratch, 'Core Family');
  createFamily(family);
  const engine = { chromium, firefox, webkit }[process.env.RUNEBENDER_ENGINE || 'chromium'];
  assert.ok(engine, 'select chromium, firefox or webkit with RUNEBENDER_ENGINE');
  const browser = await engine.launch({ executablePath: engine === chromium ? process.env.RUNEBENDER_CHROME : undefined });
  try {
    const reference = {};
    for (const backend of ['cpu', 'webgl2', 'webgpu']) {
      const page = await newPage(browser);
      const errors = [];
      page.on('pageerror', e => errors.push(e.message));
      page.on('console', m => { if (m.type() === 'error') errors.push(m.text()); });
      const url = new URL(base);
      url.searchParams.set('renderer', backend);
      await openFolder(page, family, url.href);
      const grid = await capture(page, backend, 'grid');
      const original = await openGlyph(page, 530);
      assert.equal(original.glyph, 'zero');
      const outline = await capture(page, backend, 'outline');
      if (backend === 'cpu') {
        Object.assign(reference, { grid, outline, original });
      } else {
        assert.deepEqual(original, reference.original);
        const gridStats = await compare(page, reference.grid, grid, [268, 52, 744, 694]);
        const outlineStats = await compare(page, reference.outline, outline, [510, 135, 260, 320], true);
        console.log(backend, original.glyph, { grid: gridStats, outline: outlineStats });
      }
      if (backend === 'webgpu') {
        // Drag the top on-curve node of the outer contour in the Gray, DPR 1 fixture.
        await page.mouse.move(640, 188);
        await page.mouse.down();
        await page.mouse.move(664, 170, { steps: 6 });
        await page.mouse.up();
        const edited = await state(page);
        assert.ok(edited.modified);
        assert.notDeepEqual(edited.points, original.points);
        const frames = () => page.evaluate(() => window.runebender.metrics().frames);
        const gpuEdit = await capture(page, 'webgpu', 'edited');
        const gpuFrames = await frames();
        console.log('WebGPU device:', await page.evaluate(() => window.testGpuAdapter));
        await page.evaluate(() => window.testGpuDevice.destroy());
        await painted(page, 'webgl2', gpuFrames);
        const glEdit = await capture(page, 'webgl2', 'recovered');
        await compare(page, gpuEdit, glEdit, [510, 135, 260, 320]);
        const recovered = await state(page);
        for (const key of ['source', 'glyph', 'points', 'selected_points', 'modified']) {
          assert.deepEqual(recovered[key], edited[key], key + ' survives the presenter switch');
        }
        await page.keyboard.press('Control+z');
        assert.deepEqual((await state(page)).points, original.points);
        await page.keyboard.press('Control+Shift+z');
        assert.deepEqual((await state(page)).points, edited.points);
        const [download] = await Promise.all([page.waitForEvent('download'), page.keyboard.press('Control+s')]);
        const zip = path.join(scratch, 'saved.zip');
        await download.saveAs(zip);
        const saved = path.join(scratch, 'saved');
        execFileSync('python3', ['-m', 'zipfile', '-e', zip, saved]);
        const preserved = verifySource(family, saved, original.glyph);
        const reopened = await newPage(browser);
        await openFolder(reopened, saved, base);
        assert.deepEqual(await openGlyph(reopened, 530), { glyph: original.glyph, points: edited.points });
        await reopened.close();
        const glFrames = await frames();
        await page.evaluate(() => document.querySelector('.gpu-surface').getContext('webgl2')
          .getExtension('WEBGL_lose_context').loseContext());
        await painted(page, 'cpu', glFrames);
        assert.deepEqual((await state(page)).points, edited.points);
        await page.keyboard.press('Control+z');
        assert.deepEqual((await state(page)).points, original.points);
        console.log('Recovered from WebGPU and WebGL2 loss, undid and redid the edit, reopened the ZIP with',
          preserved, 'unchanged source files');
      }
      assert.deepEqual(errors, []);
      await page.close();
    }
    for (const expected of ['webgl2', 'cpu']) {
      const page = await newPage(browser);
      await page.addInitScript(disableGL => {
        GPU.prototype.requestAdapter = async () => null;
        if (disableGL) {
          const getContext = HTMLCanvasElement.prototype.getContext;
          HTMLCanvasElement.prototype.getContext = function (type, ...args) {
            return type === 'webgl2' ? null : getContext.call(this, type, ...args);
          };
        }
      }, expected === 'cpu');
      const url = new URL(base);
      url.searchParams.set('renderer', 'auto');
      await page.goto(url.href);
      await painted(page, expected);
      await page.close();
    }
    console.log('Automatic startup recovered from unavailable WebGPU and WebGL2 adapters');
  } finally {
    await browser.close();
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });

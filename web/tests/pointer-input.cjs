// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Exercise the browser's own pointer events, capture and cancellation through CDP.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const { withPixels } = require('./capture-pixels.cjs');
const { createFamily, openFolder, openGlyph } = require('./portable-source.cjs');

async function main() {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'runebender-input-'));
  const family = path.join(scratch, 'Core Family');
  const browser = await chromium.launch({ executablePath: process.env.RUNEBENDER_CHROME });
  try {
    createFamily(family);
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, hasTouch: true });
    await page.addInitScript(() => {
      window.showDirectoryPicker = async () => { throw new DOMException('Portable test', 'NotAllowedError'); };
    });
    page.on('filechooser', () => {});
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await openFolder(page, family);
    const original = await openGlyph(page, 530);
    assert.equal(original.glyph, 'zero');
    const input = await page.context().newCDPSession(page);
    const state = () => page.evaluate(() => window.runebender.state());
    const touch = async (type, touchPoints) => {
      await input.send('Input.dispatchTouchEvent', { type, touchPoints });
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    };
    const point = { x: 640, y: 188, id: 1 };
    const moved = { ...point, x: 660, y: 170 };
    const second = { x: 750, y: 320, id: 2 };
    const handleWidth = () => withPixels(page, ctx => {
      const { data, width } = ctx.getImageData(300, 60, 690, 470);
      let left = width, right = -1;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 2] - Math.min(data[i], data[i + 1]) < 55) continue;
        const x = (i / 4) % width;
        left = Math.min(left, x);
        right = Math.max(right, x);
      }
      return right - left;
    });
    const pen = (type, x, y, buttons) => input.send('Input.dispatchMouseEvent', {
      type, x, y, buttons, button: 'left', pointerType: 'pen', force: buttons ? 0.7 : 0,
      tiltX: 15, tiltY: -10, clickCount: 1,
    });
    await pen('mousePressed', point.x, point.y, 1);
    await pen('mouseMoved', moved.x, moved.y, 1);
    await pen('mouseReleased', moved.x, moved.y, 0);
    assert.notDeepEqual((await state()).points, original.points, 'a pen can drag the on-curve node');
    await page.keyboard.press('Control+z');
    assert.deepEqual((await state()).points, original.points);
    await touch('touchStart', [point]);
    await touch('touchMove', [moved]);
    await touch('touchEnd', []);
    assert.notDeepEqual((await state()).points, original.points, 'one finger can edit a Bézier node');
    await page.keyboard.press('Control+z');
    assert.deepEqual((await state()).points, original.points);
    await touch('touchStart', [point]);
    await touch('touchMove', [moved]);
    await touch('touchCancel', []);
    assert.deepEqual((await state()).points, original.points, 'OS cancellation discards the outline drag');

    const width = await handleWidth();
    assert.ok(width > 100, 'the on-curve nodes and handles are visible');
    await touch('touchStart', [point]);
    await touch('touchMove', [moved]);
    await touch('touchStart', [moved, second]);
    await touch('touchMove', [moved, { ...second, x: 820, y: 360 }]);
    await touch('touchEnd', []);
    assert.deepEqual((await state()).points, original.points, 'adding a finger cancels the edit');
    assert.ok(await handleWidth() > width * 1.1, 'spreading two fingers magnifies the painted outline');
    assert.deepEqual(errors, []);
    console.log('Browser pen edit, touch cancellation and two-finger pinch passed');
  } finally {
    await browser.close();
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });

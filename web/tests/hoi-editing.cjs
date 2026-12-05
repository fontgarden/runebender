// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Real browser input, with only the folder picker replaced by the package hook.
// Control and canvas bounds come from the shared Gray widget tree.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const root = path.join(__dirname, '../../assets/font-sources/variable-fonts/HOIShapes');
function readFiles(directory, files = []) {
  for (const entry of fs.readdirSync(directory).sort()) {
    const full = path.join(directory, entry);
    if (fs.statSync(full).isDirectory()) readFiles(full, files);
    else if (!/\.(md|png)$/.test(entry)) files.push([
      path.relative(root, full).split(path.sep).join('/'), [...fs.readFileSync(full)],
    ]);
  }
  return files;
}

(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.RUNEBENDER_CHROME });
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(process.env.RUNEBENDER_TEST_URL || 'http://127.0.0.1:4326/target/test-site/');
    await page.waitForFunction(() => window.runebender);
    const files = readFiles(root);
    const state = () => page.evaluate(() => window.runebender.state());
    const pause = () => page.waitForTimeout(150);
    const controls = page.locator('#semantics');
    async function clickBounds(control, fraction = 0.5) {
      const box = await control.boundingBox();
      assert.ok(box, `the control has a canvas hit area: ${control}`);
      await page.mouse.click(box.x + box.width * fraction, box.y + box.height / 2);
    }
    const clickControl = label => clickBounds(controls.getByRole('button', { name: label, exact: true }));
    const scrub = () => clickBounds(
      controls.getByRole('slider').and(controls.locator('[aria-valuemin="0"][aria-valuemax="100"]')), 0.85,
    );
    async function open(bundle) {
      assert.equal(await page.evaluate(files => window.runebender.openFiles(
        null, files.map(([name, bytes]) => [name, new Uint8Array(bytes)])), bundle), '');
      await pause();
      const cell = controls.getByRole('gridcell', { name: 'box', exact: true });
      const bounds = await cell.boundingBox();
      assert.ok(bounds, 'the box glyph is visible in the grid');
      await page.mouse.dblclick(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2, { delay: 100 });
      await pause();
      assert.equal((await state()).glyph, 'box');
      await page.keyboard.press('i');
      await pause();
      assert.equal((await state()).tool, 'Interpolation');
    }
    await open(files);
    const original = await state();
    assert.equal(original.interpolation.interval, 1);
    const canvas = controls.locator('[aria-description="Glyph editor: box"]');
    const box = await canvas.boundingBox();
    assert.ok(box, 'the glyph canvas has screen bounds');
    // These are the known unbent Regular/Bold box bounds in the HOI Shapes fixture.
    const zoom = Math.min((box.width - 64) / 440, (box.height - 64) / 140);
    const point = (x, y) => [
      box.x + box.width / 2 + (x - 610) * zoom,
      box.y + box.height / 2 - (y - 350) * zoom,
    ];
    const lower = point(455, 280);
    const upper = point(455, 420);
    await page.mouse.move(...lower);
    await page.mouse.down();
    await page.mouse.move(lower[0], lower[1] - 57, { steps: 8 });
    assert.deepEqual((await state()).interpolation.records, [], 'pointer draft is not committed');
    assert.deepEqual((await state()).points, original.points, 'masters stay fixed while dragging');
    await page.mouse.up();
    await pause();
    const bent = (await state()).interpolation.records;
    assert.equal(bent.length, 1, 'the selected path was bent');
    await page.keyboard.press('Meta+z');
    await pause();
    assert.deepEqual((await state()).interpolation.records, [], 'one Undo removes the whole drag');
    await page.keyboard.press('Meta+Shift+z');
    await pause();
    assert.deepEqual((await state()).interpolation.records, bent, 'Redo restores the curve');

    const control = point(...bent[0].controls[0]);
    await page.mouse.move(...control); await page.mouse.down();
    await page.mouse.move(control[0] + 25, control[1] - 20, { steps: 4 });
    await page.keyboard.press('Escape'); await page.mouse.up();
    await pause();
    assert.deepEqual((await state()).interpolation.records, bent, 'Escape discards the control drag');
    await page.mouse.move(...control); await page.mouse.down();
    await page.mouse.move(control[0] + 20, control[1] - 10, { steps: 4 });
    await page.mouse.up(); await pause();
    const editedControl = (await state()).interpolation.records[0];
    assert.notDeepEqual(editedControl.controls[0], bent[0].controls[0], 'the picked cubic control moves');
    assert.deepEqual(editedControl.controls[1], bent[0].controls[1], 'the other cubic control stays fixed');
    await page.keyboard.press('Meta+z'); await pause();
    assert.deepEqual((await state()).interpolation.records, bent);
    await page.keyboard.down('Shift'); await page.mouse.click(...upper); await page.keyboard.up('Shift');
    await pause();
    assert.equal((await state()).interpolation.selected.length, 2, 'Shift adds a path');
    await page.keyboard.down('Shift'); await page.mouse.click(...upper); await page.keyboard.up('Shift');
    await pause();
    assert.equal((await state()).interpolation.selected.length, 1, 'Shift removes a selected path');


    await clickControl('Ease In');
    await pause();
    assert.equal((await state()).interpolation.records[0].easing, 'ease-in');
    await scrub();
    await pause();
    assert.ok((await state()).interpolation.progress > 0.5);
    // Hold completed worker responses while the normal UI changes the document.
    await page.evaluate(() => {
      const compile = window.runebender.compilePreview;
      window.previewReplies = [];
      window.holdPreviewReplies = true;
      window.runebender.compilePreview = async snapshot => {
        const hold = window.holdPreviewReplies;
        const bytes = await compile(snapshot);
        if (!hold) return bytes;
        return new Promise(resolve => window.previewReplies.push(() => resolve(bytes)));
      };
    });
    const waitForReply = count => page.waitForFunction(n => window.previewReplies.length === n, count);
    const release = index => page.evaluate(i => window.previewReplies[i](), index);
    await clickControl('Compare Export');
    await waitForReply(1);
    await page.keyboard.press('Meta+z');
    await page.keyboard.press('Meta+Shift+z');
    await page.waitForTimeout(300);
    assert.equal(await page.evaluate(() => window.previewReplies.length), 1);
    await release(0);
    await waitForReply(2);
    assert.match((await state()).interpolation.comparison, /Compiling/, 'the stale revision cannot publish');
    await release(1);
    await page.waitForFunction(() => window.runebender.state().interpolation.comparison === 'Export overlay ready');
    await page.evaluate(() => { window.holdPreviewReplies = false; });
    await clickControl('Select All Paths');
    await pause();
    assert.equal((await state()).interpolation.selected.length, 4);
    await page.mouse.click(...upper); // Refocus an already-selected path.
    await page.keyboard.press('ArrowUp');
    await pause();
    const authored = (await state()).interpolation.records;
    assert.equal(authored.length, 4, 'nudge applies to the selected group');
    assert.deepEqual((await state()).points, original.points);
    if (process.env.RUNEBENDER_HOI_PROOF_DIR) {
      fs.mkdirSync(process.env.RUNEBENDER_HOI_PROOF_DIR, { recursive: true });
      await page.mouse.move(1278, 798);
      await page.waitForTimeout(1100);
      await page.screenshot({ path: path.join(process.env.RUNEBENDER_HOI_PROOF_DIR, 'editor.png') });
    }
    // Clean preview uses the same coordinates and cannot edit hidden paths.
    const selected = (await state()).interpolation.selected;
    await clickControl('Preview');
    await pause();
    assert.equal((await state()).interpolation.preview_only, true);
    await scrub();
    await page.mouse.move(...upper); await page.mouse.down();
    await page.mouse.move(upper[0] + 20, upper[1] - 23, { steps: 4 }); await page.mouse.up();
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('Backspace');
    await pause();
    assert.deepEqual((await state()).interpolation.records, authored);
    assert.deepEqual((await state()).interpolation.selected, selected);
    assert.deepEqual((await state()).points, original.points);
    await clickControl('Edit Paths');
    await pause();
    assert.equal((await state()).interpolation.preview_only, false);
    assert.deepEqual((await state()).interpolation.selected, selected);
    await clickControl('Reset Selected');
    await pause();
    assert.deepEqual((await state()).interpolation.records, []);
    await page.keyboard.press('Meta+z');
    await pause();
    assert.deepEqual((await state()).interpolation.records, authored);
    await clickControl('Light to Regular');
    await pause();
    assert.equal((await state()).interpolation.interval, 0);
    assert.deepEqual((await state()).interpolation.selected, []);
    await clickControl('Select All Paths');
    await clickControl('Ease Out');
    await pause();
    assert.equal((await state()).interpolation.records.length, 8);
    assert.deepEqual((await state()).interpolation.records.slice(0, 4), authored);
    await page.keyboard.press('Meta+z');
    await pause();
    assert.deepEqual((await state()).interpolation.records, authored);
    const saved = await page.evaluate(() => window.runebender.saveFiles().files
      .map(([name, bytes]) => [name, Array.from(bytes)]));
    const written = new Map(saved);
    for (const [name, bytes] of files.filter(([name]) => name.endsWith('.glif'))) {
      assert.deepEqual(written.get(name), bytes, `source bytes unchanged: ${name}`);
    }
    const merged = new Map([...files, ...saved]);
    await open([...merged]);
    assert.deepEqual((await state()).interpolation.records, authored, 'saved trajectories reopen');
    assert.deepEqual((await state()).points, original.points);
    // A newly opened document can already have a compiled font from another view.
    // Start each held job with a real edit after its initial overlay is ready.
    async function editAndHoldPreview(count, easing) {
      await clickControl('Compare Export');
      await page.waitForFunction(() => window.runebender.state().interpolation.comparison === 'Export overlay ready');
      await page.evaluate(() => { window.holdPreviewReplies = true; });
      await clickControl('Select All Paths');
      await clickControl(easing);
      await waitForReply(count);
      await page.evaluate(() => { window.holdPreviewReplies = false; });
    }
    await editAndHoldPreview(3, 'Ease Out');
    const reference = [...fs.readFileSync(path.join(__dirname, '../../assets/fonts/VirtuaGrotesk-Regular.ttf'))];
    const samples = label => [...Buffer.from(`defaults = false\n[sample.package]\nlabel = "${label}"\ntext = "AAA"\n`)];
    await open([...files,
      ['sources/proof-samples.toml', samples('Project specimen')],
      ['proof-samples.toml', samples('Secondary specimen')],
      ['reference-fonts/subfolder/Virtua.TTF', reference],
      ['reference-fonts/duplicate.otf', reference],
      ['reference-fonts/invalid.otf', [0]],
      ['reference-fonts/.hidden/ignore.otf', [0]],
    ]);
    await editAndHoldPreview(4, 'Ease In');
    await release(2);
    await pause();
    assert.match((await state()).interpolation.comparison, /Compiling/, 'replaced document cannot supply this preview');
    await release(3);
    await page.waitForFunction(() => window.runebender.state().interpolation.comparison === 'Export overlay ready');
    // Opening Proof pins a separate Before specimen while Working keeps its cached font.
    await page.evaluate(() => { window.holdPreviewReplies = true; });
    await clickControl('Proof view');
    await waitForReply(5);
    await clickControl('Waterfall');
    await controls.getByText('Compiling this revision…', { exact: true }).waitFor({state: 'attached'});
    await release(4);
    await controls.getByText('Compiling this revision…', { exact: true }).waitFor({state: 'detached'});
    assert.equal(await controls.getByText('Before', { exact: true }).count(), 1);
    assert.equal(await controls.getByText('Working', { exact: true }).count(), 1);
    assert.equal(await controls.getByText(/Cannot compile/).count(), 0);
    assert.equal(await controls.getByText('Project specimen', { exact: true }).count(), 1);
    assert.equal(await controls.getByText('Secondary specimen', { exact: true }).count(), 0);
    assert.equal(await controls.getByText(/invalid\.otf:/).count(), 1);
    assert.equal(await controls.getByText(/ignore\.otf:/).count(), 0);
    const referenceCaption = controls.getByText('Virtua Grotesk', { exact: true });
    assert.equal(await referenceCaption.count(), 1, 'matching reference file content is deduplicated');
    await clickControl('References');
    await referenceCaption.waitFor({ state: 'detached' });
    await clickControl('References');
    await referenceCaption.waitFor({ state: 'attached' });
    assert.deepEqual(errors, []);
    console.log('HOI browser editing passed: drag, control cancel, easing, scrub, export overlay, group nudge, read-only preview, reset, interval scope, undo/redo, save/reopen, stale revision and replaced-document workers, pinned reading proof with project-local references and samples; all 18 GLIFs unchanged.');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exit(1); });

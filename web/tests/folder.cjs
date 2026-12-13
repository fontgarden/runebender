// Fonts on disk through the browser host: open a folder's files, edit, and save them back.
// The test hooks stand in for the File System Access folder picker.
const assert = require('node:assert/strict');
const { withPixels } = require('./capture-pixels.cjs');
const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const fonts = process.env.RUNEBENDER_TEST_FONTS || path.join(__dirname, '../../../virtua-grotesk/sources');
function readTree(root, directory, out) {
  for (const name of fs.readdirSync(directory).sort()) {
    if (name.startsWith('.')) continue;
    const full = path.join(directory, name);
    if (fs.statSync(full).isDirectory()) readTree(root, full, out);
    else out.push([path.relative(root, full).split(path.sep).join('/'), [...fs.readFileSync(full)]]);
  }
}
// Open the first grid cell, type the mixed-script proof and select the joined glyph and marks.
// The fixture hit positions are measured relative to the Glyph editor canvas.
async function checkOpeningProof(page) {
  await page.mouse.dblclick(362, 105, { delay: 100 });
  await page.waitForFunction(() => window.runebender.state().mode === 'editor');
  const text = await page.getByRole('button', { name: 'Text', exact: true }).boundingBox();
  await page.mouse.click(text.x + text.width / 2, text.y + text.height / 2);
  const canvas = await page.locator('#semantics [aria-description^="Glyph editor:"]').boundingBox();
  assert.ok(canvas, 'the Glyph editor canvas has bounds');
  const clickInk = (x, y) => page.mouse.click(
    canvas.x + canvas.width * x, canvas.y + canvas.height * y,
  );
  await clickInk(0.39, 0.62);
  await page.waitForFunction(() => document.activeElement?.id === 'text-input');
  await page.keyboard.insertText('A بَبِ A');
  for (const [x, y, glyph] of [
    [0.645, 0.345, 'fatha-ar'], [0.48, 0.515, 'beh-ar.fina'], [0.5, 0.672, 'kasra-ar'],
  ]) {
    await clickInk(x, y);
    await page.waitForFunction(expected => window.runebender.state().glyph === expected, glyph);
  }
  const weight = page.getByRole('group', { name: 'Weight', exact: true }).getByRole('slider');
  if (!await weight.count()) {
    const axes = await page.getByRole('button', { name: 'Axes', exact: true }).boundingBox();
    await page.mouse.click(axes.x + axes.width / 2, axes.y + axes.height / 2);
  }
  assert.equal(await weight.getAttribute('aria-valuenow'), '400', 'Regular opens at Weight 400');
  const track = await weight.boundingBox();
  await page.mouse.click(track.x + track.width / 2, track.y + track.height / 2);
  await page.getByRole('group', { name: 'Weight', exact: true })
    .and(page.locator('[aria-description="Between masters"]')).waitFor({ state: 'attached' });
  assert.equal(Math.round(Number(await weight.getAttribute('aria-valuenow'))), 550);
  await weight.focus();
  await page.keyboard.press('End');
  await weight.and(page.locator('[aria-valuenow="700"]')).waitFor({ state: 'attached' });
  await page.keyboard.press('Home');
  await weight.and(page.locator('[aria-valuenow="400"]')).waitFor({ state: 'attached' });
}

async function checkDemoCopy(page) {
  await page.locator('#app').focus();
  const [download] = await Promise.all([
    page.waitForEvent('download'), page.keyboard.press('Control+Shift+s'),
  ]);
  const demo = path.join(__dirname, '../../assets/font-sources/variable-fonts/VirtuaGrotesk');
  execFileSync('python3', ['-c', `
import pathlib, sys, zipfile
source = pathlib.Path(sys.argv[2])
files = {p.relative_to(source).as_posix(): p for p in source.rglob('*')
         if p.is_file() and not any(part.startswith('.') for part in p.relative_to(source).parts)}
with zipfile.ZipFile(sys.argv[1]) as archive:
    assert set(archive.namelist()) == set(files), 'the demo copy has a different source inventory'
    for name, original in files.items():
        assert archive.read(name) == original.read_bytes(), name
`, await download.path(), demo]);
}

(async () => {
  const files = [];
  for (const name of fs.readdirSync(fonts)) {
    const full = path.join(fonts, name);
    if (name.endsWith('.designspace')) files.push([name, [...fs.readFileSync(full)]]);
    else if (name.toLowerCase().endsWith('.ufo')) readTree(fonts, full, files);
  }
  assert.ok(files.some(([name]) => name.endsWith('.designspace')), `a designspace in ${fonts}`);
  const browser = await chromium.launch({ headless: true, executablePath: process.env.RUNEBENDER_CHROME });
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    await page.addInitScript(() => { window.showDirectoryPicker = undefined; });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(process.env.RUNEBENDER_TEST_URL || 'http://127.0.0.1:4326/target/test-site/');
    await page.waitForFunction(() => window.runebender);
    const state = () => page.evaluate(() => window.runebender.state());
    assert.equal((await state()).source, 'VirtuaGrotesk.designspace', 'the full variable demo opens first');
    await checkDemoCopy(page);
    await checkOpeningProof(page);
    const error = await page.evaluate(files => window.runebender.openFiles(null, files.map(([p, b]) => [p, new Uint8Array(b)])), files);
    assert.equal(error, '', 'the folder opens');
    let opened = await state();
    assert.equal(opened.source, 'VirtuaGrotesk.designspace', 'the designspace is the document');
    assert.ok(opened.glyph_count > 800, `glyphs loaded: ${opened.glyph_count}`);
    assert.equal(opened.modified, false);
    await page.waitForTimeout(300);
    // Edit: open the first glyph cell, find a painted point marker, drag it.
    await page.mouse.dblclick(410, 150, { delay: 100 });
    await page.waitForTimeout(300);
    assert.equal((await state()).mode, 'editor', 'a glyph is open');
    const marker = await withPixels(page, ctx => {
      const s = devicePixelRatio;
      const x = Math.round(450 * s), y = Math.round(70 * s), w = Math.round(500 * s), h = Math.round(460 * s);
      const data = ctx.getImageData(x, y, w, h).data;
      for (let py = 0; py < h; py++) for (let px = 0; px < w; px++) {
        const i = (py * w + px) * 4, [r, g, b] = data.subarray(i, i + 3);
        if (g > r * 1.25 && g > b * 1.15 && g > 80) return [(x + px + 1) / s, (y + py + 1) / s];
      }
      return null;
    });
    assert.ok(marker, 'an outline point marker is painted');
    // The UI remains editable while the page writes the encoded snapshot.
    await page.evaluate(() => { window.runebender.saveFiles(); });
    const before = (await state()).points;
    await page.mouse.move(...marker); await page.mouse.down();
    await page.mouse.move(marker[0] + 24, marker[1] - 16, { steps: 12 }); await page.mouse.up();
    await page.waitForTimeout(200);
    const edited = await state();
    assert.notDeepEqual(edited.points, before, 'the drag moves a point');
    assert.equal(edited.modified, true, 'the edit marks the document modified');
    await page.evaluate(() => window.runebender.saved());
    const duringSave = await state();
    assert.equal(duringSave.modified, true, 'a completed older snapshot leaves the later edit dirty');
    assert.match(duringSave.note, /newer edits still need saving/i);
    const saved = await page.evaluate(() => {
      const bundle = window.runebender.saveFiles();
      return bundle && { prune: bundle.prune, files: bundle.files.map(([p, b]) => [p, b.length]) };
    });
    assert.ok(saved, 'a save bundle is produced');
    const written = new Set(saved.files.map(([p]) => p));
    const original = new Set(files.map(([p]) => p).filter(p => !p.endsWith('.designspace')));
    assert.deepEqual([...written].sort(), [...original].sort(), 'the saved file set matches the opened one');
    assert.ok(saved.prune.includes('VirtuaGrotesk-Regular.ufo/glyphs'), 'glyph directories are pruned');
    await page.evaluate(() => window.runebender.saved());
    await page.waitForTimeout(100);
    assert.equal((await state()).modified, false, 'a reported save clears the modified flag');
    assert.deepEqual(errors, [], 'no page errors');
    console.log(`folder check passed: ${opened.glyph_count} glyphs, ${written.size} files`);
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exit(1); });

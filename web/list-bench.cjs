// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Profile overview Grid and List on the same large UFO, using the browser's normal UI handlers.
// Usage: RUNEBENDER_DEMO_URL=http://127.0.0.1:4326/ node web/list-bench.cjs [512,2048] [12]
// Set RUNEBENDER_LIST_UFO to import a real UFO in place of generating the synthetic sizes.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');

function openFixture(count) {
  const encoder = new TextEncoder();
  const files = [];
  const add = (path, text) => files.push([path, encoder.encode(text)]);
  const plist = body => '<?xml version="1.0"?><plist version="1.0">' + body + '</plist>';
  const groups = Array.from({ length: 16 }, () => []);
  const contents = [];
  add('metainfo.plist', plist('<dict><key>creator</key><string>runebender.bench</string><key>formatVersion</key><integer>3</integer></dict>'));
  add('layercontents.plist', plist('<array><array><string>public.default</string><string>glyphs</string></array></array>'));
  add('fontinfo.plist', plist('<dict><key>familyName</key><string>List Bench</string><key>styleName</key><string>Regular</string><key>unitsPerEm</key><integer>1000</integer></dict>'));
  const outline = '<outline><contour><point x="50" y="0" type="line"/><point x="50" y="700" type="line"/><point x="450" y="700" type="line"/><point x="450" y="0" type="line"/></contour></outline>';
  for (let i = 0; i < count; i++) {
    const name = 'glyph' + String(i).padStart(5, '0');
    const code = (0x4e00 + i).toString(16);
    contents.push('<key>' + name + '</key><string>' + name + '.glif</string>');
    groups[i % groups.length].push('<string>' + name + '</string>');
    add('glyphs/' + name + '.glif', '<glyph name="' + name + '" format="2"><advance width="500"/><unicode hex="' + code + '"/>' + outline + '</glyph>');
  }
  const kernGroups = [1, 2].flatMap(side => groups.map((members, i) =>
    '<key>public.kern' + side + '.group' + i + '</key><array>' + members.join('') + '</array>'));
  add('groups.plist', plist('<dict>' + kernGroups.join('') + '</dict>'));
  add('glyphs/contents.plist', plist('<dict>' + contents.join('') + '</dict>'));
  return window.runebender.openFiles('ListBench.ufo', files);
}

// Observe the real host's draw callback, which performs feedback and DOM work around painting.
// The benchmark schedules inputs using the original rAF so its callbacks are excluded.
function observeDraw() {
  const nextFrame = window.requestAnimationFrame.bind(window);
  const probe = window.listProbe = { nextFrame };
  window.requestAnimationFrame = callback => nextFrame(timestamp => {
    const sample = probe.sample;
    if (!sample) return callback(timestamp);
    const previous = window.runebender.metrics().frames;
    const start = performance.now();
    callback(timestamp);
    const end = performance.now();
    const metrics = window.runebender.metrics();
    if (metrics.frames === previous) return;
    sample.drawMs = end - start;
    sample.renderMs = metrics.renderMs.at(-1);
    sample.inputToDrawEndMs = end - sample.started;
    probe.sample = undefined;
    probe.done();
  });
}

// Add three timers around the host's existing feedback calls in this page only.
// The Rust clock includes creating the JSON string and crossing the Wasm boundary.
async function instrumentFeedback(route) {
  const response = await route.fetch();
  const source = await response.text();
  const rustAndParse = 'const state = JSON.parse(editor.feedback());';
  const mirror = 'accessibility.feedback(state, composing);';
  assert.ok(source.includes(rustAndParse) && source.includes(mirror), 'host feedback calls found');
  const body = source.replace(rustAndParse, `
    const sample = window.listProbe.sample;
    let start = performance.now();
    const json = editor.feedback();
    if (sample) {
      sample.feedbackMs += performance.now() - start;
      sample.feedbackChars += json.length;
    }
    start = performance.now();
    const state = JSON.parse(json);
    if (sample) sample.parseMs += performance.now() - start;
  `).replace(mirror, `
    start = performance.now();
    accessibility.feedback(state, composing);
    if (sample) sample.mirrorMs += performance.now() - start;
  `);
  await route.fulfill({ response, body });
}

async function measureInput(action) {
  const probe = window.listProbe;
  const sample = { feedbackMs: 0, feedbackChars: 0, parseMs: 0, mirrorMs: 0 };
  const canvas = document.querySelector('#app');
  const button = document.querySelector('[role="button"][aria-label="List view"]');
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('input produced no repaint: ' + action)), 60000);
    probe.done = () => { clearTimeout(timer); resolve(); };
    probe.nextFrame(() => {
      probe.sample = sample;
      sample.started = performance.now();
      if (action === 'open') button.click();
      else canvas.dispatchEvent(new WheelEvent('wheel', {
        bubbles: true, cancelable: true, clientX: 650, clientY: 360, deltaY: 140,
      }));
      sample.inputMs = performance.now() - sample.started;
    });
  });
  delete sample.started;
  return sample;
}

function summarize(samples) {
  const result = {};
  for (const key of Object.keys(samples[0])) {
    const sorted = samples.map(sample => sample[key]).sort((a, b) => a - b);
    const quantile = p => Number(sorted[Math.ceil(sorted.length * p) - 1].toFixed(1));
    result[key] = { median: quantile(0.5), p95: quantile(0.95) };
  }
  return result;
}

function ufoInventory(directory) {
  const script = `
from pathlib import Path
import plistlib, sys
ufo = Path(sys.argv[1])
print(len(plistlib.loads((ufo / 'glyphs' / 'contents.plist').read_bytes())))
`;
  return Number(execFileSync('python3', ['-c', script, directory], { encoding: 'utf8' }).trim());
}

async function importUfo(page, directory) {
  const name = path.basename(directory);
  await page.locator('#app').focus();
  await page.keyboard.press('Control+o');
  const picker = page.locator('input[type=file][webkitdirectory]');
  await picker.waitFor({ state: 'visible' });
  await picker.setInputFiles(directory);
  await page.waitForFunction(name => {
    const state = window.runebender.state();
    return state.source === name || state.note.startsWith('Open failed');
  }, name);
  const state = await page.evaluate(() => window.runebender.state());
  assert.equal(state.source, name, state.note);
  assert.equal(state.modified, false);
  await page.evaluate(() => new Promise(resolve =>
    window.listProbe.nextFrame(() => window.listProbe.nextFrame(resolve))));
}

async function run(browser, { count, directory }, steps) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  try {
    const url = new URL(process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/');
    url.searchParams.set('renderer', 'webgpu');
    await page.addInitScript(observeDraw);
    if (directory) {
      await page.addInitScript(() => { window.showDirectoryPicker = undefined; });
      page.on('filechooser', () => {});
    }
    await page.route('**/app.js', instrumentFeedback);
    await page.goto(url.href);
    await page.waitForFunction(() => window.runebender?.metrics().backend === 'webgpu');
    const previous = await page.evaluate(() => window.runebender.metrics().frames);
    if (directory) await importUfo(page, directory);
    else assert.equal(await page.evaluate(openFixture, count), '');
    await page.waitForFunction(previous => window.runebender.metrics().frames > previous, previous);
    const glyphs = await page.evaluate(() => window.runebender.state().glyph_count);
    if (!directory) assert.equal(glyphs, count);
    const nodes = () => page.locator('#semantics [data-widget]').count();
    const scroll = async () => {
      const clip = { x: 545, y: 135, width: 235, height: 350 };
      const before = await page.screenshot({ clip });
      const rows = [];
      for (let i = 0; i < steps + 2; i++) rows.push(await page.evaluate(measureInput, 'scroll'));
      const after = await page.screenshot({ clip });
      assert.ok(!before.equals(after), 'scroll changed visible content');
      return summarize(rows.slice(2));
    };
    const gridNodes = await nodes();
    const gridScroll = await scroll();
    const listOpen = await page.evaluate(measureInput, 'open');
    assert.ok(await page.getByText('Group L', { exact: true }).count(), 'List headers mounted');
    const listNodes = await nodes();
    const listScroll = await scroll();
    return { source: directory ? path.basename(directory) : 'ListBench.ufo', sourceGlyphs: count,
      glyphs, samples: steps, version: browser.version(), backend: 'webgpu', dpr: 1,
      gridNodes, listNodes, listOpen, gridScroll, listScroll };
  } finally {
    await page.close();
  }
}

async function main() {
  const sizes = (process.argv[2] || '512,2048').split(',').map(Number);
  const steps = Number(process.argv[3] || 12);
  const directory = process.env.RUNEBENDER_LIST_UFO && path.resolve(process.env.RUNEBENDER_LIST_UFO);
  assert.ok(sizes.every(n => Number.isInteger(n) && n >= 96 && n <= 20992));
  assert.ok(Number.isInteger(steps) && steps >= 3);
  const browser = await chromium.launch({ executablePath: process.env.RUNEBENDER_CHROME });
  try {
    const fixtures = directory ? [{ directory, count: ufoInventory(directory) }] : sizes.map(count => ({ count }));
    for (const fixture of fixtures) console.log(JSON.stringify(await run(browser, fixture, steps)));
  } finally {
    await browser.close();
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });

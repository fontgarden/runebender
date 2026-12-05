// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Compare scrolling the bundled glyph grid and dragging a point in its exclam glyph.
// Usage: node web/tests/renderer-bench.cjs [webgpu,webgl2,cpu] [1,2]
// Set RUNEBENDER_DEMO_URL to the editor and RUNEBENDER_CHROME to an installed Chrome.
const assert = require('node:assert/strict');
const { chromium, firefox, webkit } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const { withPixels } = require('./capture-pixels.cjs');

function summarize(values) {
  const sorted = [...values].sort((left, right) => left - right);
  const percentile = p => Number(sorted[Math.ceil(sorted.length * p) - 1].toFixed(2));
  return { median: percentile(0.5), p95: percentile(0.95), max: percentile(1) };
}

// This runs before the editor loads. Only the editor's own rAF callbacks are observed.
// The benchmark uses the original rAF to dispatch its input once per display opportunity.
function observeFrames() {
  const nextFrame = window.requestAnimationFrame.bind(window);
  const bench = window.rendererBench = { nextFrame, samples: [] };
  window.requestAnimationFrame = callback => nextFrame(timestamp => {
    const started = bench.inputStarted;
    if (started === undefined) {
      callback(timestamp);
      return;
    }
    const previous = window.runebender.metrics().frames;
    callback(timestamp);
    const end = performance.now();
    const metrics = window.runebender.metrics();
    if (metrics.frames > previous) {
      bench.samples.push({
        timestamp,
        render: metrics.renderMs.at(-1),
        inputToCallbackEnd: end - started,
      });
      bench.inputStarted = undefined;
    }
  });
  addEventListener('pointerdown', event => { bench.pointerId = event.pointerId; }, true);
}

async function startDrag(page) {
  await page.mouse.dblclick(410, 150, { delay: 100 });
  await page.waitForFunction(() => window.runebender.state().glyph === 'exclam');
  const marker = await withPixels(page, ctx => {
    // Search the composited outline pane above the metrics card for its first green point.
    const scale = devicePixelRatio;
    const left = Math.round(450 * scale), top = Math.round(70 * scale);
    const width = Math.round(500 * scale), height = Math.round(420 * scale);
    const pixels = ctx.getImageData(left, top, width, height).data;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const i = 4 * (y * width + x);
        const green = pixels[i + 1];
        if (green > pixels[i] * 1.25 && green > pixels[i + 2] * 1.15 && green > 80) {
          return [(left + x + 1) / scale, (top + y + 1) / scale];
        }
      }
    }
  });
  assert.ok(marker, 'the starting outline point is visible');
  await page.mouse.move(...marker);
  await page.mouse.down();
  return marker;
}

async function replay({ scene, marker }) {
  const canvas = document.querySelector('#app');
  const bench = window.rendererBench;
  let index = 0;
  await new Promise(resolve => {
    function tick() {
      if (index === 72) {
        resolve();
        return;
      }
      const phase = index % 24;
      bench.inputStarted = performance.now();
      if (scene === 'grid') {
        canvas.dispatchEvent(new WheelEvent('wheel', {
          bubbles: true, cancelable: true, clientX: 650, clientY: 360,
          deltaY: phase < 12 ? 140 : -140,
        }));
      } else {
        const offset = phase < 12 ? phase + 1 : 24 - phase;
        canvas.dispatchEvent(new PointerEvent('pointermove', {
          bubbles: true, clientX: marker[0] + offset * 2, clientY: marker[1] - offset,
          pointerId: bench.pointerId, pointerType: 'mouse', isPrimary: true, buttons: 1,
        }));
      }
      index++;
      bench.nextFrame(tick);
    }
    bench.nextFrame(tick);
  });
  bench.inputStarted = undefined;
  return bench.samples;
}

async function measure(browser, backend, dpr, scene) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: dpr });
  try {
    await page.addInitScript(observeFrames);
    const url = new URL(process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/');
    url.searchParams.set('renderer', backend);
    await page.goto(url.href);
    await page.waitForFunction(expected => {
      const metrics = window.runebender?.metrics();
      return document.querySelector('#error')?.textContent || (metrics?.backend === expected && metrics.frames > 0);
    }, backend);
    assert.equal(await page.locator('#error').textContent(), '');
    const marker = scene === 'drag' ? await startDrag(page) : null;
    const points = () => page.evaluate(() => window.runebender.state().points);
    const before = marker && await points();
    const samples = await page.evaluate(replay, { scene, marker });
    if (marker) {
      await page.mouse.move(marker[0] + 4, marker[1] - 2);
      await page.mouse.up();
      assert.notDeepEqual(await points(), before, 'the drag changed outline coordinates');
    }
    assert.equal(await page.evaluate(() => window.runebender.metrics().backend), backend);
    assert.ok(samples.length >= 60, `expected at least 60 repaints during ${scene}, saw ${samples.length}`);
    const steady = samples.slice(8);
    const intervals = steady.slice(1).map((sample, i) => sample.timestamp - steady[i].timestamp);
    return {
      engine: browser.browserType().name(), version: browser.version(), backend, dpr, scene, samples: steady.length,
      renderMs: summarize(steady.map(sample => sample.render)),
      inputToCallbackEndMs: summarize(steady.map(sample => sample.inputToCallbackEnd)),
      rafIntervalMs: summarize(intervals),
    };
  } finally {
    await page.close();
  }
}

async function main() {
  const [backendList = 'webgpu,webgl2,cpu', densityList = process.env.RUNEBENDER_DPRS || '1,2'] = process.argv.slice(2);
  const backends = backendList.split(',');
  const densities = densityList.split(',').map(Number);
  assert.ok(backends.every(name => ['webgpu', 'webgl2', 'cpu'].includes(name)), 'choose webgpu, webgl2 or cpu');
  assert.ok(densities.every(value => Number.isFinite(value) && value > 0), 'DPR must be positive');
  const engine = { chromium, firefox, webkit }[process.env.RUNEBENDER_ENGINE || 'chromium'];
  assert.ok(engine, 'choose chromium, firefox or webkit');
  const browser = await engine.launch({
    headless: true,
    executablePath: engine === chromium ? process.env.RUNEBENDER_CHROME : undefined,
  });
  try {
    for (const dpr of densities) {
      for (const backend of backends) {
        for (const scene of ['grid', 'drag']) {
          console.log(JSON.stringify(await measure(browser, backend, dpr, scene)));
        }
      }
    }
  } finally {
    await browser.close();
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });

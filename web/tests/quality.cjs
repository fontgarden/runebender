// Real browser input, physical-pixel checks, and screenshots at desktop densities.
const assert = require('node:assert/strict');
const { withPixels } = require('./capture-pixels.cjs');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');
const output = process.env.RUNEBENDER_PROOFS;
if (output) fs.mkdirSync(output, { recursive: true });
(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.RUNEBENDER_CHROME });
  const reports = [];
  try {
    for (const dpr of (process.env.RUNEBENDER_DPRS || '1,2,1.25').split(',').map(Number)) {
      const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: dpr });
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      const fontspectorWasm = response => response.ok()
        && new URL(response.url()).pathname.endsWith('/runebender_qa_worker_bg.wasm');
      let fontspectorLoaded = false;
      page.on('response', response => { if (fontspectorWasm(response)) fontspectorLoaded = true; });
      // A Rust panic reaches the page as a console error, not as a page error.
      const consoleErrors = [];
      page.on('console', message => { if (message.type() === 'error') consoleErrors.push(message.text()); });
      await page.addInitScript(() => {
        window.cspViolations = [];
        window.addEventListener('securitypolicyviolation', event => window.cspViolations.push(event.violatedDirective));
        const send = Worker.prototype.postMessage;
        const workers = new Set();
        const probe = window.fontOutputProbe = { workers, hold: false, release: null, snapshot: null };
        Worker.prototype.postMessage = function (message, ...transfer) {
          if (['ttf', 'woff2', 'qa'].includes(message.operation)) workers.add(this);
          if (message.operation === 'ttf' && !probe.snapshot) probe.snapshot = message.snapshot.slice();
          if (message.operation === 'ttf' && probe.hold) {
            probe.hold = false;
            probe.release = () => send.call(this, message, ...transfer);
            return;
          }
          return send.call(this, message, ...transfer);
        };
      });
      const url = new URL(process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/');
      if (!process.env.RUNEBENDER_IFRAME) url.searchParams.set('test', '1');
      await page.goto(url.href);
      const frame = process.env.RUNEBENDER_IFRAME ? page.frames().find(f => f.url().includes('/app/index.html')) : page;
      assert.ok(frame, 'editor frame exists');
      await frame.waitForFunction(() => window.runebender).catch(error => {
        throw new Error(`the editor did not start:\n${[...errors, ...consoleErrors].join('\n')}\n${error.message}`);
      });
      assert.deepEqual(await frame.evaluate(() => ['openFiles', 'saveFiles', 'saved']
        .filter(name => name in window.runebender)), [], 'production does not expose test hooks');
      const notices = frame.getByRole('link', { name: 'Third-Party Notices and Source Code' });
      assert.ok(await notices.isVisible(), 'the editor exposes its third-party notices');
      const noticeResponse = await page.request.get(await notices.evaluate(link => link.href));
      assert.ok(noticeResponse.ok(), 'the notices ship beside the browser editor');
      assert.match(await noticeResponse.text(), /Mozilla Public License, Version 2\.0/);
      const settle = () => page.waitForTimeout(120);
      const state = () => frame.evaluate(() => window.runebender.state());
      const metrics = () => frame.evaluate(() => window.runebender.metrics());
      const shot = async name => { if (output) await page.screenshot({ path: path.join(output, `${name}-${dpr}x.png`) }); };
      const clickControl = async (role, name) => {
        const bounds = await frame.getByRole(role, { name, exact: true }).boundingBox();
        assert.ok(bounds, `the editor shows ${name}`);
        await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
      };
      const exportFont = async (format = 'ttf') => {
        const download = page.waitForEvent('download');
        await page.mouse.click(111, 15);
        const name = format === 'woff2' ? 'Export WOFF2…' : 'Export…';
        const item = await frame.getByRole('menuitem', { name, exact: true }).boundingBox();
        assert.ok(item, `the File menu shows ${name}`);
        await page.mouse.click(item.x + item.width / 2, item.y + item.height / 2);
        const file = await download;
        assert.ok(file.suggestedFilename().endsWith(`.${format}`));
        const bytes = fs.readFileSync(await file.path());
        if (format === 'woff2') {
          assert.equal(bytes.toString('ascii', 0, 4), 'wOF2');
          assert.equal(bytes.readUInt32BE(4), 0x00010000, 'WOFF2 wraps a TrueType font');
          assert.equal(bytes.readUInt32BE(8), bytes.length, 'WOFF2 header gives the file length');
          return;
        }
        assert.equal(bytes.readUInt32BE(0), 0x00010000, 'export is a TrueType font');
        const tables = new Map();
        for (let i = 0; i < bytes.readUInt16BE(4); i++) {
          const record = 12 + i * 16, tag = bytes.toString('ascii', record, record + 4);
          const offset = bytes.readUInt32BE(record + 8), length = bytes.readUInt32BE(record + 12);
          assert.ok(offset + length <= bytes.length, `${tag} table lies inside the font`);
          tables.set(tag, bytes.subarray(offset, offset + length));
        }
        for (const tag of ['cmap', 'glyf', 'hmtx', 'GPOS']) assert.ok(tables.has(tag), `${tag} exported`);
        return tables;
      };
      const setTheme = async theme => {
        await clickControl('menuitem', 'View');
        await clickControl('menuitem', 'Theme');
        await clickControl('menuitemcheckbox', theme.split('-')
          .map(word => word[0].toUpperCase() + word.slice(1)).join(' '));
      };
      const backing = async () => {
        await frame.waitForFunction(() => {
          const c = document.querySelector('#app'), r = c.getBoundingClientRect();
          return c.width === Math.round(r.width * devicePixelRatio) && c.height === Math.round(r.height * devicePixelRatio);
        });
        const sizes = await frame.evaluate(() => {
          const c = document.querySelector('#app'), r = c.getBoundingClientRect();
          return { actual: [c.width, c.height], expected: [Math.round(r.width * devicePixelRatio), Math.round(r.height * devicePixelRatio)] };
        });
        assert.deepEqual(sizes.actual, sizes.expected, 'canvas uses every display pixel');
      };
      // The window ends above the metrics card, whose green header would count as a marker.
      const markers = () => withPixels(frame, ctx => {
        const s = devicePixelRatio;
        const x = Math.round(450 * s), y = Math.round(70 * s), w = Math.round(500 * s), h = Math.round(420 * s);
        const data = ctx.getImageData(x, y, w, h).data;
        let first, minY = Infinity, maxY = 0, count = 0;
        for (let py = 0; py < h; py++) for (let px = 0; px < w; px++) {
          const i = (py * w + px) * 4, [r, g, b] = data.subarray(i, i + 3);
          if (g > r * 1.25 && g > b * 1.15 && g > 80) {
            if (!first) first = [(x + px + 1) / s, (y + py + 1) / s];
            minY = Math.min(minY, py); maxY = Math.max(maxY, py); count++;
          }
        }
        return { first, height: (maxY - minY) / s, count };
      });
      await settle(); await backing();
      const shell = await frame.evaluate(() => {
        const canvas = document.querySelector('#app').getBoundingClientRect();
        const footer = document.querySelector('#browser-notices').getBoundingClientRect();
        return {
          canvasBottom: canvas.bottom,
          footerTop: footer.top,
          footerBottom: footer.bottom,
          viewportHeight: innerHeight,
        };
      });
      assert.equal(shell.canvasBottom, shell.footerTop, 'the notices stay outside the editor canvas');
      assert.equal(shell.footerBottom, shell.viewportHeight, 'the editor and notices fill the viewport');
      assert.equal((await state()).glyph_count, 863);
      assert.equal((await state()).simd, true, 'optimized WASM SIMD pipeline is compiled in');
      await shot('overview-gray');
      const idle = (await metrics()).frames;
      await page.waitForTimeout(250);
      assert.equal((await metrics()).frames, idle, 'no idle repaint loop');
      await page.mouse.dblclick(410, 150, { delay: 100 });
      await settle(); assert.equal((await state()).glyph, 'exclam');
      await shot('editor-gray');
      const beforeExport = dpr === 1 ? await exportFont() : null;
      const original = (await state()).points, point = (await markers()).first;
      assert.ok(point, 'outline point markers are painted');
      await page.mouse.move(...point); await page.mouse.down();
      await page.mouse.move(point[0] + 24, point[1] - 16, { steps: 12 }); await page.mouse.up();
      await settle(); const edited = (await state()).points;
      assert.notDeepEqual(edited, original, 'drag changes actual font coordinates');
      if (beforeExport) {
        // Hold the snapshot message itself because the output worker is already running.
        await frame.evaluate(() => { window.fontOutputProbe.hold = true; });
        const pendingExport = exportFont();
        try {
          await frame.waitForFunction(() => window.fontOutputProbe.release);
          await page.keyboard.press('Control+z');
          assert.deepEqual((await state()).points, original, 'editing stays live while a worker export is pending');
        } finally {
          await frame.evaluate(() => {
            window.fontOutputProbe.hold = false;
            window.fontOutputProbe.release?.();
          });
        }
        const snapshot = await pendingExport;
        assert.notDeepEqual(snapshot.get('glyf'), beforeExport.get('glyf'), 'worker compiled the edited revision');
        await page.keyboard.press('Control+Shift+z');
        const afterExport = await exportFont();
        assert.deepEqual(snapshot.get('glyf'), afterExport.get('glyf'), 'a later undo did not alter the outstanding export');
        assert.equal(await frame.evaluate(async () => {
          try { await window.runebender.checkGoogleFonts(new Uint8Array([0])); return false; }
          catch { return true; }
        }), true, 'an invalid QA request is rejected independently');
        assert.equal(fontspectorLoaded, false, 'startup and exports leave Fontspector unloaded');
        const [checks] = await Promise.all([
          frame.evaluate(async () => {
            const font = JSON.parse(new TextDecoder().decode(window.fontOutputProbe.snapshot));
            const snapshot = new TextEncoder().encode(JSON.stringify({
              font, incompatible: [], has_masters: false, glyphset: null, profile: 'googlefonts',
            }));
            const report = await window.runebender.checkGoogleFonts(snapshot);
            return JSON.parse(new TextDecoder().decode(report)).findings;
          }),
          page.waitForResponse(fontspectorWasm),
        ]);
        assert.ok(checks.some(check => check.id.startsWith('googlefonts/')),
          'the output worker runs the embedded Google Fonts profile in Wasm');
        assert.ok(!checks.some(check => check.id === 'fontspector' && check.severity === 'error'),
          'embedded Fontspector completes successfully');
        await exportFont('woff2');
        assert.equal(await frame.evaluate(() => window.fontOutputProbe.workers.size), 1,
          'QA, TrueType and WOFF2 all reuse the output worker');
      }
      await page.keyboard.press('Meta+z'); assert.deepEqual((await state()).points, original, 'Cmd-Z restores outline');
      await page.keyboard.press('Control+Shift+z'); assert.deepEqual((await state()).points, edited, 'redo restores edit');
      await settle();
      const beforeZoom = (await markers()).height;
      await page.mouse.move(720, 320); await page.mouse.wheel(0, -40); await settle();
      assert.ok((await markers()).height > beforeZoom * 1.02, 'wheel zoom changes painted outline size');
      // The gap between the glyph panel and the canvas, at 1280 x 800 in the Gray theme.
      const splitter = 257;
      await page.mouse.move(splitter, 350); await settle();
      assert.equal(await page.locator('#app').count(), process.env.RUNEBENDER_IFRAME ? 0 : 1);
      await page.mouse.down(); await settle();
      assert.equal(await frame.locator('#app').evaluate(c => c.style.cursor), 'ew-resize', 'active splitter forwards the native resize cursor');
      await page.mouse.move(splitter + 60, 350, { steps: 12 }); await page.mouse.up(); await settle();
      const divider = x => withPixels(frame, (ctx, x) => {
        const s = devicePixelRatio;
        const data = ctx.getImageData(Math.floor(x * s), Math.round(140 * s), 1, Math.round(360 * s)).data;
        let dark = 0; for (let i = 0; i < data.length; i += 4) if (data[i] < 150) dark++;
        return dark / (data.length / 4);
      }, x);
      assert.ok(await divider(splitter + 60) > .95, 'drag moves the painted divider by 60 logical pixels');
      await shot('resized-editor');
      await page.mouse.move(splitter + 60, 350); await page.mouse.down();
      await page.mouse.move(splitter, 350, { steps: 12 }); await page.mouse.up(); await settle();
      assert.ok(await divider(splitter) > .95, 'drag restores the original panel width');
      const search = frame.getByRole('textbox', { name: 'Search glyphs', exact: true });
      const stockFieldAndCanvas = async () => {
        const field = await search.evaluate(el => {
          const bounds = el.getBoundingClientRect();
          const origin = document.querySelector('#app').getBoundingClientRect();
          // Sample the empty end of the editing surface, clear of text and the outline.
          return { id: el.dataset.widget, x: bounds.right - origin.left - 3,
            y: bounds.top - origin.top + bounds.height / 2 };
        });
        return withPixels(frame, (ctx, field) => {
          const scale = devicePixelRatio;
          const px = value => Math.round(value * scale);
          const fill = ctx.getImageData(px(field.x), px(field.y), 1, 1).data[0];
          // Most of this patch above the glyph is the canvas ground. The median
          // excludes a fine grid line when it crosses the patch at fractional DPI.
          const patch = ctx.getImageData(px(436), px(116), px(9), px(9)).data;
          const canvas = [];
          for (let i = 0; i < patch.length; i += 4) canvas.push(patch[i]);
          canvas.sort((a, b) => a - b);
          return { id: field.id, field: fill, canvas: canvas[Math.floor(canvas.length / 2)] };
        }, field);
      };
      // Measure from a named theme only for this explicit round-trip check.
      await setTheme('gray');
      await settle();
      const grayColors = await stockFieldAndCanvas();
      assert.ok(grayColors.id, 'the open stock field has a Masonry widget ID');
      let lightColors;
      let previousSurface;
      for (const theme of ['light', 'light-gray', 'dark', 'dark-gray', 'strawberry', 'campfire', 'gray']) {
        await setTheme(theme); await settle();
        if (theme === 'light') {
          lightColors = await stockFieldAndCanvas();
          assert.equal(lightColors.id, grayColors.id, 'the same stock field survives the theme change');
        } else if (theme === 'dark') {
          const darkColors = await stockFieldAndCanvas();
          assert.ok(lightColors.field > darkColors.field + 25, 'the open stock field repaints across themes');
          assert.ok(lightColors.canvas > darkColors.canvas + 25, 'the glyph canvas repaints across themes');
        } else if (theme === 'gray') {
          assert.deepEqual(await stockFieldAndCanvas(), grayColors, 'Gray restores field and canvas colors');
        }
        assert.ok((await markers()).count > 30, `${theme}: outline survives theme changes`);
        const surface = await withPixels(frame, ctx => ctx
          .getImageData(Math.round(2 * devicePixelRatio), Math.round(35 * devicePixelRatio), 1, 1).data[0]);
        // Gray's window background sits with the dark themes since the floating panels,
        // so it is checked only against the theme before it.
        assert.ok(['light', 'light-gray', 'strawberry'].includes(theme) ? surface > 200
          : ['dark', 'dark-gray', 'campfire'].includes(theme) ? surface < 80 : surface !== previousSurface,
          `${theme}: actual painted surface changes with the menu selection`);
        previousSurface = surface;
        await page.mouse.click(112, 15); await settle();
        const menuSurfaces = await withPixels(frame, ctx => {
          const scale = devicePixelRatio;
          const pixel = (x, y) => [...ctx.getImageData(
            Math.round(x * scale), Math.round(y * scale), 1, 1).data.slice(0, 3)];
          // The left margin of the second row: the first row opens highlighted.
          return { header: pixel(800, 10), popup: pixel(100, 73) };
        });
        assert.deepEqual(menuSurfaces.popup, menuSurfaces.header,
          `${theme}: dropdown uses the header surface`);
        await page.keyboard.press('Escape');
        await shot(`editor-${theme}`);
      }
      // Losing focus must release temporary tools/modifiers instead of sticking in pan.
      await page.keyboard.down('Space');
      await frame.evaluate(() => window.dispatchEvent(new Event('blur')));
      await page.keyboard.up('Space');
      await page.mouse.click(750, 450); await settle();
      if (process.env.RUNEBENDER_TEST_GRAPH === '1') {
        await clickControl('button', 'Graph'); await settle();
        assert.equal((await state()).mode, 'graph');
        const graph = (await state()).graph;
        assert.equal(graph.nodes.length, 4, 'Graph starts with an editable example');
        assert.equal(graph.links.length, 2);
        const header = await withPixels(frame, ctx => {
          const s = devicePixelRatio;
          const x = Math.round(330 * s), y = Math.round(100 * s), w = Math.round(620 * s), h = Math.round(480 * s);
          const data = ctx.getImageData(x, y, w, h).data;
          for (let py = 0; py < h; py++) for (let px = 0; px < w; px++) {
            const i = (py * w + px) * 4, [r, g, b] = data.subarray(i, i + 3);
            if (g > r * 1.25 && g > b * 1.15 && g > 80) return [(x + px) / s + 20, (y + py) / s + 10];
          }
        });
        assert.ok(header, 'Font node header is painted');
        await page.mouse.move(...header); await page.mouse.down();
        await page.mouse.move(header[0] + 40, header[1] - 25, { steps: 8 }); await page.mouse.up(); await settle();
        assert.notDeepEqual((await state()).graph.nodes[0].pos, graph.nodes[0].pos, 'drag moves the actual node');
        assert.deepEqual((await state()).graph.links, graph.links, 'links survive node movement');
        await shot('graph');
      } else {
        assert.equal(await frame.getByRole('button', { name: 'Graph', exact: true }).count(), 0);
        assert.equal(await frame.getByRole('menuitem', { name: 'Graph', exact: true }).count(), 0);
        const before = (await state()).mode;
        await page.keyboard.press('Control+Enter'); await settle();
        assert.equal((await state()).mode, before);
        assert.equal((await state()).graph, null);
      }
      await page.mouse.click(900, 500); await page.keyboard.press('Escape'); await settle();
      assert.equal((await state()).mode, 'overview', 'Escape from the canvas opens Font overview');
      // Paste and IME events are dispatched into the DOM input bridge, never the model.
      for (const [kind, text] of [['paste', 'ampersand'], ['composition', 'exclam'], ['beforeinput', 'ampersand']]) {
        await page.mouse.click(70, 102); await settle(); await page.keyboard.press('Control+a');
        assert.equal(await frame.evaluate(() => document.activeElement.id), 'text-input', 'text field owns browser input focus');
        if (kind === 'paste') assert.equal(await frame.evaluate(() => {
          const event = new KeyboardEvent('keydown', { key: 'v', code: 'KeyV', ctrlKey: true, bubbles: true, cancelable: true });
          document.activeElement.dispatchEvent(event);
          return event.defaultPrevented;
        }), false, 'native paste shortcut is not cancelled');
        await frame.evaluate(({ kind, text }) => {
          const input = document.activeElement;
          if (kind === 'paste') {
            const data = new DataTransfer(); data.setData('text/plain', text);
            input.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
          } else if (kind === 'beforeinput') {
            input.dispatchEvent(new InputEvent('beforeinput', { inputType: 'insertText',
              data: text, bubbles: true, cancelable: true }));
          } else {
            input.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
            input.dispatchEvent(new CompositionEvent('compositionupdate', { data: text, bubbles: true }));
            input.dispatchEvent(new CompositionEvent('compositionend', { data: text, bubbles: true }));
          }
        }, { kind, text });
        await settle();
        if (kind === 'paste') {
          const { callbacks, paints } = await frame.evaluate(async () => {
            const start = performance.now(), before = window.runebender.metrics().frames;
            let callbacks = 0;
            do {
              await new Promise(requestAnimationFrame);
              callbacks++;
            } while (callbacks < 16 || performance.now() - start < 1100);
            return { callbacks, paints: window.runebender.metrics().frames - before };
          });
          assert.ok(paints > 0 && paints < callbacks,
            `caret blinks should redraw only changed frames (${paints} paints over ${callbacks} callbacks)`);
        }
        await shot(`${kind}-search`);
        await page.mouse.dblclick(306, 160, { delay: 100 }); await settle();
        assert.equal((await state()).glyph, text, `${kind} updates the real search field`);
        await page.mouse.click(900, 500); await page.keyboard.press('Escape'); await settle();
        assert.equal((await state()).mode, 'overview', 'Escape from the canvas opens Font overview');
      }
      for (const viewport of [{ width: 1000, height: 720 }, { width: 1440, height: 900 }]) {
        await page.setViewportSize(viewport); await settle(); await backing();
        await shot(`overview-${viewport.width}`);
      }
      const devtools = await page.context().newCDPSession(page);
      for (const density of [1.5, dpr]) {
        await devtools.send('Emulation.setDeviceMetricsOverride', {
          width: 1440, height: 900, deviceScaleFactor: density, mobile: false,
        });
        await settle(); await backing();
        assert.equal((await state()).scale, density, 'Masonry tracks a changed display density');
      }
      await devtools.detach();
      assert.deepEqual(errors, []);
      assert.deepEqual(await frame.evaluate(() => window.cspViolations), []);
      const m = await metrics(), times = m.renderMs.slice(2).sort((a, b) => a - b);
      reports.push({ dpr, backend: m.backend, frames: m.frames, medianMs: times[Math.floor(times.length / 2)], p95Ms: times[Math.floor(times.length * .95)] });
      console.log('PASS', reports.at(-1));
      await page.close();
    }
    if (output) fs.writeFileSync(path.join(output, 'metrics.json'), JSON.stringify(reports, null, 2) + '\n');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exit(1); });

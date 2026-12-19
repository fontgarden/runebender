// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

const assert = require('node:assert/strict');
const { chromium, firefox, webkit } = require(process.env.RUNEBENDER_PLAYWRIGHT || 'playwright');

async function exercise(engine) {
  const browser = await engine.launch({
    headless: true,
    executablePath: engine === chromium ? process.env.RUNEBENDER_CHROME : undefined,
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.addInitScript(() => {
      window.policyViolations = [];
      document.addEventListener('securitypolicyviolation', event => {
        window.policyViolations.push({
          directive: event.effectiveDirective,
          blockedUri: event.blockedURI,
          source: event.sourceFile,
          line: event.lineNumber,
          column: event.columnNumber,
          target: event.target instanceof Element
            ? { tag: event.target.localName, id: event.target.id, className: event.target.className }
            : null,
        });
      });
    });
    await page.goto(process.env.RUNEBENDER_DEMO_URL || 'http://127.0.0.1:4326/');
    await page.waitForFunction(() => window.runebender?.metrics().frames);

    const controls = page.getByRole('region', { name: 'Font editor controls' });
    const grid = controls.getByRole('grid', { name: 'Glyph grid' });
    assert.equal(await grid.evaluate(el => getComputedStyle(el).position), 'fixed', 'the external stylesheet positions accessibility bounds');
    assert.ok((await grid.boundingBox()).width > 0, 'the accessibility bounds occupy the grid');
    const field = name => page.getByRole('textbox', { name, exact: true });
    const glyphName = field('Glyph name');
    const glyphDisclosure = controls.getByRole('button', { name: 'Glyph', exact: true });
    await glyphDisclosure.waitFor({ state: 'attached' });
    assert.equal(await glyphName.count(), 0, 'Glyph starts collapsed');
    await glyphDisclosure.focus();
    await page.keyboard.press('Enter');
    await glyphName.waitFor({ state: 'attached' });
    assert.match(await controls.ariaSnapshot(), /textbox "Glyph name"/);
    const toggle = controls.getByRole('button', { name: 'Toggle inspector', exact: true });
    await toggle.focus();
    await page.keyboard.press('Space');
    await glyphName.waitFor({ state: 'detached' });
    await toggle.focus();
    await page.keyboard.press('Enter');
    await glyphName.waitFor({ state: 'attached' });

    await controls.getByRole('button', { name: 'Toggle sidebar', exact: true }).focus();
    await page.keyboard.press('Shift+Tab');
    assert.ok(await grid.evaluate(el => el === document.activeElement), 'the grid is in the tab order');
    await page.keyboard.press('ArrowRight');
    await page.waitForFunction(() =>
      document.activeElement.getAttribute('aria-description')?.startsWith('B selected.'));
    const cell = grid.getByRole('gridcell', { name: 'B', exact: true });
    assert.equal(await cell.getAttribute('aria-selected'), 'true');
    assert.equal(await grid.getAttribute('aria-activedescendant'), await cell.getAttribute('id'));
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => {
      const { glyph, mode } = window.runebender.state();
      return glyph === 'B' && mode === 'editor';
    });
    const transforms = controls.getByRole('button', { name: 'Transformations', exact: true });
    const duplicate = controls.getByRole('button', { name: 'Duplicate Selection', exact: true });
    // The default editor layout opens Transformations. Exercise both disclosure states.
    await duplicate.waitFor({ state: 'attached' });
    await transforms.focus();
    await page.keyboard.press('Enter');
    await duplicate.waitFor({ state: 'detached' });
    await transforms.focus();
    await page.keyboard.press('Enter');
    await duplicate.waitFor({ state: 'attached' });
    assert.equal(await duplicate.isDisabled(), true, 'duplicate requires selected geometry');
    const flip = controls.getByRole('button', { name: 'Flip Horizontal', exact: true });
    assert.deepEqual((await flip.getAttribute('aria-keyshortcuts')).split(' ').sort(),
      ['Control+Shift+H', 'Meta+Shift+H']);
    await flip.focus();
    const hint = controls.getByRole('tooltip', { name: /Flip Horizontal/ });
    await hint.waitFor({ state: 'attached' });
    await page.keyboard.press('Escape');
    await hint.waitFor({ state: 'detached' });
    assert.equal(await page.evaluate(() => window.runebender.state().mode), 'editor');

    const xPosition = field('X position');
    assert.equal(await xPosition.isDisabled(), true, 'position needs a selection');
    const topLeft = controls.getByRole('button', { name: 'Top left reference', exact: true });
    await topLeft.focus();
    await page.keyboard.press('Enter');
    await page.waitForFunction(() =>
      document.querySelector('[aria-label="Top left reference"]')?.getAttribute('aria-pressed') === 'true');
    const points = await page.evaluate(() => window.runebender.state().points);
    await page.keyboard.press('Control+a');
    await page.waitForFunction(() => window.runebender.state().selected_points > 0);
    await page.waitForFunction(() =>
      document.querySelector('[role="textbox"][aria-label="X position"]')?.tabIndex === 0);
    await xPosition.focus();
    await page.waitForFunction(() => document.activeElement instanceof HTMLTextAreaElement &&
      document.activeElement.getAttribute('aria-label') === 'X position');
    const x = Number(await xPosition.inputValue());
    await xPosition.evaluate(input => input.select());
    await page.keyboard.insertText(String(x + 10));
    await page.waitForFunction(before => {
      const after = window.runebender.state().points;
      const dx = after[0][0] - before[0][0];
      return Math.abs(dx - 10) <= 0.5 && after.length === before.length &&
        after.every(([x, y], i) => Math.abs(x - before[i][0] - dx) < 1e-6 && y === before[i][1]);
    }, points);
    await transforms.focus();
    await page.keyboard.press('Control+z');
    await page.waitForFunction(before =>
      JSON.stringify(window.runebender.state().points) === JSON.stringify(before), points);
    await page.keyboard.press('Escape');
    await grid.waitFor({ state: 'attached' });

    const focused = name => page.waitForFunction(name =>
      document.activeElement instanceof HTMLTextAreaElement &&
      document.activeElement.getAttribute('aria-label') === name, name);
    const valueIs = text => page.waitForFunction(text => document.activeElement.value === text, text);
    await glyphName.focus();
    await focused('Glyph name');
    assert.equal(await glyphName.count(), 1, 'the focused field has a single accessible representation');
    await valueIs('B');
    if (engine === chromium) {
      const session = await page.context().newCDPSession(page);
      const { nodes } = await session.send('Accessibility.getFullAXTree');
      const fields = nodes.filter(node => !node.ignored && node.role?.value === 'textbox' &&
        node.name?.value === 'Glyph name');
      assert.equal(fields.length, 1, 'Chromium exposes one glyph name field to accessibility clients');
      assert.equal(fields[0].value?.value, 'B');
      assert.ok(fields[0].properties.some(prop => prop.name === 'focused' && prop.value.value));
      await session.detach();
    }
    // iOS can shrink only the visual viewport when the software keyboard opens.
    const viewportFits = height => {
      const canvas = document.querySelector('#app').getBoundingClientRect();
      const notices = document.querySelector('#browser-notices').getBoundingClientRect();
      return Math.abs(canvas.height + notices.height - height) < 1 &&
        document.activeElement.getBoundingClientRect().bottom <= canvas.bottom;
    };
    await page.evaluate(() => {
      Object.defineProperty(visualViewport, 'height', { configurable: true, value: 480 });
      visualViewport.dispatchEvent(new Event('resize'));
    });
    await page.waitForFunction(viewportFits, 480);
    await focused('Glyph name');
    await page.evaluate(() => {
      delete visualViewport.height;
      visualViewport.dispatchEvent(new Event('resize'));
    });
    await page.waitForFunction(viewportFits, 800);
    await page.keyboard.press('Tab');
    await focused('Width');
    await page.keyboard.press('Shift+Tab');
    await focused('Glyph name');

    // Drive the same DOM events as an IME and the browser's edit menu, checking
    // the resulting value and ultimately the selected glyph in the shared grid.
    async function select(from, to, direction = 'forward') {
      await glyphName.evaluate((el, [from, to, direction]) => {
        el.setSelectionRange(from, to, direction);
        el.dispatchEvent(new Event('select', { bubbles: true }));
      }, [from, to, direction]);
    }
    async function clipboard(kind, value = '') {
      return glyphName.evaluate((el, [kind, value]) => {
        const event = new ClipboardEvent(kind, {
          clipboardData: new DataTransfer(), bubbles: true, cancelable: true,
        });
        // Firefox supplies its own transfer object for a constructed clipboard event.
        if (kind === 'paste') event.clipboardData.setData('text/plain', value);
        el.dispatchEvent(event);
        return event.clipboardData.getData('text/plain');
      }, [kind, value]);
    }
    await select(0, 1);
    const unicode = 'a😀אב';
    await clipboard('paste', unicode);
    await valueIs(unicode);
    await select(1, 3, 'backward');
    assert.equal(await clipboard('copy'), '😀');
    assert.equal(await clipboard('cut'), '😀');
    await valueIs('aאב');
    await select(1, 3, 'backward');
    await glyphName.evaluate(el => {
      for (const type of ['compositionstart', 'compositionupdate', 'compositionend']) {
        el.dispatchEvent(new CompositionEvent(type, {
          data: type === 'compositionstart' ? '' : '字', bubbles: true,
        }));
      }
    });
    await valueIs('a字');
    await select(0, 2);
    await clipboard('paste', 'B.draft');
    await valueIs('B.draft');
    // Some mobile keyboards apply an autocorrection before reporting the new value.
    // Its range can differ from the caret at the end of the text.
    await glyphName.evaluate(el => {
      const replacement = { inputType: 'insertReplacementText', data: 'proof', bubbles: true };
      el.dispatchEvent(new InputEvent('beforeinput', replacement));
      el.setRangeText('proof', 2, el.value.length, 'end');
      el.dispatchEvent(new InputEvent('input', replacement));
    });
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('[aria-label="Glyph grid"]')
      ?.getAttribute('aria-description')?.startsWith('B.proof selected.'));
    const menu = controls.getByRole('menubar', { name: 'Application menu' });
    assert.equal(await menu.getByRole('menuitem', { name: 'File', exact: true }).count(), 1);
    assert.equal(await menu.getByRole('grid', { name: 'Glyph grid' }).count(), 0,
      'the editor and the application menu are sibling landmarks');
    await glyphName.focus();
    await focused('Glyph name');
    if (process.platform === 'darwin') {
      const forwarded = await glyphName.evaluate(el => el.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'k', code: 'KeyK', ctrlKey: true, bubbles: true, cancelable: true,
      })));
      assert.ok(forwarded, 'macOS text editing receives Control-K');
    }
    await page.keyboard.press('ControlOrMeta+k');
    await focused('Search commands');
    await page.keyboard.type('hand');
    const hand = controls.getByRole('button', { name: 'Hand', exact: true });
    await hand.waitFor({ state: 'attached' });
    await page.keyboard.press('ArrowDown');
    await page.waitForFunction(() => {
      const button = document.activeElement;
      return button.getAttribute('role') === 'button' &&
        (button.getAttribute('aria-label') || button.textContent) === 'Hand';
    });
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.runebender.state().tool === 'Hand');
    await focused('Glyph name');
    // Palette help and rejected arguments must leave focus in the search field.
    const palette = async query => {
      await page.keyboard.press('ControlOrMeta+k');
      await focused('Search commands');
      await page.keyboard.type(query);
    };
    assert.equal(await controls.getByRole('button', { name: 'Commands', exact: true }).count(), 0);
    const viewMenu = menu.getByRole('menuitem', { name: 'View', exact: true });
    const viewBounds = await viewMenu.boundingBox();
    await page.mouse.click(viewBounds.x + viewBounds.width / 2, viewBounds.y + viewBounds.height / 2);
    const launcher = controls.getByRole('menuitem', { name: 'Command Palette…', exact: true });
    await launcher.waitFor({ state: 'attached' });
    assert.equal(await launcher.getAttribute('aria-keyshortcuts'),
      process.platform === 'darwin' ? 'Meta+K' : 'Control+K');
    const bounds = await launcher.boundingBox();
    await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
    await focused('Search commands');
    await page.keyboard.type('? Width');
    await controls.getByText('Set the nonnegative advance width.', { exact: true }).waitFor({ state: 'attached' });
    await page.keyboard.press('Escape');
    await palette('? File');
    await page.keyboard.press('Enter');
    await focused('Search commands');
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('Open glyph A');
    await controls.getByRole('button', { name: 'Open glyph · A' }).waitFor({ state: 'attached' });
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => window.runebender.state().glyph === 'A');
    await palette('Width -1');
    await page.keyboard.press('Enter');
    await focused('Search commands');
    await page.keyboard.press('Escape');
    await palette('Width 713');
    await controls.getByRole('button', { name: /Advance width .*to 713/ }).waitFor({ state: 'attached' });
    await page.keyboard.press('Enter');
    await palette('Width 714');
    await controls.getByRole('button', { name: /Advance width .*713 to 714/ }).waitFor({ state: 'attached' });
    await page.keyboard.press('Escape');
    // A resize can race the next frame while the DOM still mirrors the closed field.
    await page.setViewportSize({ width: 960, height: 720 });
    await palette('Width 715');
    await controls.getByRole('button', { name: /Advance width .*713 to 715/ }).waitFor({ state: 'attached' });
    await page.keyboard.press('Escape');
    assert.deepEqual(errors, []);
    assert.deepEqual(await page.evaluate(() => window.policyViolations), [], 'accessibility and IME obey the content security policy');
    console.log(`${engine.name()} accessibility passed: widget activation, keyboard glyph navigation, inspector tab order, UTF-16 selection, clipboard, IME and rename.`);
  } finally {
    await browser.close();
  }
}

(async () => {
  const engines = [chromium, firefox, webkit];
  const selected = process.env.RUNEBENDER_ENGINE;
  if (selected) assert.ok(engines.some(engine => engine.name() === selected), `Unknown browser engine: ${selected}`);
  for (const engine of engines.filter(engine => !selected || engine.name() === selected)) {
    console.log(`Checking accessibility in ${engine.name()}`);
    await exercise(engine);
  }
})().catch(error => { console.error(error); process.exitCode = 1; });

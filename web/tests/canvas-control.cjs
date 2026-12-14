// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Accessibility nodes describe canvas hit areas. Send a real pointer event to the canvas.
const assert = require('node:assert/strict');
module.exports = async function clickControl(page, role, name) {
  const bounds = await page.locator('#semantics').getByRole(role, { name, exact: true }).boundingBox();
  assert.ok(bounds, `the editor shows ${name}`);
  await page.mouse.click(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
};

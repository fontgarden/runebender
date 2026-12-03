// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Sample the composited editor, including GPU surfaces above the input canvas.
async function withPixels(frame, sample, arg) {
  const png = await frame.locator('#app').screenshot({ scale: 'device' });
  const pixels = await frame.evaluateHandle(async data => {
    const bytes = Uint8Array.from(atob(data), byte => byte.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
    const ctx = new OffscreenCanvas(bitmap.width, bitmap.height).getContext('2d');
    ctx.drawImage(bitmap, 0, 0);
    bitmap.close();
    return ctx;
  }, png.toString('base64'));
  try { return await pixels.evaluate(sample, arg); }
  finally { await pixels.dispose(); }
}
module.exports = { withPixels };

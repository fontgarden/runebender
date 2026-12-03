// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

self.onmessage = async ({ data: { bindingsUrl, snapshot, preview, qa } }) => {
  try {
    const bindings = new URL(bindingsUrl);
    const expected = new URL('./runebender_browser.js', self.location.href);
    if (bindings.origin !== expected.origin || bindings.pathname !== expected.pathname) {
      throw new Error('The font compiler worker requires its own same-origin Wasm loader');
    }
    const { default: init, compile_export, check_google_fonts } = await import(bindings.href);
    await init();
    const bytes = qa ? check_google_fonts(snapshot) : compile_export(snapshot, preview);
    self.postMessage({ bytes }, [bytes.buffer]);
  } catch (error) {
    self.postMessage({ error: String(error?.message ?? error) });
  }
};

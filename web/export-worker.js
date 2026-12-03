// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

let ready;

async function initialize(bindingsUrl) {
  const bindings = new URL(bindingsUrl);
  const expected = new URL('./runebender_browser.js', self.location.href);
  if (bindings.origin !== expected.origin || bindings.pathname !== expected.pathname) {
    throw new Error('The font compiler worker requires its own same-origin Wasm loader');
  }
  const { default: init, compile_export, check_google_fonts } = await import(bindings.href);
  await init();
  return { compile_export, check_google_fonts };
}

self.onmessage = async ({ data: { id, operation, bindingsUrl, snapshot } }) => {
  let bindings;
  try {
    bindings = await (ready ??= initialize(bindingsUrl));
  } catch (error) {
    self.postMessage({ id, error: String(error?.message ?? error), fatal: true });
    return;
  }
  try {
    const bytes = operation === 'qa'
      ? bindings.check_google_fonts(snapshot)
      : bindings.compile_export(snapshot, operation);
    self.postMessage({ id, bytes }, [bytes.buffer]);
  } catch (error) {
    self.postMessage({ id, error: String(error?.message ?? error) });
  }
};

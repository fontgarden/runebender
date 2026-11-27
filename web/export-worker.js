// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

self.onmessage = async ({ data: { bindingsUrl, snapshot } }) => {
  try {
    const { default: init, compile_export } = await import(bindingsUrl);
    await init();
    const bytes = compile_export(snapshot);
    self.postMessage({ bytes }, [bytes.buffer]);
  } catch (error) {
    self.postMessage({ error: String(error?.message ?? error) });
  }
};

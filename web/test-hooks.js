// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Inserted into the Playwright site's app module after editor initialization.
Object.assign(window.runebender, {
  openFiles: (ufoName, files) => {
    const error = editor.open_bundle(ufoName, bundle(files));
    if (!error) recovery.newDocument();
    schedule();
    return error;
  },
  saveFiles: () => { const bytes = editor.save_bundle(false); return bytes.length ? unbundle(bytes) : null; },
  saved: () => { editor.host_result('save', true, ''); schedule(); },
});

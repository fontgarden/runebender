// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

let ready;
let qaReady;

async function initialize(bindingsUrl) {
  const bindings = new URL(bindingsUrl);
  const expected = new URL('./runebender_browser.js', self.location.href);
  if (bindings.origin !== expected.origin || bindings.pathname !== expected.pathname) {
    throw new Error('The font compiler worker requires its own same-origin Wasm loader');
  }
  const {
    default: init,
    compile_export,
    check_google_fonts,
    finish_google_fonts_qa,
  } = await import(bindings.href);
  await init();
  return { compile_export, check_google_fonts, finish_google_fonts_qa };
}

async function initializeQaWorker() {
  const qaUrl = new URL(`./runebender_qa_worker.js?v=${fontspectorVersion}`, self.location.href);
  const module_or_path = new URL(`./runebender_qa_worker_bg.wasm?v=${fontspectorVersion}`, self.location.href);
  const { default: init, inspect_fontspector } = await import(qaUrl.href);
  await init({ module_or_path });
  return { inspect_fontspector };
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
    let bytes;
    if (operation === 'qa') {
      const stageBytes = bindings.check_google_fonts(snapshot);
      const stage = JSON.parse(new TextDecoder().decode(stageBytes));
      if (stage.fontspector) {
        try {
          const qa = await (qaReady ??= initializeQaWorker());
          const findingsBytes = qa.inspect_fontspector(
            stage.fontspector.profile,
            stage.fontspector.filename,
            new Uint8Array(stage.fontspector.bytes),
          );
          bytes = bindings.finish_google_fonts_qa(stageBytes, findingsBytes, undefined);
        } catch (error) {
          bytes = bindings.finish_google_fonts_qa(
            stageBytes,
            undefined,
            String(error?.message ?? error),
          );
        }
      } else {
        bytes = bindings.finish_google_fonts_qa(stageBytes, undefined, undefined);
      }
    } else {
      bytes = bindings.compile_export(snapshot, operation);
    }
    self.postMessage({ id, bytes }, [bytes.buffer]);
  } catch (error) {
    self.postMessage({ id, error: String(error?.message ?? error) });
  }
};

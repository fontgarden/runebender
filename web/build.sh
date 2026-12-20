#!/bin/sh
# Build the real Xilem widget tree for the browser; desktop dependencies stay untouched.
set -eu
cd "$(dirname "$0")/.."
# Validate tracked pins and generate the adapter and demo source bundle under web/target.
# Pin updates are explicit: python3 web/prepare.py --update-pins
python3 web/prepare.py
PROTOC=$(python3 scripts/locked_protoc.py)
export PROTOC
# Vello CPU selects its SIMD pipeline at compile time on WebAssembly.
case "${1:-}" in
  ""|--gpu) set -- --features gpu ;;
  --cpu) set -- ;;
  *) echo "Usage: $0 [--gpu|--cpu]" >&2; exit 2 ;;
esac
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-C target-feature=+simd128" cargo build --manifest-path web/Cargo.toml --locked --target wasm32-unknown-unknown --release "$@"
bindgen_tool=${RUNEBENDER_WASM_BINDGEN:-wasm-bindgen}
if [ "$("$bindgen_tool" --version)" != 'wasm-bindgen 0.2.127' ]; then
  echo 'This lockfile needs wasm-bindgen-cli 0.2.127. Set RUNEBENDER_WASM_BINDGEN to that executable.' >&2
  exit 1
fi
optimize_wasm() {
  wasm_file=$1
  shift
  if [ "${RUNEBENDER_WASM_OPT:-auto}" = "none" ]; then
    return
  fi
  opt_tool=${RUNEBENDER_WASM_OPT:-wasm-opt}
  if ! command -v "$opt_tool" >/dev/null 2>&1; then
    if [ -n "${RUNEBENDER_WASM_OPT:-}" ]; then
      echo "RUNEBENDER_WASM_OPT executable not found: $opt_tool" >&2
      exit 1
    fi
    echo "warning: wasm-opt not found on PATH; skipping Wasm size optimization" >&2
    return
  fi
  "$opt_tool" -Oz \
    --enable-bulk-memory \
    --enable-nontrapping-float-to-int \
    --enable-sign-ext \
    --enable-mutable-globals \
    --enable-reference-types \
    --enable-multivalue \
    "$@" \
    "$wasm_file" -o "${wasm_file}.opt"
  mv "${wasm_file}.opt" "$wasm_file"
}

"$bindgen_tool" web/target/wasm32-unknown-unknown/release/runebender_browser.wasm --target web --out-dir web/pkg
optimize_wasm web/pkg/runebender_browser_bg.wasm --enable-simd
# Build the lazy-loaded Fontspector QA Wasm worker separately so the main editor bundle stays lean.
cargo build --manifest-path web/qa-worker/Cargo.toml --locked --target wasm32-unknown-unknown --release
"$bindgen_tool" web/qa-worker/target/wasm32-unknown-unknown/release/runebender_qa_worker.wasm --target web --out-dir web/pkg
optimize_wasm web/pkg/runebender_qa_worker_bg.wasm
cp web/runtime/recovery.js web/pkg/recovery.js
# The website versions the generated loader by content. Include the helper's version in it
# so a recovery-only update also gets a new loader and a fresh helper request.
recovery_hash=$(python3 -c 'import hashlib, pathlib; print(hashlib.sha256(pathlib.Path("web/runtime/recovery.js").read_bytes()).hexdigest()[:16])')
printf '\nexport { fontRecovery } from "./recovery.js?v=%s";\n' "$recovery_hash" >> web/pkg/runebender_browser.js
cp web/runtime/export-worker.js web/pkg/export-worker.js
# Keep the lazy loader and Wasm on the same revision when the editor is cached.
qa_hash=$(python3 -c 'import hashlib, pathlib; p = pathlib.Path("web/pkg"); print(hashlib.sha256((p / "runebender_qa_worker.js").read_bytes() + (p / "runebender_qa_worker_bg.wasm").read_bytes()).hexdigest()[:16])')
printf '\nconst fontspectorVersion = "%s";\n' "$qa_hash" >> web/pkg/export-worker.js
worker_hash=$(python3 -c 'import hashlib, pathlib; print(hashlib.sha256(pathlib.Path("web/pkg/export-worker.js").read_bytes()).hexdigest()[:16])')
printf '\nexport const exportWorkerUrl = new URL("./export-worker.js?v=%s", import.meta.url);\nexport const bindingsUrl = import.meta.url;\n' "$worker_hash" >> web/pkg/runebender_browser.js
cp web/runtime/accessibility.js web/pkg/accessibility.js
access_hash=$(python3 -c 'import hashlib, pathlib; print(hashlib.sha256(pathlib.Path("web/runtime/accessibility.js").read_bytes()).hexdigest()[:16])')
printf '\nexport { accessibilityBridge } from "./accessibility.js?v=%s";\n' "$access_hash" >> web/pkg/runebender_browser.js

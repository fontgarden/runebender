# Evaluate agent edits

Three single-turn editing tasks use the synthetic UFO and Designspace fixtures in `tests/fixtures`.
Each trial loads a fresh project, introduces one defect in memory, captures the glyph and relevant reference data, stages the agent's JSON operations with revision guards, and measures the result.
Both the offline mock agent and the opt-in model benchmark use the same trials and scorer.

| Trial | Passing result |
| --- | --- |
| Whitespace ink | The Universal Fontspector `whitespace_ink` check changes from fail to pass on the compiled Core Regular font, the QA delta contains no regressions, and the space glyph returns to its original state. |
| Arabic mark placement | The collision detector finds contact between beh and fatha placed from their attachment anchors before repair and no contact after repair, with the base outlines, advance and other anchors preserved and the mark centered in the target height range. |
| Master correspondence | The Bold O in Core restores its original contour direction, point order, stable identities and geometry after a seeded reversal and start-point rotation, and its structure interpolates with Regular. |

The total is the number of passing trials out of three.
Each trial supplies its target glyph, context, and the allowed operations schema.
The Arabic trial tests anchor-based placement of one base and mark.
The benchmark assesses edits submitted as JSON in one model turn.

## Run offline

Set up the [native test prerequisites](../CONTRIBUTING.md#native-test-prerequisites), then run the offline mock.

```sh
export CARGO_BUILD_JOBS=2
export PROTOC="$(python3 scripts/locked_protoc.py)"
cargo test --locked --test ai_evals
```

## Run a model

Set `RUNEBENDER_EVAL_MODEL` to the exact identifier your provider accepts.
For a hosted Gemini Pro or Flash model, supply your own API key and enable the Gemini provider for this run.
The driver sends the synthetic trial data and operation schema to Google's chat completions endpoint.

```sh
export RUNEBENDER_EVAL_MODEL='your-gemini-model-id'
RUNEBENDER_EVAL_PROVIDER=gemini cargo test --locked --test ai_evals live_model -- --ignored --nocapture
```

The driver reads `GEMINI_API_KEY` from the environment for Gemini.
For a local Gemma 3 or Gemma 4 instruction model, start its llama.cpp server and set the model identifier or alias.

```sh
export RUNEBENDER_EVAL_MODEL='your-local-model-alias'
RUNEBENDER_EVAL_PROVIDER=local RUNEBENDER_EVAL_PORT=8080 cargo test --locked --test ai_evals live_model -- --ignored --nocapture
```

The local provider sends requests to the loopback interface and uses port 8080 by default.
Both drivers use Python 3's standard library and request temperature zero.
Provider implementations can still produce different answers across runs.
Record the commit, full model identifier or local weights and quantization, and the printed JSON report, which includes the score, per-trial measurements, and wall-clock time including engine evaluation.
A model or provider error counts as a failed trial, and an incomplete score makes the test exit unsuccessfully.
See the [Gemini compatibility API](https://ai.google.dev/gemini-api/docs/openai) and [llama.cpp server reference](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) for provider configuration.

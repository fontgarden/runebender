# Local model packages

The native Brush panel can discover compatible local checkpoints, select one, and run **Draft with Virtua** without overwriting the source glyph.
Use **Open folder** to reveal the library and **Refresh** after adding a package.
The Brush library defaults to `~/runebender/models` and the graph and chat model root defaults to `~/Runebender/models`.
To share a directory on a case-sensitive filesystem, set both `RUNEBENDER_MODELS_DIR` (Brush) and `RUNEBENDER_MODELS` (graph and chat) to that path.

## A model package

Each model gets its own folder, named with letters, digits, hyphens or underscores:

```text
models/
  runtime.json
  virtua-12m-v1/
    manifest.json
    config.json
    vocab.txt
    weights.safetensors
```

The manifest identifies the supported adapter:

```json
{"name":"Virtua 12M v1", "format":"virtua-sketch-v1"}
```

`Virtua 12M v1` is the name of this installed package; its copied training checkpoint is recorded as FontGarden `clean1` in `source-receipt.json`.
Copy the three checkpoint files together from the same trained run.
Do not mix vocabularies, configurations and weights from different runs.
The current adapter supports the installed Virtua sketch architecture and tokenizer, not arbitrary Hugging Face weights.
Inference validates the checkpoint and retains its hashes with the candidate.
A discovered package marked Ready has the required files and an installed runtime; inference and drawing quality still require testing.

## Installed runtime

Model folders contain data, not commands to execute.
The host's `runtime.json` points to the separately installed, trusted FontGarden environment:

```json
{"repository":"/absolute/path/to/font-garden-lab"}
```

That repository must contain `glyphlab` and `.venv/bin/python` with its inference dependencies installed.
The existing adapter also checks `~/.cargo/bin/img2bez` for provenance, while the model input uses Runebender's calibrated Rust tracer.
This is not yet an automatic runtime installer.
`RUNEBENDER_SKETCH_REPOSITORY` overrides the configured runtime; legacy requests without a selected package can still use `RUNEBENDER_SKETCH_CHECKPOINT`.
Model copying leaves FontGarden's training and development files unchanged.

## Drawing and review

Select the intended Arabic occurrence in Text, switch to Brush, draw temporary ink, and choose an approved reference and rationale.
Choose a ready local model and **Draft with Virtua**.
Identity strength follows the Web control, from 0 to 1.5.
Each draft runs one sample with temperature 0 and seed 0, so the same ink gives the same draft; its score is not visual approval.
The optional Unicode hint is explicit conditioning, not an edit to the glyph's encoding.
For example, a medial kaf experiment may explicitly use `0643`; a contextual glyph may have no source Unicode and may not exist in the checkpoint's name vocabulary.
The model does not consume the selected green reference at inference; that reference supports grading guards and human review.

Check status, open the comparison, run the matched proofs, and inspect the candidate before Apply.
Retry retains whether the previous request was plain tracing or Virtua inference.
No model result is automatically approved or graded green.
Keep the sketch, settings, model identity, output and visual feedback when recording failures for future training.

## Chat model folders

A chat model folder holds one `.gguf` file, and may hold a `model.json` with the server's defaults for that model:

```json
{"thinking":false, "temperature":0.7, "top_p":0.8, "top_k":20, "min_p":0, "presence_penalty":1.5}
```

`context` sets the prompt size in tokens and `template_kwargs` is an object passed to the chat template, such as `{"reasoning_effort":"low"}`. Each model family publishes its own sampling values; the file holds the ones for its model.

## Vision

A chat model sees the proof images when its folder also holds its vision
projector, a `mmproj*.gguf` from the same model repository (about 1 GB). The
editor's own server and the shared router both find it by name. Qwen 3.6 and
Gemma 4 have projectors; gpt-oss has none.

## Gemma 3 and Gemma 4

Use an instruction-tuned Gemma 3 4B or Gemma 4 E4B GGUF and the matching image projector.
For the editor-managed Gemma 4 server, place the files in a folder with this layout.

```text
~/Runebender/models/gemma-4-e4b/
  gemma-4-E4B-Q4_K_M.gguf
  mmproj-F16.gguf
  model.json
```

Start with the following `model.json` sampling preset.
Google recommends these values for Gemma 4, and they give you a starting point for testing a Gemma 3 quantization.
[Gemma 4 best practices](https://github.com/google-gemma/docs/blob/main/docs/get-started/best-practices.md)
[Gemma 3 4B model card](https://huggingface.co/google/gemma-3-4b-it)

```json
{"temperature": 1.0, "top_p": 0.95, "top_k": 64}
```

For the shared router described below, put the corresponding options in `~/Runebender/models/presets.ini`.

```ini
[gemma-4-e4b]
temp = 1.0
top-p = 0.95
top-k = 64
```

Use the `runebender-google-fonts-qa` skill to check the live font, review proof images, and verify the designer-approved edits.
[Gemini CLI and Antigravity setup](ANTIGRAVITY.md#gemini-cli-and-proof-files)

## Ollama

If you already run Ollama locally, point Runebender at its OpenAI-compatible endpoint and set the exact installed model name from `ollama list`.
[Ollama API documentation](https://docs.ollama.com/api/openai-compatibility)

```sh
export RUNEBENDER_CHAT_ENDPOINT=http://127.0.0.1:11434/v1
export RUNEBENDER_CHAT_MODEL=gemma4:e4b
runebender
```

Select a model that supports both image input and tool calls to use the full proof workflow.

## Voice input

The Chat panel's Talk button records a spoken request and puts the words in
the text field for you to check before sending. It needs whisper.cpp's
`whisper-server` (`brew install whisper.cpp`, or set `RUNEBENDER_WHISPER_SERVER`)
and a speech model: a whisper.cpp `ggml-*.bin` saved as `model.bin` in a model
folder whose name starts with `whisper`, for example
`~/Runebender/models/whisper-small/model.bin` from
<https://huggingface.co/ggerganov/whisper.cpp>. `RUNEBENDER_WHISPER_MODEL` names a
model file directly. The button is absent until both are found.

Homebrew's `llama.cpp` and `whisper.cpp` share one `ggml` formula. Installing
or upgrading either can move `ggml` to a version the other was not built
against, and the other then aborts while loading a model (`GGML_ASSERT`).
Upgrade both together: `brew upgrade llama.cpp whisper.cpp`.

## One server for every local agent

`llama-server` in router mode serves every chat model folder under the
model root to Runebender and to a coding agent such as Pi or Hermes at the
same time, loading a model the first time it is asked for by name, so each
model is in memory once:

    llama-server --models-dir ~/Runebender/models --models-preset ~/Runebender/models/presets.ini --port 8080

`presets.ini` holds each model's server settings, one `[folder-name]`
section per model with llama-server arguments as keys; it carries the same
values as the folders' `model.json` files. When that server is running on port 8080 and lists the model picked in
the Chat panel, the panel uses it instead of starting its own server; no
setting is needed. `RUNEBENDER_CHAT_ENDPOINT` and `RUNEBENDER_CHAT_MODEL`
still name any other server explicitly.

# Runebender scripts

- [release/](release/) packages macOS builds, prepares updates, and creates release artifacts.
  Start with the [release runbook](../docs/RELEASING.md).
- [locked_protoc.py](locked_protoc.py) locates the protobuf compiler pinned by Cargo.
- [ui_proof_sheet.py](ui_proof_sheet.py) builds visual proof sheets for the editor.
- [font_corpus.py](font_corpus.py) checks [pinned Google Fonts sources](../docs/guides/GOOGLE-FONTS-CORPUS.md) with fontc and Fontspector.
- [upstream/](upstream/) contains the upstream contribution helper.

Run the release script tests from the repository root with `python3 -m unittest discover -s scripts/release`.

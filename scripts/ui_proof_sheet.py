# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Capture the native editor and measured layouts in three built-in themes."""

import argparse
import difflib
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
VIEWS = {
    "overview": {},
    "qa": {"EXPAND": "Google Fonts QA", "COLLAPSED": "Glyph,Font Info,Dimensions,Layers"},
    "export": {"EXPORT": "1"},
    "editor": {"GLYPH": "zero", "SELECTALL": "1", "EXPAND": "Coordinates"},
    "proof": {"GLYPH": "zero", "PROOF_VIEW": "text"},
    "chat": {"RAIL": "chat", "CHAT_SAMPLE": "busy"},
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, help="use an already built native binary")
    args = parser.parse_args()
    magick = shutil.which("magick")
    if not magick:
        parser.error("ImageMagick 7 (magick) is required for the contact sheet")
    binary = args.binary
    if binary is None:
        env = os.environ.copy()
        env["CARGO_BUILD_JOBS"] = "2"
        env["PROTOC"] = subprocess.check_output(
            ["python3", "scripts/locked_protoc.py"], cwd=ROOT, text=True
        ).strip()
        subprocess.run(["cargo", "build", "--locked", "--bin", "runebender"], cwd=ROOT, env=env, check=True)
        metadata = subprocess.check_output(["cargo", "metadata", "--locked", "--format-version=1", "--no-deps"], cwd=ROOT)
        binary = Path(json.loads(metadata)["target_directory"]) / "debug" / "runebender"
    binary = binary.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    images = []
    env = {key: value for key, value in os.environ.items() if not key.startswith("RUNEBENDER_")}
    gray_layouts = {}
    for theme in ("gray", "dark", "light"):
        for name, settings in VIEWS.items():
            image = output / f"{theme}-{name}.png"
            options = dict(settings, THEME=theme, PANEL_LAYOUT="1", SCREENSHOT=str(image))
            launch = {f"RUNEBENDER_{key}": value for key, value in options.items()}
            subprocess.run([binary, ROOT / "tests/fixtures/core/Core.designspace"], env=env | launch, check=True)
            layout = json.loads(image.with_suffix(".json").read_text())
            if layout["theme"] != theme:
                raise ValueError(f"{image.name} resolved theme {layout['theme']!r}")
            del layout["theme"]
            lines = json.dumps(layout, indent=2, sort_keys=True).splitlines(keepends=True)
            if theme == "gray":
                gray_layouts[name] = lines
            else:
                diff = difflib.unified_diff(gray_layouts[name], lines, f"gray-{name}", f"{theme}-{name}")
                image.with_suffix(".diff").write_text("".join(diff))
            images.append(image)
    subprocess.run([magick, "montage", *images, "-set", "label", "%t", "-font", str(ROOT / "assets/fonts/VirtuaGrotesk-Regular.ttf"),
                    "-tile", "6x3", "-geometry", "360x240+3+3", output / "contact-sheet.png"], check=True)


if __name__ == "__main__":
    main()

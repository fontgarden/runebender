# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Compare pinned Google Fonts sources in isolated directories. See docs/guides/GOOGLE-FONTS-CORPUS.md."""

import argparse
import hashlib
import itertools
import json
from pathlib import Path
import shutil
import subprocess
import urllib.request
import zipfile

import uharfbuzz as hb
from fontTools.ttLib import TTFont
from openstep_plist import loads


def prepare(row, cache, root, fetch):
    artifact = cache / row["artifact"]
    repo = row["repository"].removeprefix("https://github.com/")
    ref = row["revision"]
    archive = artifact.suffix == ".zip"
    if fetch and not artifact.exists():
        url = (f"https://codeload.github.com/{repo}/zip/{ref}" if archive else
               f"https://raw.githubusercontent.com/{repo}/{ref}/{row['path']}")
        with urllib.request.urlopen(url, timeout=120) as src, artifact.open("xb") as dst:
            shutil.copyfileobj(src, dst)
    with artifact.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != row["sha256"]:
            raise ValueError(f"wrong digest for {artifact}")
    target = Path(row["path"])
    if not archive:
        (root / target).parent.mkdir(parents=True)
        shutil.copyfile(artifact, root / target)
    else:
        with zipfile.ZipFile(artifact) as z:
            for member in z.infolist():
                rel = Path(*Path(member.filename).parts[1:])
                if member.is_dir() or not rel.is_relative_to(target.parent) or ".." in rel.parts:
                    continue
                if target.suffix == ".glyphspackage" and not rel.is_relative_to(target):
                    if rel.parent != target.parent:
                        continue
                dest = root / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                with z.open(member) as src, dest.open("xb") as dst:
                    shutil.copyfileobj(src, dst)
    return target


def run(work, name, *cmd, accepted=(0,)):
    with (work / (name + ".log")).open("wb") as log:
        result = subprocess.run(cmd, cwd=work, stdout=log, stderr=subprocess.STDOUT, timeout=600)
    return result.returncode in accepted


def inspect(work, label, binary):
    report = work / f"{label}.json"
    if not run(work, label + "-qa", "fontspector", "-J", "1", "-p", "googlefonts", "--skip-network",
               "--json", report, binary, accepted=(0, 1)):
        raise RuntimeError(f"Fontspector failed for {label}")
    results = json.loads(report.read_text())["results"]
    checks = [c for sections in results.values() for checks in sections.values() for c in checks]
    if not checks or any(c["worst_status"] == "ERROR" for c in checks):
        raise RuntimeError(f"incomplete QA for {label}")
    return sorted({c["check_id"] for c in checks if c["worst_status"] == "FAIL"})


def axes(font):
    return {a.axisTag: [a.minValue, a.defaultValue, a.maxValue] for a in font["fvar"].axes}


SAMPLES = (
    "AVATAR", "office", "To Wa fi", "0123456789", "Árbol", "á", "שָׁלוֹם", "שלום",
    "السَّلَامُ", "لا", "Привет", "Αθήνα", "क", "कर्म", "हिन्दी", "ภาษาไทย", "ข", "ا", "سلام",
    "あいうえお", "アイウエオ", "がぎぐ パピプ",
)


def shaping(before, after):
    """Compare layout metrics at explicit locations, independent of production glyph names."""
    def shape(font, text, location, features):
        font.set_variations(location)
        buffer = hb.Buffer()
        buffer.add_str(text)
        buffer.guess_segment_properties()
        hb.shape(font, buffer, features)
        return [(i.cluster, i.codepoint == 0, p.x_advance, p.y_advance, p.x_offset, p.y_offset)
                for i, p in zip(buffer.glyph_infos, buffer.glyph_positions, strict=True)]

    fonts = [hb.Font(hb.Face(Path(t.reader.file.name).read_bytes())) for t in (before, after)]
    # A default digit run misses kerning introduced by tabular alternates.
    probes = [(text, {}) for text in SAMPLES] + [("74", {"tnum": True, "kern": True})]
    cmap = before.getBestCmap()
    samples = [(text, opts) for text, opts in probes if all(ord(c) in cmap for c in text)]
    changes = []
    for index in range(3):
        location = {tag: values[index] for tag, values in axes(before).items()}
        for sample, features in samples:
            if shape(fonts[0], sample, location, features) != shape(fonts[1], sample, location, features):
                changes.append({"text": sample, "location": location, "features": features})
    return {"total": len(samples) * 3, "changed": changes}


def instances(font):
    return [instance.coordinates for instance in font["fvar"].instances]


def only_requested_edit(before, after, glyph):
    """Check every same-version Glyphs record, ignoring formatting and dictionary order."""
    if before.suffix == ".designspace":
        return before.read_bytes() == after.read_bytes()
    if before.is_dir():
        def files(root):
            return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        a, b = files(before), files(after)
        if a.keys() != b.keys():
            return False
        changed = [key for key in a if a[key] != b[key]]
        if len(changed) != 1:
            return False
        before, after = before / changed[0], after / changed[0]
    a, b = (loads(p.read_text(), use_numbers=True) for p in (before, after))
    if before.suffix == ".glyphs":
        if a.get(".formatVersion", 2) != b.get(".formatVersion", 2):
            return False
        if a.get(".formatVersion", 2) == 2:
            # Legacy Unicode scalars such as 0041 can be quoted on save.
            # Preserve the leading zeros on both sides, including hex-only digits.
            a, b = (loads(p.read_text(), use_numbers=False) for p in (before, after))
        original, edited = (next(g for g in doc["glyphs"] if g["glyphname"] == glyph)
                            for doc in (a, b))
    else:
        original, edited = a, b
    if original["glyphname"] != glyph:
        return False
    changed = 0
    for x, y in zip(original["layers"], edited["layers"], strict=True):
        if x.get("width") != y.get("width"):
            if y.get("width") not in (777, "777", "777.0"):
                return False
            x["width"] = y["width"]
            changed += 1
    return changed == 1 and a == b


def changed_widths(before, after):
    # Probe every corner plus the default and mixed default/extreme coordinates.
    limits = axes(before)
    cmap = before.getBestCmap()
    changed = set()
    for values in itertools.product(*(set(v) for v in limits.values())):
        location = dict(zip(limits, values))
        x, y = (t.getGlyphSet(location=location) for t in (before, after))
        for name in set(cmap.values()):
            if abs(x[name].width - y[name].width) > 0.01:
                changed.add(name)
    return sorted(changed)


def test(row, args, result):
    work = args.out / row["family"]
    work.mkdir()
    original = work / "original"
    target = prepare(row, args.cache, original, args.fetch)
    source = original / target
    edited = work / "edited"
    shutil.copytree(original, edited)
    (work / "config.yaml").write_text(f"sources: [original/{target}]\nbuildStatic: false\n")
    def compile_source(label, path):
        out = work / label
        out.mkdir()
        binary = out / row["filename"]
        if run(work, label, "fontc", path, "-b", work / (label + "-build"), "-o", binary):
            result[label] = inspect(work, label, binary)
            return TTFont(binary)
        return None

    base = compile_source("reference", source)
    result["reopened"] = run(work, "edit", args.bin / "examples/corpus_edit",
                             "--edit-copy", edited / target, row["glyph"])
    after = compile_source("rebuilt", edited / target) if result["reopened"] else None
    native = None
    if run(work, "export", args.bin / "runebender", "--json", "export",
           "--config", "config.yaml", "--out", "native"):
        [export] = (work / "native").rglob("*.ttf")
        # Use identical filenames to avoid confounding checks with path differences.
        candidate = work / "candidate" / row["filename"]
        candidate.parent.mkdir()
        shutil.copyfile(export, candidate)
        result["native"] = inspect(work, "native", candidate)
        native = TTFont(candidate)
        result["native_axes"] = axes(native)
    validate(row, result, work, source, edited / target, base, after, native)


def validate(row, result, work, source, saved, base, after, native):
    if base is None:
        expected = {"fraunces": "duplicate field `axis`", "worksans": "Udieresis.titl.BRACKET.137"}
        if row["family"] not in expected or expected[row["family"]] not in (work / "reference.log").read_text():
            raise RuntimeError("unexpected fontc baseline failure")
        result["status"] = "baseline unavailable"
        return
    result["reference_axes"] = axes(base)
    result["status"] = "failed"
    if native is not None:
        result["native_shaping"] = shaping(base, native)
        result["new_native_checks"] = sorted(set(result["native"]) - set(result["reference"]))
    if (native is None or axes(native) != axes(base) or instances(native) != instances(base)
            or set(native.getBestCmap()) != set(base.getBestCmap())
            or "googlefonts/use_typo_metrics" in result["new_native_checks"]):
        return
    if (after is None or axes(after) != axes(base) or instances(after) != instances(base)
            or after.getBestCmap() != base.getBestCmap()):
        return
    result["rebuilt_shaping"] = shaping(base, after)
    if any(row["character"] not in c["text"] for c in result["rebuilt_shaping"]["changed"]):
        return
    result["source_preserved"] = only_requested_edit(source, saved, row["glyph"])
    if result["source_preserved"] is False:
        return
    result["width_changes"] = changed_widths(base, after)
    expected = base.getBestCmap()[ord(row["character"])]
    if result["width_changes"] != [expected]:
        return
    if set(result["rebuilt"]) - set(result["reference"]):
        return
    result["status"] = "passed"


def exercise(row, args):
    """Use a fresh copy so combined edits cannot affect the width control."""
    work = args.out / row["family"] / "operations"
    work.mkdir(parents=True)
    root = work / "working"
    source = root / prepare(row, args.cache, root, args.fetch)
    report = work / "operations.json"
    with report.open("wb") as out, (work / "edit.log").open("wb") as log:
        process = subprocess.run(
            [args.bin / "examples/corpus_edit", "--exercise", source, row["glyph"]],
            cwd=work, stdout=out, stderr=log, timeout=600,
        )
    operations = json.loads(report.read_text()) if report.stat().st_size else {}
    result = {"operations": operations, "exercise_status": "edit failed"}
    if process.returncode or not operations:
        return result
    binary = work / row["filename"]
    if not run(work, "compile", "fontc", source, "-b", work / "build", "-o", binary):
        result["exercise_status"] = "rebuild failed"
        return result
    # Reopening the source in our own parser cannot prove that the feature compiled.
    font = TTFont(binary)
    gpos = font["GPOS"].table if "GPOS" in font else None
    features = gpos.FeatureList.FeatureRecord if gpos and gpos.FeatureList else []
    if not any(record.FeatureTag == "RBqa" and record.Feature.LookupCount for record in features):
        result["exercise_status"] = "feature missing"
        return result
    if ord(row["character"]) not in font.getBestCmap():
        result["exercise_status"] = "character missing"
        return result
    face = hb.Font(hb.Face(binary.read_bytes()))

    def advance(enabled):
        buffer = hb.Buffer()
        buffer.add_str(row["character"])
        buffer.guess_segment_properties()
        hb.shape(face, buffer, {"RBqa": enabled})
        return sum(p.x_advance for p in buffer.glyph_positions)

    result["advance_delta"] = advance(True) - advance(False)
    result["exercise_status"] = "passed" if result["advance_delta"] == 7 else "feature inactive"
    return result


def acceptable(row, result):
    if row["family"] == "fraunces":
        return result["status"] == "baseline unavailable"
    if result["status"] != "passed":
        return False
    return (set(result["new_native_checks"]) <= set(row.get("known_native_failures", []))
            and not result["native_shaping"]["changed"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--bin", type=Path, default=Path("target/debug"))
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("--family", action="append")
    parser.add_argument("--extended", action="store_true", help="include all 50 pinned families")
    parser.add_argument("--exercise", action="store_true", help="also run combined edits and shaping")
    args = parser.parse_args()
    args.bin = args.bin.resolve()
    args.out = args.out.resolve()
    args.out.mkdir(parents=True)
    args.cache.mkdir(exist_ok=True, parents=True)
    rows = json.loads(Path(__file__).with_suffix(".json").read_text())
    if args.family and set(args.family) - {r["family"] for r in rows}:
        parser.error("unknown family")
    failed = False
    with (args.out / "results.jsonl").open("w") as out:
        for row in rows:
            family = row["family"]
            if args.family and family not in args.family:
                continue
            if row.get("extended") and not (args.extended or args.family):
                continue
            result = {"family": family}
            try:
                test(row, args, result)
            except Exception as exc:
                result.update(status="error", error=repr(exc))
            if not acceptable(row, result):
                failed = True
                if result["status"] == "passed":
                    result["status"] = "native regression"
            if args.exercise:
                try:
                    result.update(exercise(row, args))
                except Exception as exc:
                    result.update(exercise_status="error", exercise_error=repr(exc))
                if result["exercise_status"] != "passed":
                    failed = True
                print(family, "exercise", result["exercise_status"], flush=True)
            print(json.dumps(result), file=out, flush=True)
            print(family, result["status"], result.get("error", ""), flush=True)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())

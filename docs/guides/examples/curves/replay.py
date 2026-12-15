# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Replay the synthetic examples in AGENT-CURVES.md with a local Runebender binary."""

import argparse
import json
import plistlib
import shutil
import subprocess
import tempfile
from pathlib import Path
from xml.etree import ElementTree as ET

FIXTURE = Path(__file__).resolve().parents[4] / "tests/fixtures/core/Core-Regular.ufo"


def add_controls(font):
    """Build O variants and open contours for sign and line-join checks."""
    glyphs = font / "glyphs"
    index = glyphs / "contents.plist"
    names = plistlib.loads(index.read_bytes())
    for name, x, y in [("O.kink", 76, 543), ("O.long", 64, 567), ("O.unmarked", 64, 567)]:
        glyph = ET.parse(glyphs / names["O"]).getroot()
        glyph.set("name", name)
        glyph.remove(glyph.find("unicode"))
        handle = glyph.findall("outline/contour")[0][4]
        if (handle.get("x"), handle.get("y")) != ("64", "543"):
            raise ValueError("The Core O fixture has changed")
        handle.attrib.update(x=str(x), y=str(y))
        if name == "O.unmarked":
            for point in glyph.findall(".//point[@smooth]"):
                point.set("smooth", "no")
        names[name] = name + ".glif"
        ET.ElementTree(glyph).write(glyphs / names[name], encoding="utf-8", xml_declaration=True)
    # Reopen the same O with extra nodes, exercising the real reader and agent.
    glyph = ET.parse(glyphs / names["O"]).getroot()
    glyph.set("name", "O.split")
    glyph.remove(glyph.find("unicode"))
    outer = glyph.find("outline/contour")
    pieces = [[complex(float(p.get("x")), float(p.get("y"))) for p in outer[:4]]]
    for _ in range(3):
        pieces = [half for piece in pieces for half in bisect(piece)]
    replacement = []
    for _, first, second, end in pieces:
        for point in (first, second, end):
            replacement.append(ET.Element("point", x=str(point.real), y=str(point.imag)))
        replacement[-1].attrib.update(type="curve", smooth="yes")
    outer[1:4] = replacement
    names["O.split"] = "O.split.glif"
    ET.ElementTree(glyph).write(glyphs / names["O.split"], encoding="utf-8", xml_declaration=True)
    for name, points in {
        "Tight": [(0, 0, "move"), (10, 0, None), (-90, 40, None), (0, 400, "curve")],
        "Cusp": [(0, 0, "move"), (100, 100, None), (0, 100, None), (100, 0, "curve")],
        "Quadratic": [
            (0, 0, "move"),
            (50, 100, None),
            (150, 100, None),
            (200, 0, "qcurve"),
        ],
        "LineZero": [
            (0, 0, "move"),
            (100, 0, "line"),
            (200, 0, None),
            (300, 0, None),
            (400, 100, "curve"),
        ],
        "EqualOpp": [
            (0, 100, "move"),
            (100, 100, None),
            (100, 0, None),
            (200, 0, "curve"),
            (300, 0, None),
            (300, -100, None),
            (400, -100, "curve"),
        ],
    }.items():
        glyph = ET.Element("glyph", name=name, format="2")
        ET.SubElement(glyph, "advance", width="640")
        contour = ET.SubElement(ET.SubElement(glyph, "outline"), "contour")
        for i, (x, y, kind) in enumerate(points):
            point = ET.SubElement(contour, "point", x=str(x), y=str(y))
            if kind:
                point.set("type", kind)
                if 0 < i < len(points) - 1:
                    point.set("smooth", "yes")
        names[name] = name + ".glif"
        ET.ElementTree(glyph).write(glyphs / names[name], encoding="utf-8", xml_declaration=True)
    index.write_bytes(plistlib.dumps(names))


def review(rb, font):
    def call(tool, **args):
        out = subprocess.check_output(
            [rb, "agent", "call", tool, "--font", font, "--args", json.dumps(args)]
        )
        response = json.loads(out)
        if not response["ok"]:
            raise ValueError(response)
        return response["result"]

    def inspect(name, **options):
        report = call("analyze_glyph", glyph=name, at=[96, 350], **options)
        drawing = call("read_glyph", glyph=name, **options)
        if report["revision"] != drawing["revision"]:
            raise ValueError("Analysis and points came from different revisions")
        return {
            "curvature": report["curvature"],
            "nodes": report["nodes"],
            "max_curvature": report["max_curvature"],
            "probe": report["stroke_width"]["probe"],
            "joins": drawing["joins"][1:3],
        }

    examples = {name: inspect(name) for name in ["O", "O.kink", "O.long", "O.unmarked"]}
    original = examples["O"]["curvature"]["reference"]
    split = call("analyze_glyph", glyph="O.split")["curvature"]["reference"]
    if abs(split / original - 1) >= 0.001:
        raise ValueError(f"Reference changed after subdivision: {original} to {split}")
    before = call("read_glyph", glyph="O.long")
    proposal = call(
        "propose_edits",
        task="restore-bowl",
        reason="Restore the known control handle in a disposable copy of the synthetic O.",
        edits=[
            {
                "glyph": "O.long",
                "expected_revision": before["revision"],
                "operations": [{"op": "set_point", "contour": 0, "point": 4, "x": 64, "y": 543}],
            }
        ],
    )
    restored = inspect("O.long", layer=proposal["proposal"]["layer"])
    if (
        restored != examples["O"]
        or call("read_glyph", glyph="O.long")["revision"] != before["revision"]
    ):
        raise ValueError("Recovery readings differ or the foreground changed")

    probes = []
    for glyph in ["O", "H"]:
        for x, y in [(96, 350), (320, 350), (760, 456), (320, 665), (170, 557)]:
            cli = subprocess.check_output(
                [rb, "thickness", font, "--glyph", glyph, "--at", f"{x},{y}", "--json"]
            )
            agent = call("analyze_glyph", glyph=glyph, at=[x, y])["stroke_width"]
            if json.loads(cli) != agent:
                raise ValueError(f"Width reports differ at {glyph} {x},{y}")
            probes.append({"glyph": glyph, **agent["probe"]})
    paths = {
        name: {
            "nodes": call("analyze_glyph", glyph=name)["nodes"],
            "joins": call("read_glyph", glyph=name)["joins"],
        }
        for name in ["LineZero", "EqualOpp"]
    }
    if paths["LineZero"]["nodes"]["g2"] != 1 or paths["EqualOpp"]["nodes"]["g1"] != 1:
        raise ValueError("Expected a flat G2 line join and a G1 reversal")
    for name in ["Tight", "Cusp", "EqualOpp", "Quadratic"]:
        paths.setdefault(name, {})["curvature"] = call("analyze_glyph", glyph=name)["curvature"]
    peak = paths["Tight"]["curvature"]["peak"]
    if abs(peak["t"] - 0.039) > 0.001 or abs(abs(peak["kappa"]) - 4.5857) > 0.001:
        raise ValueError("Missed the tight bend")
    if paths["Cusp"]["curvature"]["unresolved_segments"] != 1:
        raise ValueError("Expected an unresolved cusp")
    implied = paths["Quadratic"]["curvature"]["peak"]
    if implied["at"] != [100, 100] or abs(implied["kappa"] + 0.02) > 1e-8:
        raise ValueError("Incorrect curvature at the implied quadratic point")
    composite = call("analyze_glyph", glyph="Agrave")
    if composite["curvature"]["peak"] is not None or not composite["stroke_width"]["sections"]:
        raise ValueError("Expected component widths and no direct curve peak")
    return {
        "examples": examples,
        "restored": restored,
        "probes": probes,
        "open_paths": paths,
        "reference_after_split": split,
    }


def curvature(points, t):
    """Compute curvature magnitude and speed with complex numbers as planar vectors."""
    a, b, c, d = points
    u = 1 - t
    velocity = 3 * (u * u * (b - a) + 2 * t * u * (c - b) + t * t * (d - c))
    acceleration = 6 * (u * (c - 2 * b + a) + t * (d - 2 * c + b))
    return abs((velocity.conjugate() * acceleration).imag) / abs(velocity) ** 3, abs(velocity)


def bisect(points):
    a, b, c, d = points
    left, mid, right = (a + b) / 2, (b + c) / 2, (c + d) / 2
    u, v = (left + mid) / 2, (mid + right) / 2
    w = (u + v) / 2
    return [(a, left, u, w), (w, v, right, d)]


def sampling(font):
    """Model the original fixed-interval editor rule and compare with an arc-length estimate."""
    glyphs = font / "glyphs"
    filename = plistlib.loads((glyphs / "contents.plist").read_bytes())["O"]
    curves = []
    for contour in ET.parse(glyphs / filename).findall("outline/contour"):
        pts = [complex(float(p.get("x")), float(p.get("y"))) for p in contour]
        pts.append(pts[0])
        curves.extend(pts[i : i + 4] for i in range(0, len(pts) - 1, 3))

    pieces = curves[:1]
    results = []
    for depth in range(4):
        segments = pieces + curves[1:]
        values = sorted(curvature(p, i / 16)[0] for p in segments for i in range(17))
        reference = values[len(values) * 9 // 10]
        # Midpoint quadrature with equal dt. Each sample represents speed times dt.
        weighted = sorted(curvature(p, (i + 0.5) / 2048) for p in segments for i in range(2048))
        remaining = 0.9 * sum(speed for _, speed in weighted)
        for k, speed in weighted:
            remaining -= speed
            if remaining <= 0:
                break
        results.append(
            {
                "pieces": 2**depth,
                "sample_p90": reference,
                "arc_p90": k,
                "left_tooth_px": 20 * curvature(curves[0], 1)[0] / reference,
            }
        )
        pieces = [half for p in pieces for half in bisect(p)]

    tight = [0j, 10 + 0j, -90 + 40j, 400j]
    peaks = {n: max(curvature(tight, i / n)[0] for i in range(n + 1)) for n in [12, 16, 24, 65536]}
    return {"subdivision": results, "peak_by_intervals": peaks}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument(
        "--proof", type=Path, help="Optional new PNG file for the three annotated glyphs"
    )
    args = parser.parse_args()
    if args.proof and args.proof.exists():
        parser.error("Choose a new path for the proof")
    with tempfile.TemporaryDirectory() as tmp:
        font = Path(tmp) / "Review.ufo"
        shutil.copytree(FIXTURE, font)
        add_controls(font)
        result = review(args.binary, font)
        result["sampling"] = sampling(font)
        if args.proof:
            subprocess.run(
                [
                    args.binary,
                    "proof",
                    font,
                    "--glyphs",
                    "O,O.kink,O.long",
                    "--columns",
                    "3",
                    "--annotate",
                    "curvature,continuity",
                    "--out",
                    args.proof,
                ],
                check=True,
                stdout=subprocess.DEVNULL,
            )
        print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Assemble release workflow archives from a commit and a locked Linux build."""

import argparse
from datetime import datetime, timezone
import gzip
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import uuid

from release_io import atomic_output, sha256_stream

ROOT = Path(__file__).resolve().parents[1]
INVENTORIES = ("native", "browser")


def normalize_inventories(output, commit, epoch):
    """Check and normalize the document identity of the Syft lockfile inventories."""
    date = datetime.fromtimestamp(epoch, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    paths = []
    for name in INVENTORIES:
        label = f"runebender-{name}-lockfiles"
        namespace = f"https://github.com/fontgarden/runebender/sbom/{commit}/{name}"
        for suffix in ("spdx", "cdx"):
            path = output / f"{name}.{suffix}.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            if suffix == "spdx":
                if not data.get("spdxVersion", "").startswith("SPDX-2."):
                    raise ValueError(f"{path.name} is not an SPDX 2 document")
                components = data["packages"]
                data["creationInfo"]["created"] = date
                data["documentNamespace"] = namespace
                data["name"] = label
            else:
                if data.get("bomFormat") != "CycloneDX":
                    raise ValueError(f"{path.name} is not a CycloneDX document")
                components = data["components"]
                data["metadata"]["timestamp"] = date
                data["metadata"]["component"]["name"] = label
                data["serialNumber"] = f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, namespace)}"
            if not {"fontc", "norad"}.issubset(package["name"] for package in components):
                raise ValueError(f"{path.name} does not include the locked font dependencies")
            with atomic_output(path) as document:
                document.write((json.dumps(data, sort_keys=True, indent=2) + "\n").encode())
            paths.append(path)
    return paths


def write_source_archive(output, prefix, commit):
    """Archive only tracked release sources at the selected commit."""
    with atomic_output(output) as out, gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0) as zipped:
        with subprocess.Popen(
            ["git", "archive", "--format=tar", f"--prefix={prefix}/", commit],
            cwd=ROOT, stdout=subprocess.PIPE,
        ) as command:
            shutil.copyfileobj(command.stdout, zipped)
            if command.wait() != 0:
                raise ValueError("git archive failed")


def write_binary_archive(output, prefix, entries, epoch):
    """Use stable file order, ownership, permissions and timestamps in a tarball."""
    with atomic_output(output) as out, gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w|", format=tarfile.PAX_FORMAT) as archive:
            for name, path, mode in sorted(entries):
                if path.is_symlink() or not path.is_file():
                    raise ValueError(f"expected a regular file: {path}")
                entry = tarfile.TarInfo(f"{prefix}/{name}")
                entry.size = path.stat().st_size
                entry.mtime = epoch
                entry.mode = mode
                with path.open("rb") as file:
                    archive.addfile(entry, file)


def binary_entries(binary):
    """Include the application, runtime sample sources, and redistribution notices."""
    files = [("runebender", binary, 0o755)]
    for filename in ("LICENSE-APACHE", "LICENSE-MIT", "assets/fonts/VirtuaGrotesk-OFL.txt"):
        path = ROOT / filename
        files.append((path.name, path, 0o644))
    for directory, destination in (
        ("web/licenses/fontspector", "licenses/fontspector"),
        ("assets/font-sources/static-fonts/Shapes.ufo", "static-fonts/Shapes.ufo"),
    ):
        base = ROOT / directory
        for path in base.rglob("*"):
            if path.is_file():
                files.append((f"{destination}/{path.relative_to(base).as_posix()}", path, 0o644))
    return files


def assemble(args):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", args.version):
        raise ValueError("expected a release version")
    if not re.fullmatch(r"[a-f0-9]{40}", args.commit) or args.epoch < 0:
        raise ValueError("expected a full Git commit SHA and a nonnegative source date")
    inventories = normalize_inventories(args.output, args.commit, args.epoch)
    prefix = f"runebender-{args.version}"
    source = args.output / f"{prefix}-source.tar.gz"
    linux = args.output / f"{prefix}-linux-x86_64.tar.gz"
    write_source_archive(source, prefix, args.commit)
    write_binary_archive(linux, f"{prefix}-linux-x86_64", binary_entries(args.binary), args.epoch)
    with atomic_output(args.output / "SHA256SUMS") as checksums:
        for path in sorted([source, linux, *inventories]):
            with path.open("rb") as file:
                digest = sha256_stream(file, path.stat().st_size)
            checksums.write(f"{digest}  {path.name}\n".encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--epoch", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    assemble(parser.parse_args())

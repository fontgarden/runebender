#!/usr/bin/env python3
"""Locate the host protocol compiler in the project's locked Cargo dependencies."""

import argparse
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def host_package():
    """Select the host binary package used by protoc-bin-vendored."""
    system = platform.system()
    if system == "Windows":
        return "protoc-bin-vendored-win32"
    machine = platform.machine().lower()
    arch = {
        "arm64": "aarch_64", "aarch64": "aarch_64",
        "i386": "x86_32", "i486": "x86_32", "i586": "x86_32", "i686": "x86_32",
        "ppc64le": "ppcle_64",
    }.get(machine, machine)
    os_name = {"Linux": "linux", "Darwin": "macos"}.get(system)
    if os_name is None:
        raise ValueError(f"No locked protocol compiler for {system} {machine}. Set PROTOC to a host protoc.")
    return f"protoc-bin-vendored-{os_name}-{arch}"


def locked_protoc():
    """Honor an explicit compiler or return the resolved executable from Cargo metadata."""
    if compiler := os.environ.get("PROTOC"):
        return compiler
    wanted = host_package()
    metadata = json.loads(subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--locked",
            "--features",
            "embedded-fontspector",
            "--format-version",
            "1",
        ],
        cwd=ROOT,
    ))
    package = next((p for p in metadata["packages"] if p["name"] == wanted), None)
    if package is None:
        raise ValueError(f"{wanted} is missing from Cargo metadata. Set PROTOC to a host protoc.")
    directory = Path(package["manifest_path"]).parent
    compiler = directory / "bin" / ("protoc.exe" if os.name == "nt" else "protoc")
    if not compiler.is_file():
        raise FileNotFoundError(compiler)
    return str(compiler)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--github-env", action="store_true", help="Set PROTOC for later CI steps")
    args = parser.parse_args()
    try:
        compiler = locked_protoc()
        if args.github_env:
            with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as output:
                print(f"PROTOC={compiler}", file=output)
        else:
            print(compiler)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))

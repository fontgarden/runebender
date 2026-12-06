# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Bounded reads and atomic updates for release artifacts."""

from contextlib import contextmanager
import hashlib
import os
from pathlib import Path
import tempfile


def sha256_stream(source, limit, destination=None):
    """Hash at most limit bytes, optionally copying the same verified stream."""
    digest = hashlib.sha256()
    remaining = limit
    while chunk := source.read(min(1024 * 1024, remaining + 1)):
        remaining -= len(chunk)
        if remaining < 0:
            raise ValueError(f"release artifact exceeds {limit} bytes")
        digest.update(chunk)
        if destination is not None:
            destination.write(chunk)
    return digest.hexdigest()


@contextmanager
def atomic_output(path: Path):
    """Replace path only after its complete contents have been written and flushed."""
    out = tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}-", delete=False)
    temporary = Path(out.name)
    try:
        with out:
            yield out
            out.flush()
            os.fsync(out.fileno())
        if path.exists():
            temporary.chmod(path.stat().st_mode & 0o777)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)

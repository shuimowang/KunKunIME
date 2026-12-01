"""Prepare the pinned corpus inputs for the desktop grammar. Python 3.11+."""
from __future__ import annotations

import argparse
import bz2
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
from urllib.request import urlopen


MANIFEST = Path(__file__).with_name("desktop-corpora.json")


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@contextmanager
def temporary_output(path: Path):
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=path.name + ".", delete=False) as tmp:
        temp = Path(tmp.name)
    try:
        yield temp
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def source_archive(spec: dict, cache: Path, offline: bool) -> Path:
    target = cache / spec["archive"]
    def verify(path: Path):
        if path.stat().st_size != spec["archiveBytes"] or digest(path) != spec["archiveSha256"]:
            raise ValueError(
                f"Archive differs from the pinned corpus. Supply the original {spec['archive']} "
                f"with SHA-256 {spec['archiveSha256']} in {cache}."
            )
    if target.is_file():
        verify(target)
        return target
    if offline:
        raise FileNotFoundError(f"Place {spec['archive']} in {cache} or omit --offline to download it.")
    with temporary_output(target) as tmp:
        with urlopen(spec["url"], timeout=120) as src, tmp.open("wb") as dst:
            shutil.copyfileobj(src, dst, 1024 * 1024)
        verify(tmp)
    return target


@contextmanager
def sentence_stream(archive: Path, spec: dict):
    if spec["format"] == "tatoeba-tsv-bz2":
        with bz2.open(archive, "rb") as stream:
            yield stream, 2
        return
    if spec["format"] != "leipzig-tar":
        raise ValueError(f"Unknown corpus format {spec['format']}")
    with tarfile.open(archive, "r:gz") as bundle:
        # Read one regular member. Nothing from the archive is unpacked to disk.
        member = bundle.getmember(spec["member"])
        if not member.isfile():
            raise ValueError(f"Expected a regular sentence file at {member.name}")
        with bundle.extractfile(member) as stream:
            yield stream, 1


def prepare(name: str, spec: dict, cache: Path, output: Path, offline: bool):
    archive = source_archive(spec, cache, offline)
    target = output / f"{name}.txt"
    if target.is_file() and digest(target) == spec["textSha256"]:
        return
    with temporary_output(target) as tmp:
        count = 0
        with sentence_stream(archive, spec) as (src, column), tmp.open("wb") as dst:
            for row in src:
                sentence = row.decode("utf-8").rstrip().split("\t", column)[column]
                dst.write(sentence.encode("utf-8") + b"\n")
                count += 1
        if count != spec["sentences"] or digest(tmp) != spec["textSha256"]:
            raise ValueError(f"Unexpected normalized contents of {archive} ({count} sentences)")
    print(f"{target}: {count:,} sentences")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, required=True, help="directory for pinned source archives")
    parser.add_argument("--output", type=Path, required=True, help="directory for normalized UTF-8 sentence files")
    parser.add_argument("--offline", action="store_true", help="require the pinned archives in --cache")
    args = parser.parse_args()
    for directory in (args.cache, args.output):
        directory.mkdir(parents=True, exist_ok=True)
    for key, source in json.loads(MANIFEST.read_text(encoding="utf-8")).items():
        prepare(key, source, args.cache, args.output, args.offline)

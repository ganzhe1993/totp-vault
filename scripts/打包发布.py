#!/usr/bin/env python3
"""Package downloaded build artifacts into release archives and checksums.

Usage: scripts/打包发布.py <input-dir> <output-dir>

<input-dir> holds one directory per artifact, for example
release-input/totp-vault-Linux-amd64/totp-vault. Windows artifacts become
.zip files; every other target becomes a .tar.gz. LICENSE, README.md and
SECURITY.md are included next to the binary, and SHA256SUMS is written to
the output directory.
"""
from __future__ import annotations

import hashlib
import sys
import tarfile
import zipfile
from pathlib import Path

BINARY_NAMES = ("totp-vault", "totp-vault.exe", "totpvault", "totpvault.exe")
EXTRA_FILES = ("LICENSE", "README.md", "SECURITY.md")


def find_binary(folder: Path) -> Path | None:
    for path in sorted(folder.rglob("*")):
        if path.is_file() and path.name in BINARY_NAMES:
            return path
    return None


def add_to_tar(archive: tarfile.TarFile, path: Path, executable: bool = False) -> None:
    info = archive.gettarinfo(str(path), arcname=path.name)
    if executable:
        info.mode = 0o755
    with path.open("rb") as handle:
        archive.addfile(info, handle)


def write_archive(artifact: str, folder: Path, output: Path, repo: Path) -> Path | None:
    binary = find_binary(folder)
    if binary is None:
        print(f"no binary in {folder}", file=sys.stderr)
        return None

    windows = "windows" in artifact.lower() or binary.suffix == ".exe"
    destination = output / (artifact + (".zip" if windows else ".tar.gz"))
    extras = [repo / name for name in EXTRA_FILES if (repo / name).is_file()]

    if windows:
        with zipfile.ZipFile(destination, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.write(binary, binary.name)
            for extra in extras:
                archive.write(extra, extra.name)
    else:
        with tarfile.open(destination, "w:gz") as archive:
            add_to_tar(archive, binary, executable=True)
            for extra in extras:
                add_to_tar(archive, extra)
    return destination


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2

    source = Path(argv[1])
    output = Path(argv[2])
    repo = Path.cwd()
    if not source.is_dir():
        print(f"input directory not found: {source}", file=sys.stderr)
        return 1

    output.mkdir(parents=True, exist_ok=True)
    archives: list[Path] = []
    for folder in sorted(source.iterdir()):
        if not folder.is_dir():
            continue
        archive = write_archive(folder.name, folder, output, repo)
        if archive is not None:
            archives.append(archive)

    if not archives:
        print(f"no archives produced from {source}", file=sys.stderr)
        return 1

    lines = [f"{sha256(path)}  {path.name}" for path in sorted(archives)]
    (output / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="utf-8")
    for line in lines:
        print(line)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

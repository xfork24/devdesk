#!/usr/bin/env python3
"""Create a deterministic release tarball or compare release archive contents."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import stat
import tarfile
import zipfile


def create(source: Path, output: Path) -> None:
    def normalize(member: tarfile.TarInfo) -> tarfile.TarInfo:
        if not (member.isfile() or member.isdir()):
            raise ValueError(f'Unsupported release member: {member.name}')
        member.uid = member.gid = member.mtime = 0
        member.uname = member.gname = ''
        member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
        return member

    with output.open('wb') as raw, gzip.GzipFile(filename='', fileobj=raw, mode='wb', mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode='w', format=tarfile.PAX_FORMAT) as tar:
            tar.add(source, arcname=source.name, filter=normalize)


def contents(path: Path) -> dict:
    members = {}

    def add(name, kind, executable, content=None):
        if name in members:
            raise ValueError(f'Duplicate release archive member: {name}')
        members[name] = [kind, executable, hashlib.file_digest(content, 'sha256').hexdigest() if content else None]

    if path.suffix == '.zip':
        with zipfile.ZipFile(path) as archive:
            for member in archive.infolist():
                mode = member.external_attr >> 16
                if stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR):
                    raise ValueError(f'Unsupported release member: {member.filename}')
                if member.is_dir():
                    add(member.filename, 'directory', False)
                else:
                    with archive.open(member) as data:
                        add(member.filename, 'file', bool(mode & 0o111), data)
    else:
        with tarfile.open(path, 'r:gz') as archive:
            for member in archive:
                if member.isdir():
                    add(member.name, 'directory', False)
                elif member.isfile():
                    with archive.extractfile(member) as data:
                        add(member.name, 'file', bool(member.mode & 0o111), data)
                else:
                    raise ValueError(f'Unsupported release member: {member.name}')
    return members


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=['create', 'compare'])
    parser.add_argument('first', type=Path)
    parser.add_argument('second', type=Path)
    args = parser.parse_args()
    if args.operation == 'create':
        create(args.first, args.second)
        return
    first, second = contents(args.first), contents(args.second)
    if first != second:
        changed = sorted(name for name in first.keys() | second.keys() if first.get(name) != second.get(name))
        parser.exit(1, f'{args.first.name}: changed contents: {", ".join(changed)}\n')
    digest = hashlib.sha256(json.dumps(first, sort_keys=True).encode()).hexdigest()
    with args.first.open('rb') as left, args.second.open('rb') as right:
        identical = hashlib.file_digest(left, 'sha256').digest() == hashlib.file_digest(right, 'sha256').digest()
    result = 'byte-identical' if identical else 'different archive encoding or metadata'
    print(f'{args.first.name}: {digest} ({result})')


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Create a deterministic release tarball or compare release archive contents."""

import argparse
import gzip
import hashlib
import json
import shutil
from pathlib import Path
import stat
import subprocess
import tarfile
import tempfile
import zipfile


def create(source: Path, output: Path) -> None:
    def normalize(member: tarfile.TarInfo) -> tarfile.TarInfo | None:
        # Finder metadata can appear in copied SDK trees in a local checkout.
        if member.isfile() and Path(member.name).name == '.DS_Store':
            return None
        if not (member.isfile() or member.isdir()):
            raise ValueError(f'Unsupported release member: {member.name}')
        member.uid = member.gid = member.mtime = 0
        member.uname = member.gname = ''
        member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
        return member

    # Python 3.15 changed the default compression level. Keep pinned SDK bytes stable.
    with output.open('wb') as raw, gzip.GzipFile(
        filename='', fileobj=raw, mode='wb', mtime=0, compresslevel=9
    ) as compressed:
        with tarfile.open(fileobj=compressed, mode='w', format=tarfile.PAX_FORMAT) as tar:
            tar.add(source, arcname=source.name, filter=normalize)


def unsigned_macos_digest(content) -> str:
    with tempfile.TemporaryDirectory(prefix='devdesk-macos-repro-') as root:
        binary = Path(root) / 'devdesk-host'
        with binary.open('wb') as output:
            shutil.copyfileobj(content, output)
        binary.chmod(0o755)
        subprocess.run(['codesign', '--verify', '--strict', binary], check=True)
        subprocess.run(['codesign', '--remove-signature', binary], check=True)
        with binary.open('rb') as source:
            return hashlib.file_digest(source, 'sha256').hexdigest()


def contents(path: Path, macos_code_signature: bool = False) -> dict:
    members = {}
    host_binary = path.name.removesuffix('.tar.gz') + '/devdesk-host'

    def add(name, kind, executable, content=None):
        if name in members:
            raise ValueError(f'Duplicate release archive member: {name}')
        digest = None
        if content is not None:
            if macos_code_signature and name == host_binary:
                digest = unsigned_macos_digest(content)
            else:
                digest = hashlib.file_digest(content, 'sha256').hexdigest()
        members[name] = [kind, executable, digest]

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
    if macos_code_signature and members.get(host_binary, [None])[0] != 'file':
        raise ValueError(f'{path}: missing macOS Host executable')
    return members


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=['create', 'compare'])
    parser.add_argument('first', type=Path)
    parser.add_argument('second', type=Path)
    parser.add_argument('--macos-code-signature', action='store_true',
                        help='verify and remove the embedded code signature on temporary copies for comparison')
    args = parser.parse_args()
    if args.macos_code_signature and (
        args.operation != 'compare'
        or not all(path.name.startswith('devdesk-core-host-') and path.name.endswith('-apple-darwin.tar.gz')
                   for path in (args.first, args.second))
    ):
        parser.error('--macos-code-signature requires two macOS Host release archives')
    if args.operation == 'create':
        create(args.first, args.second)
        return
    first, second = (contents(path, args.macos_code_signature) for path in (args.first, args.second))
    if first != second:
        changed = sorted(name for name in first.keys() | second.keys() if first.get(name) != second.get(name))
        parser.exit(1, f'{args.first.name}: changed contents: {", ".join(changed)}\n')
    digest = hashlib.sha256(json.dumps(first, sort_keys=True).encode()).hexdigest()
    with args.first.open('rb') as left, args.second.open('rb') as right:
        identical = hashlib.file_digest(left, 'sha256').digest() == hashlib.file_digest(right, 'sha256').digest()
    if identical:
        result = 'byte-identical'
    elif args.macos_code_signature:
        result = 'identical after normalizing verified macOS code-signing and archive metadata'
    else:
        result = 'different archive encoding or metadata'
    print(f'{args.first.name}: {digest} ({result})')


if __name__ == '__main__':
    main()

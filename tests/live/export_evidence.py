#!/usr/bin/env python3
"""Archive a consistent project snapshot and registered artifacts; never copy authentication state."""
import argparse
import gzip
from functools import lru_cache
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import tempfile
import uuid
import zipfile
from contextlib import ExitStack, closing, contextmanager
from datetime import datetime, timezone
from io import BytesIO

SECRET_FIELDS = {'credential_ref', 'credential_reference', 'access_token', 'refresh_token', 'api_key', 'password', 'authorization', 'secret'}
ARTIFACT_DIRECTORIES = {'protocol': 'protocols', 'conversation': 'conversations', 'workflow-outputs': 'deliveries'}

def exported_artifact_path(relative):
    parts = relative.parts
    if len(parts) == 5 and parts[0] == 'artifacts' and parts[3] in ARTIFACT_DIRECTORIES:
        return Path(*parts[:3], ARTIFACT_DIRECTORIES[parts[3]], parts[4])
    return relative

def digest(path):
    result = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            result.update(block)
    return result.hexdigest()

def decode(value):
    if isinstance(value, bytes):
        value = value.decode('utf-8')
    if isinstance(value, str) and value[:1] in ('{', '['):
        try:
            value = json.loads(value)
        except json.JSONDecodeError:
            pass
    return value

def sanitize(value):
    value = decode(value)
    if isinstance(value, dict):
        return {key: '[redacted]' if key.lower() in SECRET_FIELDS else sanitize(item) for key, item in value.items()}
    if isinstance(value, list):
        return [sanitize(item) for item in value]
    return value

def evidence_roots(data, project):
    if not project or any(c not in 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_' for c in project):
        raise ValueError('invalid project identifier')
    base = data.resolve()
    core = base / 'core' if (base / 'core/global.sqlite3').is_file() else base
    root = core
    registry = core / 'domain-packages.sqlite3'
    if registry.is_file():
        with closing(sqlite3.connect(registry.as_uri() + '?mode=ro', uri=True)) as db:
            if db.execute("SELECT 1 FROM sqlite_schema WHERE name='domain_project_storage'").fetchone():
                location = db.execute("SELECT data_root FROM domain_project_storage WHERE project=?",
                                      (project,)).fetchone()
                if location:
                    root = Path(location[0])
    return core, root / 'projects' / project

def packed_artifact(snapshot, project_root, sha256):
    if not snapshot.execute("SELECT 1 FROM sqlite_schema WHERE name='payload_pack_objects'").fetchone():
        return None
    entry = snapshot.execute('SELECT pack,offset,bytes FROM payload_pack_objects WHERE sha256=?', (sha256,)).fetchone()
    if entry is None:
        if not snapshot.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_pack_objects'").fetchone():
            return None
        owner = snapshot.execute("SELECT feature_id FROM feature_pack_objects WHERE sha256=? ORDER BY feature_id LIMIT 1",
                                 (sha256,)).fetchone()
        if owner is None:
            return None
        with zipfile.ZipFile(feature_pack_path(project_root, owner[0])) as container:
            member = container.getinfo('objects/' + sha256)
            if not 0 <= member.file_size <= 64 * 1024 * 1024:
                raise ValueError('invalid Feature artifact length')
            return container.read(member)
    pack, offset, logical = entry
    compressed = pack.startswith('gzip-')
    identity = pack.removeprefix('gzip-')
    if str(uuid.UUID(identity)) != identity or not 0 <= logical <= 64 * 1024 * 1024 or offset < 0:
        raise ValueError('invalid artifact pack extent')
    dirs = (project_root / 'payloads', project_root / 'payloads/packs')
    source = dirs[-1] / (pack + '.pack')
    if source.is_symlink() or any(d.is_symlink() for d in dirs):
        raise ValueError('symlink in artifact pack')
    with ExitStack() as joined:
        if source.is_file():
            stream = joined.enter_context(source.open('rb'))
        else:
            if not snapshot.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_pack_members'").fetchone():
                return None
            row = snapshot.execute(
                "SELECT feature_id FROM feature_pack_members WHERE kind='payload' AND identity=?",
                (pack,),
            ).fetchone()
            if row is None:
                return None
            packed = feature_pack_path(project_root, row[0])
            container = joined.enter_context(zipfile.ZipFile(packed))
            stream = joined.enter_context(container.open(f'payloads/{pack}.pack'))
        stream.seek(offset)
        header = stream.read(8) if compressed else b''
        if compressed and len(header) != 8:
            raise ValueError('truncated pack extent header')
        stored = int.from_bytes(header, 'little') if compressed else logical
        if stored > logical:
            raise ValueError('invalid stored artifact length')
        content = stream.read(stored)
        if len(content) != stored:
            raise ValueError('truncated packed artifact')
    if stored != logical:
        with gzip.GzipFile(fileobj=BytesIO(content)) as decoder:
            content = decoder.read(logical + 1)
    if len(content) != logical:
        raise ValueError('invalid decoded artifact length')
    return content

def feature_pack_path(project_root, feature):
    if str(uuid.UUID(feature)) != feature:
        raise ValueError('invalid Feature pack identity')
    packed = project_root / 'workflows' / (feature + '.pack')
    if packed.is_symlink() or packed.parent.is_symlink():
        raise ValueError('symlink in Feature pack')
    return packed

@contextmanager
def feature_database(snapshot, project_root, feature, *, require_pack=False):
    """Use the exact sealed records after a cut, never a stale hot copy."""
    if not snapshot.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_cuts'").fetchone() or not snapshot.execute(
            'SELECT 1 FROM feature_cuts WHERE feature_id=?', (feature,)).fetchone():
        if require_pack:
            raise ValueError('Missing sealed Feature pack')
        yield snapshot
        return
    expected, = snapshot.execute('SELECT digest FROM feature_archives WHERE feature_id=?', (feature,)).fetchone()
    pack = feature_pack_path(project_root, feature)
    if digest(pack) != expected:
        raise ValueError('Feature pack digest changed during export')
    with tempfile.TemporaryDirectory() as directory:
        db = Path(directory) / 'feature.sqlite3'
        with zipfile.ZipFile(pack) as container:
            entry = container.getinfo('feature.sqlite3')
            if entry.file_size > 256 * 1024 * 1024:
                raise ValueError('Feature database too large')
            with container.open(entry) as source, db.open('xb') as destination:
                shutil.copyfileobj(source, destination)
        with closing(sqlite3.connect(db.as_uri() + '?mode=ro', uri=True)) as archive:
            yield archive


def sealed_artifacts(snapshot, project_root):
    if not snapshot.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_cuts'").fetchone():
        return
    for feature, in snapshot.execute('SELECT feature_id FROM feature_cuts ORDER BY feature_id'):
        with feature_database(snapshot, project_root, feature, require_pack=True) as archive:
            archive.row_factory = sqlite3.Row
            yield from archive.execute('SELECT id,relative_path,sha256 FROM artifacts')


def record_reader(records, project_root, feature):
    """Resolve cold governance bodies before checking their exact output payload."""
    @lru_cache(maxsize=2)
    def history(block):
        sha, size = records.execute('SELECT digest,bytes FROM history_blocks WHERE id=?', (block,)).fetchone()
        if not 0 <= size <= 32 * 1024 * 1024 or len(sha) != 64 or any(c not in '0123456789abcdef' for c in sha):
            raise ValueError('invalid history block')
        name = f'history/{sha}.json.gz'
        path = project_root / name
        with ExitStack() as stack:
            if path.is_file() and not path.is_symlink() and not path.parent.is_symlink():
                compressed = stack.enter_context(path.open('rb'))
            else:
                pack = stack.enter_context(zipfile.ZipFile(feature_pack_path(project_root, feature)))
                compressed = stack.enter_context(pack.open(name))
            with gzip.GzipFile(fileobj=compressed) as stream:
                raw = stream.read(size + 1)
        if len(raw) != size or hashlib.sha256(raw).hexdigest() != sha:
            raise ValueError('history digest mismatch')
        return json.loads(raw)

    def read(kind, identity):
        row = records.execute('SELECT data FROM governance_records WHERE type=? AND id=?',
                              (kind, identity)).fetchone()
        if not row:
            raise ValueError(f'Missing durable {kind}: {identity}')
        value = json.loads(row[0])
        if '$devdesk_history_v1' in value:
            prefix, _, block, index = value['$devdesk_history_v1'].split(':')
            if prefix != '\x1dh' or not block.isdecimal() or not index.isdecimal():
                raise ValueError('invalid history marker')
            item = history(int(block))[int(index)]
            if item['table'] != 'governance_records' or item['id'] != identity:
                raise ValueError('history record mismatch')
            return json.loads(item['body'])
        return value

    return read


def read_payload(snapshot, records, project_root, value):
    """Resolve one known externalized value and verify its logical bytes."""
    if not isinstance(value, dict) or '$devdesk_project_payload_v1' not in value:
        return value
    ref = value['$devdesk_project_payload_v1']
    sha = ref['sha256']
    if len(sha) != 64 or any(c not in '0123456789abcdef' for c in sha):
        raise ValueError('invalid payload digest')
    file = project_root / 'payloads' / 'objects' / sha[:2] / sha[2:4] / sha
    if ref.get('artifact'):
        relative, = records.execute('SELECT relative_path FROM artifacts WHERE id=?', (ref['artifact'],)).fetchone()
        file = project_root / relative
    if not file.resolve().is_relative_to(project_root.resolve()) or file.is_symlink():
        raise ValueError('unsafe payload path')
    body = file.read_bytes() if file.is_file() else packed_artifact(snapshot, project_root, sha)
    if body is None or len(body) != ref['bytes'] or hashlib.sha256(body).hexdigest() != sha:
        raise ValueError('incomplete or corrupt payload')
    return json.loads(body)


def export(data, project, output, binary=None):
    core, project_root = evidence_roots(data, project)
    database = project_root / 'project.sqlite3'
    if not database.is_file():
        raise FileNotFoundError(database)
    for path in [project_root.parent, project_root, database, project_root/'artifacts']:
        if path.is_symlink():
            raise ValueError('symlink in evidence source')
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    manifest = {'project_id': project, 'captured_at': datetime.now(timezone.utc).isoformat(), 'consistent_project_snapshot': True,
                'excluded': ['global credentials/settings', 'authentication files', 'worker state', 'environment variables'],
                'artifact_path_aliases': {}, 'files': [], 'errors': []}
    with closing(sqlite3.connect(database.as_uri() + '?mode=ro', uri=True)) as original:
        with closing(sqlite3.connect(output / 'project.sqlite3')) as snapshot:
            original.backup(snapshot)
            # The source uses WAL. Make the exported snapshot a closed, single
            # database before hashing: Connection.__exit__ only commits and does
            # not close it, so temporary WAL/SHM files could enter the manifest
            # and disappear when the exporter process exits.
            mode = snapshot.execute('PRAGMA journal_mode=DELETE').fetchone()[0]
            if mode != 'delete':
                raise RuntimeError('evidence snapshot must be a standalone database')
    with closing(sqlite3.connect((output / 'project.sqlite3').resolve().as_uri() + '?mode=ro', uri=True)) as snapshot:
        snapshot.row_factory = sqlite3.Row
        tables = [row[0] for row in snapshot.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")]
        records = {}
        for table in tables:
            quoted = '"' + table.replace('"', '""') + '"'
            records[table] = [sanitize(dict(row)) for row in snapshot.execute('SELECT * FROM ' + quoted)]
        (output / 'project-records.json').write_text(json.dumps(records, ensure_ascii=False, indent=2) + '\n')
        artifacts = {row['id']: row for row in sealed_artifacts(snapshot, project_root)}
        if 'artifacts' in tables:
            artifacts.update((row['id'], row) for row in snapshot.execute('SELECT id,relative_path,sha256 FROM artifacts'))
        manifest['table_counts'] = {name: len(rows) for name, rows in records.items()}
    artifact_root = (project_root / 'artifacts').resolve()
    for artifact in artifacts.values():
        relative = Path(artifact['relative_path'])
        if relative.is_absolute() or '..' in relative.parts:
            manifest['errors'].append({'artifact_id': artifact['id'], 'error': 'unsafe_path'})
            continue
        # Artifact.relative_path is relative to the project, including artifacts/.
        # Never reinterpret it relative to the artifact subdirectory or copy other
        # project files even if a corrupted database registers them as artifacts.
        source = project_root / relative
        if not relative.parts or relative.parts[0] != 'artifacts' or source.is_symlink() or artifact_root not in source.resolve().parents:
            manifest['errors'].append({'artifact_id': artifact['id'], 'error': 'missing_or_unsafe_artifact'})
            continue
        if source.is_file():
            content = source.read_bytes()
        else:
            try:
                with closing(sqlite3.connect((output / 'project.sqlite3').resolve().as_uri() + '?mode=ro', uri=True)) as snapshot:
                    content = packed_artifact(snapshot, project_root, artifact['sha256'])
            except (ValueError, OSError, EOFError, zipfile.BadZipFile, KeyError):
                content = None
            if content is None:
                manifest['errors'].append({'artifact_id': artifact['id'], 'error': 'missing_or_unsafe_artifact'})
                continue
        actual = hashlib.sha256(content).hexdigest()
        exported_path = exported_artifact_path(relative)
        destination = output / exported_path
        destination.parent.mkdir(parents=True, exist_ok=True)
        try:
            with destination.open('xb') as stream:
                stream.write(content)
        except FileExistsError:
            if digest(destination) != actual:
                manifest['errors'].append({'artifact_id': artifact['id'], 'error': 'artifact_path_collision'})
                continue
        if actual != artifact['sha256']:
            manifest['errors'].append({'artifact_id': artifact['id'], 'error': 'content_drift', 'expected': artifact['sha256'], 'actual': actual})
        elif exported_path != relative:
            manifest['artifact_path_aliases'][relative.as_posix()] = exported_path.as_posix()
    global_database = core / 'global.sqlite3'
    if global_database.is_file():
        with closing(sqlite3.connect(global_database.as_uri() + '?mode=ro', uri=True)) as global_db:
            global_db.row_factory = sqlite3.Row
            global_db.execute('BEGIN')
            facts = {'installations': [sanitize(dict(row)) for row in global_db.execute('SELECT * FROM runtime_installations')],
                     'observations': [sanitize(dict(row)) for row in global_db.execute("SELECT key,value FROM settings WHERE key LIKE 'runtime.%'")]}
        (output / 'runtime-facts.json').write_text(json.dumps(facts, ensure_ascii=False, indent=2) + '\n')
    if binary:
        manifest['binary'] = {'path': str(binary.resolve()), 'sha256': digest(binary)}
    for path in sorted(output.rglob('*')):
        if path.is_file():
            manifest['files'].append({'path': str(path.relative_to(output)), 'bytes': path.stat().st_size, 'sha256': digest(path)})
    manifest['artifacts_verified'] = not manifest['errors']
    (output / 'MANIFEST.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n')
    return manifest

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--project', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--binary', type=Path)
    args = parser.parse_args()
    result = export(args.data, args.project, args.output, args.binary)
    print(json.dumps({'output': str(args.output.resolve()), 'artifacts_verified': result['artifacts_verified'], 'errors': result['errors']}, ensure_ascii=False))
    raise SystemExit(0 if result['artifacts_verified'] else 1)

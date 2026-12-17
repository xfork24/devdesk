#!/usr/bin/env python3
"""Record the final release archive digests and the GitHub build identity."""

import hashlib
import json
import os
from pathlib import Path
import sys

from domains import archive_name, verify

directory = Path(sys.argv[1])
domains = verify(directory)
patterns = (
    'devdesk-core-host-*-unknown-linux-gnu.tar.gz',
    'devdesk-core-host-*-apple-darwin.tar.gz',
    'devdesk-core-web-*.tar.gz',
    'devdesk-domain-sdk-*.tar.gz',
    *(archive_name(name, info['version']) for name, info in domains.items()),
)
artifacts = {}
for pattern in patterns:
    matches = list(directory.glob(pattern))
    if len(matches) != 1:
        sys.exit(f'Expected one release archive for {pattern}, found {len(matches)}')
    path = matches[0]
    with path.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    artifacts[path.name] = digest
    (directory / f'{path.name}.sha256').write_text(f'{digest}  {path.name}\n')

repository = os.environ['GITHUB_REPOSITORY']
tag = os.environ['GITHUB_REF_NAME']
record = {
    'repository': repository,
    'source': os.environ['GITHUB_SHA'],
    'tag': tag,
    'release': f'https://github.com/{repository}/releases/tag/{tag}',
    'workflow': os.environ['GITHUB_WORKFLOW_REF'],
    'run': f'https://github.com/{repository}/actions/runs/{os.environ["GITHUB_RUN_ID"]}',
    'attempt': int(os.environ['GITHUB_RUN_ATTEMPT']),
    'artifacts': artifacts,
    'domains': domains,
}
(directory / 'release-record.json').write_text(json.dumps(record, indent=2, sort_keys=True) + '\n')

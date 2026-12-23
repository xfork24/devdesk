#!/usr/bin/env python3
"""Prepare the fixed Node/Python project-test image without touching Harness tags.

`--remove` deletes it once the Docker tests are done. Only an image built from
this repository's recipe is removed, never one named by DEVDESK_TEST_PROJECT_IMAGE.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--remove', action='store_true', help='delete the image after the tests')
remove = parser.parse_args().remove
root = Path(__file__).resolve().parents[2]
recipe = root / 'tests/fixtures/project-runtime/Dockerfile'
reference = os.environ.get('DEVDESK_TEST_PROJECT_IMAGE', 'devdesk/project-tests:1')
identity = hashlib.sha256(recipe.read_bytes()).hexdigest()
existing = subprocess.run(['docker', 'image', 'inspect', reference], capture_output=True, text=True)
if remove:
    labels = json.loads(existing.stdout)[0]['Config'].get('Labels') or {} if existing.returncode == 0 else {}
    if os.environ.get('DEVDESK_TEST_PROJECT_IMAGE') or 'devdesk.test-recipe-sha256' not in labels:
        print('No project test image of this repository to remove')
        raise SystemExit(0)
    subprocess.run(['docker', 'image', 'rm', reference], check=True)
    raise SystemExit(0)
if existing.returncode == 0:
    rows = json.loads(existing.stdout)
    if os.environ.get('DEVDESK_TEST_PROJECT_IMAGE') or rows[0]['Config'].get('Labels', {}).get('devdesk.test-recipe-sha256') == identity:
        print('Project test image:', rows[0]['Id'])
        raise SystemExit(0)
subprocess.run(['docker', 'build', '--label', 'devdesk.test-recipe-sha256=' + identity,
                '--tag', reference, '--file', str(recipe), str(recipe.parent)], check=True)

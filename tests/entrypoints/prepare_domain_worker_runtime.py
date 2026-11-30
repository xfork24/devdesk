#!/usr/bin/env python3
"""Make the pinned domain worker available for Host calls with --pull=never."""
import subprocess

image = 'node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f'
if subprocess.run(['docker', 'image', 'inspect', image], capture_output=True).returncode != 0:
    subprocess.run(['docker', 'pull', image], check=True)
print(f'PASS domain worker image: {image}')

"""The two packages of the deployment test: the intake service in ESM and in WebAssembly.

python3 tests/fixtures/deployment/build.py OUT      needs Node, cargo and wasm32-unknown-unknown
"""
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
CARGO = '''[package]
name = "deployment_worker"
version = "0.1.0"
edition = "2024"
[workspace]
[lib]
path = "worker.rs"
crate-type = ["cdylib"]
[dependencies]
serde_json = "1"
[profile.release]
opt-level = "z"
strip = true
panic = "abort"
'''


def guest(directory):
    (directory / 'Cargo.toml').write_text(CARGO)
    (directory / 'worker.rs').write_bytes((HERE / 'worker.rs').read_bytes())
    target = 'wasm32-unknown-unknown'
    # Started in the repository, cargo uses its pinned toolchain.
    subprocess.run(['cargo', 'build', '--release', '--offline', '--target', target, '--manifest-path',
                    directory / 'Cargo.toml', '--target-dir', directory / 'target'],
                   cwd=HERE.parents[2], check=True)
    return (directory / 'target' / target / 'release/deployment_worker.wasm').read_bytes()


def main(out):
    build = runpy.run_path(str(HERE.parent / 'intake/build.py'))['build']
    build(out / 'esm.zip')
    with tempfile.TemporaryDirectory(prefix='deployment-') as temp:
        module = guest(Path(temp))

    def native(package, manifest):
        (package / manifest['runtime']['entry']).unlink()
        manifest['runtime']['entry'] = 'runtime/worker.wasm'
        (package / 'runtime/worker.wasm').write_bytes(module)

    build(out / 'wasm.zip', customize=native)


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve())

# material.document

L1 extension (`material.document/1`) that serves the document operations of `material.process`
from a signed bundle that carries its own Python.

| Operation group | Handlers |
|---|---|
| read | `inspect`, `image_info`, `pdf_read`, `word_read`, `sheet_read`, `workbook_read`, `document_capabilities`, `layout`, `extract` |
| produce a file | `workbook`, `pdf_merge`, `pdf_render`, `image_transform`, `word_write`, `sheet_write` |

OCR (`recognize`, `ocr_options`) and the report group (`preview`, `render`) stay in the Host's SDK
path. When this extension is registered, the Host hands it the pinned material references; it
reads the files through `host.material.read`, runs the SDK's material runner, and writes produced
files with `host.material.put`. The Host reads each product back and checks it before it becomes a
receipt (see `crates/host/src/transport/material_delegate.rs`). Without the extension nothing
changes: the SDK path runs as before. A failing extension is an error, never a fallback.

## Build and sign

```bash
python3 extensions/material-document/build.py --runtime <relocatable CPython> --output dist/material-document
node extensions/material-document/sign.mjs dist/material-document --key release.pem --key-id material.document --publisher DevDesk
```

The runtime must be relocatable (a python-build-standalone `install_only` tree). Its platform
decides the platform of the bundle, so build once per platform. Packages come from the
hash-locked `sdk/domain/lib/materials/requirements.txt` and `scripts/check/requirements.txt`
(`pip --require-hashes --only-binary`; pass `--wheelhouse` to install offline). The builder runs the
packed interpreter on the runner before it writes anything.

The bundle is `extension.json`, `bin/main.sh` and one `payload.tar.gz` (interpreter, packages, runner,
adapter), pinned by digest in the signed manifest. `main.sh` unpacks the payload into the
extension's private scratch directory and starts the adapter. The bundle runs under the
`restricted` sandbox.

## Install

Review and register it like any external extension (`extension.external.review`, then
`extension.external.register` with the approved review digest). It is not enabled automatically.

## Test

`crates/host/src/transport/material_package_tests.rs` builds, signs, registers and exercises the
bundle. It needs `DEVDESK_TEST_PYTHON_RUNTIME` (a relocatable CPython tree), `python3` with network
access, and `node`; without the variable it is skipped.

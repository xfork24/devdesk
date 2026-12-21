# material.document

L1 extension (`material.document/1`) that serves the document operations of `material.process`
from a signed bundle that carries its own Python, poppler and Tesseract.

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
(`pip --require-hashes --only-binary`; pass `--wheelhouse` to install offline).

The PDF operations run poppler's `pdfinfo`, `pdftotext`, `pdftoppm` and `pdfunite`, and
`inspect` of an image (and `pdf_read` with `ocr`) runs `tesseract`. The sandbox cannot reach tools
installed on the machine (for example under `/opt/homebrew`), so the builder packs them into
`native/` with every library they load beyond the operating system's own (`native.py`). On macOS
the load commands are rewritten to `@loader_path` and the files are signed again ad hoc; the
build stops if any file still loads a library from outside the bundle or the system. On Linux the
adapter sets `LD_LIBRARY_PATH`. The tools come from `PATH`, or from `--poppler-bin <dir>` and
`--tesseract-bin <dir>` (`DEVDESK_POPPLER_BIN`, `DEVDESK_TESSERACT_BIN` in `package.sh`); they
must match the runtime's platform. Poppler is GPL: `native/licenses/` carries each component's
licence files where its package manager keeps them, and `MANIFEST.txt` lists every packed file and
where it came from.

Tesseract's language data goes to `native/share/tessdata` and the adapter sets `TESSDATA_PREFIX`
to it. `eng.traineddata` is required; `chi_sim.traineddata` is packed when present, and the
runner then reads `chi_sim+eng`. Without it the build prints a note and OCR reads English only.
The data comes from the directory `tesseract --list-langs` names, or from `--tessdata <dir>`
(`DEVDESK_TESSDATA`).

Before it writes anything, the builder runs the packed interpreter on the runner in the adapter's
environment (only the bundle and the system on the search path): it reads, merges and renders a
PDF with the packed poppler, checks that the render drew text, and reads that page back with the
packed Tesseract.

Not packed: poppler-data, whose path is compiled into libpoppler, so PDFs that rely on
predefined CJK CMaps (rather than embedded fonts with a ToUnicode map) may read as empty text.

The bundle is `extension.json`, `bin/main.sh` and one `payload.tar.gz` (interpreter, packages, runner,
adapter), pinned by digest in the signed manifest. `main.sh` unpacks the payload into the
extension's private scratch directory and starts the adapter. The bundle runs under the
`restricted` sandbox.

## Install

**Shipped with the Host (the normal case).** `scripts/release/package.sh host` bundles it into
`extensions/material-document/` next to the Host binary when the release environment sets
`DEVDESK_BUILTIN_EXTENSION_KEY_FILE` (an Ed25519 private key), `DEVDESK_BUILTIN_EXTENSION_KEY_ID`
and `DEVDESK_PYTHON_RUNTIME`. The matching public key is compiled into the Host
(`DEVDESK_BUILTIN_EXTENSION_KEYS`), and the Host enables every bundle that key signed when it
starts, with no review step. A bundle that is missing, changed or signed by another key is skipped
and listed as `degraded` in `extension.external.list`; the Host still starts and the SDK path
serves the work. `DEVDESK_BUILTIN_EXTENSIONS` points the Host at another directory (the keys
cannot be moved).

`extension.external.unregister` switches it off, and the choice survives restarts. To switch it
back on, register the directory by hand (`extension.external.register` with the review digest,
which needs the release key in `domain.trust.*`). An extension an operator registered under the
same id is never replaced by the bundled one.

**By hand.** Review and register a built bundle like any external extension
(`extension.external.review`, then `extension.external.register` with the approved digest).

## Test

`crates/host/src/transport/material_package_tests.rs` builds, signs, registers and exercises the
bundle. It needs `DEVDESK_TEST_PYTHON_RUNTIME` (a relocatable CPython tree), `python3` with network
access, and `node`; without the variable it is skipped.

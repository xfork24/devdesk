//! What a package archive contains, apart from the two entries that legitimately
//! differ between the checked candidate and the delivery of the same source: the
//! `source` stamp (it names the merge commit) and the signature.
//!
//! A verdict is about this content, so an SDK whose builder changed produces a
//! different digest and the earlier verdict no longer applies, while a rebuilt
//! SDK that packs the same files keeps it.
use super::build::storage;
use devdesk_domain::{MaterialRef, Result, configuration_hash};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

/// The builder reads `domain.json` and packs the compiled manifest under this name.
pub(in crate::domains) const MANIFEST: &str = "manifest.json";

pub(in crate::domains) fn digest(archive: &[u8]) -> Result<String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(storage)?;
    let mut files = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(storage)?;
        let name = entry.name().map_err(storage)?.into_owned();
        if entry.is_dir() || name == "domain.sig.json" {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(storage)?;
        let sha = if name == MANIFEST {
            let mut manifest: Value = serde_json::from_slice(&bytes).map_err(storage)?;
            if let Some(object) = manifest.as_object_mut() {
                object.remove("source");
            }
            configuration_hash(&manifest)
        } else {
            MaterialRef::digest(&bytes)
        };
        files.insert(name, sha);
    }
    Ok(configuration_hash(&files))
}

#[cfg(test)]
pub(in crate::domains) fn package(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_source_stamp_and_the_signature_may_differ() {
        let base = digest(&package(&[
            (MANIFEST, r#"{"id":"a","source":{"commit":"1"}}"#),
            ("services/a/handler.mjs", "export {}"),
        ]))
        .unwrap();
        let delivered = package(&[
            ("services/a/handler.mjs", "export {}"),
            (MANIFEST, r#"{"source":{"commit":"2"},"id":"a"}"#),
            ("domain.sig.json", "{}"),
        ]);
        assert_eq!(digest(&delivered).unwrap(), base);
        for (manifest, code) in [
            (r#"{"id":"a","requires":{"rpc":["x"]}}"#, "export {}"),
            (r#"{"id":"a"}"#, "export { changed }"),
        ] {
            let changed = package(&[(MANIFEST, manifest), ("services/a/handler.mjs", code)]);
            assert_ne!(digest(&changed).unwrap(), base);
        }
        assert!(digest(b"not a zip").is_err());
    }
}

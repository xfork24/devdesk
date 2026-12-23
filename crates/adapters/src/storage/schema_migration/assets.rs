use super::*;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Asset {
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

const EMPTY_WAL: [&str; 2] = ["domain-packages.sqlite3-wal", "domain-services.sqlite3-wal"];

/// Whether the assets a migration must keep still match its journal. A journal written before
/// the service ledger was backed up does not list it, so the ledger is not compared then.
pub(super) fn unchanged(mut current: Vec<Asset>, recorded: &[Asset]) -> bool {
    let ledger = |asset: &Asset| asset.path.to_string_lossy().starts_with(SERVICES);
    if !recorded.iter().any(ledger) {
        current.retain(|asset| !ledger(asset));
    }
    current == recorded
}

pub(super) fn mkdir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(storage)
}

pub(super) fn sync_dir(path: &Path) -> Result<()> {
    File::open(path).and_then(|f| f.sync_all()).map_err(storage)
}

pub(super) fn copy(source: &Path, target: &Path) -> Result<()> {
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)
        .map_err(storage)?;
    std::io::copy(&mut File::open(source).map_err(storage)?, &mut output).map_err(storage)?;
    output.sync_all().map_err(storage)
}

pub(super) fn hash(path: &Path) -> Result<(u64, String)> {
    reject_symlink(path)?;
    let mut hash = Sha256::new();
    let bytes =
        std::io::copy(&mut File::open(path).map_err(storage)?, &mut hash).map_err(storage)?;
    Ok((bytes, format!("{:x}", hash.finalize())))
}

pub(super) fn json_file(path: &Path, data: &impl Serialize) -> Result<()> {
    reject_symlink(path)?;
    let dir = path.parent().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(storage)?;
    serde_json::to_writer_pretty(&mut file, data).map_err(storage)?;
    file.write_all(b"\n").map_err(storage)?;
    file.as_file().sync_all().map_err(storage)?;
    file.persist(path).map_err(storage)?;
    sync_dir(dir)
}

fn inventory_path(
    root: &Path,
    input: &Path,
    backup: Option<&Path>,
    list: &mut Vec<Asset>,
) -> Result<()> {
    reject_symlink(input)?;
    if !input.try_exists().map_err(storage)? {
        return Ok(());
    }
    let relative = input.strip_prefix(root).map_err(storage)?;
    if input.is_dir() {
        if let Some(dir) = backup {
            mkdir(&dir.join(relative))?;
        }
        let mut entries = fs::read_dir(input)
            .map_err(storage)?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(storage)?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            inventory_path(root, &entry.path(), backup, list)?;
        }
        if let Some(dir) = backup {
            sync_dir(&dir.join(relative))?;
        }
    } else {
        require(
            input.is_file(),
            format!("存储路径不是普通文件：{}", input.display()),
        )?;
        let (bytes, sha256) = hash(input)?;
        if bytes == 0
            && input
                .file_name()
                .is_some_and(|name| EMPTY_WAL.iter().any(|wal| name == *wal))
        {
            return Ok(());
        }
        if let Some(dir) = backup {
            let target = dir.join(relative);
            copy(input, &target)?;
            require(
                hash(&target)? == (bytes, sha256.clone()),
                "资产备份摘要不符",
            )?;
        }
        list.push(Asset {
            path: relative.into(),
            bytes,
            sha256,
        });
    }
    Ok(())
}

pub(super) fn inventory(root: &Path, kind: Kind, backup: Option<&Path>) -> Result<Vec<Asset>> {
    collect(root, kind, backup, false)
}

pub(super) fn collect(
    root: &Path,
    kind: Kind,
    backup: Option<&Path>,
    online: bool,
) -> Result<Vec<Asset>> {
    let paths: &[&str] = if online && kind == Kind::Global {
        &[".devdesk-dataset", "domain-packages", "external-extensions"]
    } else if kind == Kind::Global {
        &[
            ".devdesk-dataset",
            "domain-packages",
            "domain-packages.sqlite3",
            "domain-packages.sqlite3-wal",
            SERVICES,
            "domain-services.sqlite3-wal",
            "external-extensions",
        ]
    } else {
        &[
            ".devdesk-dataset",
            "artifacts",
            "payloads",
            "history",
            "features",
            "workflows",
        ]
    };
    let mut entries = Vec::new();
    for name in paths {
        inventory_path(root, &root.join(name), backup, &mut entries)?;
    }
    if kind != Kind::Global {
        for name in schema::extension_assets() {
            let relative = Path::new(name);
            require(
                relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
                "扩展资产路径越界",
            )?;
            for ancestor in relative
                .ancestors()
                .skip(1)
                .filter(|part| !part.as_os_str().is_empty())
            {
                reject_symlink(&root.join(ancestor))?;
            }
            if root.join(relative).try_exists().map_err(storage)? {
                if let (Some(dir), Some(parent)) = (backup, relative.parent()) {
                    fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(dir.join(parent))
                        .map_err(storage)?;
                }
                inventory_path(root, &root.join(relative), backup, &mut entries)?;
                if let Some(dir) = backup {
                    for ancestor in relative.ancestors().skip(1) {
                        sync_dir(&dir.join(ancestor))?;
                    }
                }
            }
        }
    }
    Ok(entries)
}

pub(super) fn readable_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    reject_symlink(path)?;
    let file = File::open(path).map_err(storage)?;
    serde_json::from_reader(std::io::BufReader::new(file)).map_err(storage)
}

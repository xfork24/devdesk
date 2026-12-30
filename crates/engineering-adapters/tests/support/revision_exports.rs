//! D03/D04/D12. No remote access, private disposable project, exact local Git objects.
use super::*;
use devdesk_engineering_adapters::git::ExportBudget;
use std::{io::Write, path::PathBuf, process::Stdio};
fn execution(root: &Path, c: &RepositoryContext, name: &str) -> PathBuf {
    let path = root
        .join("projects")
        .join(&c.project)
        .join("execution")
        .join(name);
    fs::create_dir_all(&path).unwrap();
    path.canonicalize().unwrap().join("work")
}
fn link_devdesk(c: &RepositoryContext) -> String {
    let original = Path::new(env!("CARGO_MANIFEST_DIR"));
    let objects = git(
        original,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
    );
    let repo = Path::new(&c.workspace.path);
    fs::write(
        repo.join(".git/objects/info/alternates"),
        format!("{objects}\n"),
    )
    .unwrap();
    git(original, &["rev-parse", "HEAD"])
}
fn extended_tree(c: &RepositoryContext, base: &str, count: usize) -> String {
    let repo = Path::new(&c.workspace.path);
    git(repo, &["read-tree", base]);
    let blob = git(repo, &["rev-parse", "HEAD:tests/actual.test.mjs"]);
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["update-index", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for i in 0..count {
        writeln!(input, "100755 {blob}\tfixtures/file-{i}").unwrap();
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    let large = fs::File::create(repo.join("large.bin")).unwrap();
    large.set_len(33 * 1024 * 1024).unwrap();
    drop(large);
    git(repo, &["add", "large.bin"]);
    git(
        repo,
        &[
            "commit-tree",
            &git(repo, &["write-tree"]),
            "-m",
            "Large export",
        ],
    )
}

// Use a second implementation of Git object hashing to check the entire tree.
fn verify(repo: &Path, revision: &str, dir: &Path) {
    let status = Command::new("python3")
        .args([
            "-B",
            "-c",
            r#"
import hashlib, os, pathlib, subprocess, sys
repo, revision, out = sys.argv[1:]
entries = subprocess.check_output(['git','-C',repo,'ls-tree','-rz',revision]).split(b'\0')[:-1]
assert len(entries)==sum(len(files) for _,_,files in os.walk(out))
for row in entries:
    header, path = row.split(b'\t',1)
    mode, kind, oid = header.split()
    file = pathlib.Path(out, os.fsdecode(path))
    assert kind == b'blob' and not file.is_symlink()
    assert bool(file.stat().st_mode & 0o111) == (mode == b'100755')
    with file.open('rb') as source:
        h = hashlib.new('sha1' if len(oid)==40 else 'sha256')
        h.update(f'blob {file.stat().st_size}\0'.encode())
        for chunk in iter(lambda:source.read(65536), b''):
            h.update(chunk)
    assert h.hexdigest().encode() == oid, path
"#,
        ])
        .arg(repo)
        .arg(revision)
        .arg(dir)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "requires the DevDesk Git object database"]
fn full_devdesk_tree() {
    let root = tempfile::tempdir().unwrap();
    let (c, _) = git_fixture(root.path(), "fixture");
    let head = link_devdesk(&c);
    let repo = Path::new(&c.workspace.path);
    let cli = CliGit::new(root.path()).unwrap();
    for revision in [
        "d102b68a6552ebb92c2911f07fd10d551d4e8213".to_string(),
        head.clone(),
        extended_tree(&c, &head, 1600),
    ] {
        let path = execution(root.path(), &c, &revision);
        let result = cli
            .export_scoped(&c, &revision, &path, &[], ExportBudget::default())
            .unwrap();
        eprintln!("D03 {result}");
        verify(repo, &revision, &path);
    }
}

#[test]
#[ignore = "requires isolated three-round measurement and local DevDesk Git objects"]
fn d12_three_rounds() {
    let root = tempfile::tempdir().unwrap();
    let (c, _) = git_fixture(root.path(), "fixture");
    let head = link_devdesk(&c);
    let larger = extended_tree(&c, &head, 1600);
    let repo = Path::new(&c.workspace.path);
    git(repo, &["read-tree", &head]);
    git(repo, &["add", "tests/actual.test.mjs"]);
    let changed = git(
        repo,
        &[
            "commit-tree",
            &git(repo, &["write-tree"]),
            "-m",
            "Single file",
        ],
    );
    let cli = CliGit::new(root.path()).unwrap();
    for round in 0..3 {
        for (kind, revision) in [
            ("full", &head),
            ("extended", &larger),
            ("changed", &changed),
        ] {
            let path = execution(root.path(), &c, &format!("{kind}-{round}"));
            for reused in [false, true] {
                let result = cli
                    .export_scoped(&c, revision, &path, &[], ExportBudget::default())
                    .unwrap();
                assert_eq!(result["reused"], reused);
                eprintln!("D12 {round} {kind} {result}");
            }
        }
    }
}

#[test]
#[ignore = "requires the DevDesk Git object database"]
fn plan_confirmation_matches_the_repository_without_an_export() {
    let root = tempfile::tempdir().unwrap();
    let (c, _) = git_fixture(root.path(), "fixture");
    let head = link_devdesk(&c);
    let repo = Path::new(&c.workspace.path);
    let expected = git(repo, &["ls-tree", "-rz", "--name-only", &head]);
    let cli = CliGit::new(root.path()).unwrap();
    let start = Instant::now();
    let files = cli.candidate_files(&c.project, &head).unwrap();
    eprintln!(
        "plan manifest: {} files in {:?}",
        files.len(),
        start.elapsed()
    );
    assert_eq!(
        files,
        expected.split_terminator('\0').map(str::to_owned).collect()
    );
    assert!(!repo.parent().unwrap().join("execution").exists());
}

#[test]
fn plan_confirmation_reads_committed_paths_without_exporting_the_tree() {
    let root = tempfile::tempdir().unwrap();
    let (c, revision) = git_fixture(root.path(), "fixture");
    let repo = Path::new(&c.workspace.path);
    fs::write(repo.join("extra.local"), "not committed").unwrap();
    fs::remove_file(repo.join("tests/actual.test.mjs")).unwrap();
    let cli = CliGit::new(root.path()).unwrap();
    let files = cli.candidate_files(&c.project, &revision).unwrap();
    assert!(files.contains("tests/actual.test.mjs"));
    assert!(!files.contains("extra.local"));
    assert!(cli.candidate_files(&c.project, "HEAD").is_err());
    assert!(cli.candidate_files(&c.project, &revision[..10]).is_err());
}

#[test]
fn d03_explicit_scope_limits_and_preflight_match_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let (c, revision) = git_fixture(root.path(), "12345");
    let repo = Path::new(&c.workspace.path);
    let cli = CliGit::new(root.path()).unwrap();
    git(
        repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/fixture/local.git",
        ],
    );
    let facts = cli.inspect(&c.project, "fixture/local", "main").unwrap();
    let missing = cli
        .inspect(&c.project, "fixture/local", "release")
        .unwrap_err();
    assert!(
        missing
            .message
            .contains("仓库 fixture/local 没有分支 release")
    );
    // Differs from the default so the manifest records which budget the export ran under.
    let budget = ExportBudget {
        timeout_ms: 170_000,
        ..Default::default()
    };
    let path = execution(root.path(), &c, "fixture");
    for capped in [
        ExportBudget {
            reserve_bytes: u64::MAX,
            ..budget
        },
        ExportBudget {
            timeout_ms: 0,
            ..budget
        },
        ExportBudget {
            timeout_ms: 1,
            ..budget
        },
        ExportBudget {
            timeout_ms: 100,
            ..budget
        },
    ] {
        assert_eq!(
            cli.export_scoped(&c, &revision, &path, &[], capped)
                .unwrap_err()
                .code,
            "export_budget_exceeded"
        );
        for name in ["export-staging", ".export-staging", "export-intent.json"] {
            assert!(!path.parent().unwrap().join(name).exists(), "{name}");
        }
    }
    let result = cli
        .export_scoped(&c, &revision, &path, &[], budget)
        .unwrap();
    assert_eq!(
        result["report"]["manifest_digest"],
        facts.export.manifest_digest
    );
    assert_ne!(
        result["report"]["budget_digest"],
        facts.export.budget_digest
    );
    assert!(cli.export_revision(&c, &revision, &path).is_err());
    assert_eq!(
        cli.preflight_export(&c, &revision, &["missing".into()], budget)
            .unwrap_err()
            .code,
        "export_missing_path"
    );
    assert!(
        cli.preflight_export(&c, &revision, &["../other".into()], budget)
            .is_err()
    );
    git(
        repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{revision},module"),
        ],
    );
    let special = git(
        repo,
        &[
            "commit-tree",
            &git(repo, &["write-tree"]),
            "-m",
            "unsupported gitlink",
        ],
    );
    let denied = cli.preflight_export(&c, &special, &[], budget).unwrap_err();
    assert_eq!(denied.code, "export_unsupported_object");
    assert!(denied.message.contains("module"));
    let subset = execution(root.path(), &c, "restricted");
    cli.export_scoped(&c, &special, &subset, &["tests".into()], budget)
        .unwrap();
    assert_eq!(
        fs::read(subset.join("tests/actual.test.mjs")).unwrap(),
        b"12345"
    );
}

#[test]
fn d04_partial_recovery_lost_receipt_foreign_stage_and_drift() {
    let root = tempfile::tempdir().unwrap();
    let (c, revision) = git_fixture(root.path(), "alpha");
    let work = execution(root.path(), &c, "fixture");
    let parent = work.parent().unwrap();
    let receipt = parent.join("export-receipt.json");
    let stage = parent.join("export-staging");
    let run = || {
        CliGit::new(root.path())
            .unwrap()
            .export_revision(&c, &revision, &work)
    };
    run().unwrap();
    let expected = fs::read(&receipt).unwrap();
    fs::remove_file(&receipt).unwrap();
    run().unwrap();
    assert_eq!(fs::read(&receipt).unwrap(), expected);
    fs::rename(&work, &stage).unwrap();
    fs::remove_file(&receipt).unwrap();
    fs::remove_file(stage.join("tests/actual.test.mjs")).unwrap();
    fs::write(stage.join("foreign"), "unrelated").unwrap();
    run().unwrap();
    assert!(!work.join("foreign").exists());
    assert!(fs::read_dir(parent).unwrap().flatten().any(|p| {
        p.file_name()
            .to_string_lossy()
            .starts_with(".interrupted-export-")
            && p.path().join("foreign").is_file()
    }));
    assert!(!stage.exists());
    let hidden = parent.join(".export-staging");
    fs::rename(&work, &hidden).unwrap();
    fs::remove_file(&receipt).unwrap();
    fs::create_dir(&stage).unwrap();
    assert!(run().is_err());
    fs::remove_dir(&stage).unwrap();
    let extra = hidden.join(".DS_Store");
    fs::write(&extra, "metadata").unwrap();
    fs::write(hidden.join("tests/.DS_Store"), "metadata").unwrap();
    run().unwrap();
    assert_eq!(fs::read(&receipt).unwrap(), expected);
    let nested = work.join("tests/.DS_Store");
    fs::write(&nested, "metadata").unwrap();
    run().unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"metadata");
    fs::remove_file(&nested).unwrap();
    fs::create_dir(&nested).unwrap();
    run().unwrap();
    fs::remove_dir(&nested).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(work.join("tests/actual.test.mjs"), &nested).unwrap();
        run().unwrap();
        fs::remove_file(&nested).unwrap();
    }
    run().unwrap();
    assert!(!hidden.exists());
    #[cfg(unix)]
    {
        let contents = parent.join("saved-tests");
        fs::rename(work.join("tests"), &contents).unwrap();
        std::os::unix::fs::symlink(&contents, work.join("tests")).unwrap();
        assert!(run().is_err());
        fs::remove_file(work.join("tests")).unwrap();
        fs::rename(contents, work.join("tests")).unwrap();
    }
    let file = work.join("tests/actual.test.mjs");
    assert_eq!(fs::read(&file).unwrap(), b"alpha");
    fs::write(&file, "other").unwrap();
    assert!(run().is_err());
    assert_eq!(fs::read(&file).unwrap(), b"other");
    fs::write(&file, "alpha").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(run().is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(parent.join("export-manifest.json"), "[]").unwrap();
    assert!(run().is_err());
}

#[test]
fn d04_concurrent_exporters_publish_once_and_release_the_lease() {
    let root = tempfile::tempdir().unwrap();
    let (c, revision) = git_fixture(root.path(), "test");
    let work = execution(root.path(), &c, "one");
    let start = std::sync::Barrier::new(2);
    let run = || {
        let cli = CliGit::new(root.path()).unwrap();
        start.wait();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match cli.export_scoped(&c, &revision, &work, &[], ExportBudget::default()) {
                Ok(report) => return report["reused"].as_bool().unwrap(),
                Err(e) if e.code == "resource_pending" && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("{e:?}"),
            }
        }
    };
    std::thread::scope(|s| {
        let other = s.spawn(run);
        assert_ne!(run(), other.join().unwrap());
    });
}

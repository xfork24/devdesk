//! Real SDK compilation. A stale archive in target/web or an installed domain cannot satisfy this test.
pub fn archive() -> &'static [u8] {
    static PACKAGE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PACKAGE.get_or_init(|| {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("fixture.zip");
        let status = std::process::Command::new(
            std::env::var_os("DEVDESK_PYTHON").unwrap_or_else(|| "python3".into()),
        )
        .arg(repo.join("tests/fixtures/intake/build.py"))
        .arg(&output)
        .status()
        .unwrap();
        assert!(
            status.success(),
            "compile no-UI intake fixture using the public SDK"
        );
        std::fs::read(output).unwrap()
    })
}

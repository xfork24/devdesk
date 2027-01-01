//! The image a background session waits for is the one of the sandbox its project selected.
use super::prepared_for;
use devdesk_domain::{HarnessProvider, RuntimeArtifact, RuntimeInstallation, RuntimeKey};

fn image(id: &str, recipe: &str) -> RuntimeInstallation {
    RuntimeInstallation {
        recipe_digest: Some(recipe.repeat(64)),
        id: id.into(),
        key: RuntimeKey {
            provider: HarnessProvider::Codex,
            version: "1".into(),
            os: "linux".into(),
            arch: "aarch64".into(),
        },
        artifact: RuntimeArtifact::DockerImage {
            image_id: format!("sha256:{}", recipe.repeat(64)),
        },
        source: "test fixture".into(),
        license: "test".into(),
    }
}

#[test]
fn another_sandbox_never_lends_its_image() {
    let (general, rust) = (image("general", "a"), image("rust", "b"));
    let find = |images: Vec<RuntimeInstallation>, provider| {
        prepared_for(images, provider, &"b".repeat(64)).map(|i| i.id)
    };
    assert_eq!(
        find(vec![general.clone(), rust.clone()], HarnessProvider::Codex).unwrap(),
        "rust"
    );
    for (images, provider) in [
        (vec![general], HarnessProvider::Codex),
        (vec![rust], HarnessProvider::Pi),
    ] {
        assert_eq!(
            find(images, provider).unwrap_err().code,
            "runtime_image_unavailable"
        );
    }
}

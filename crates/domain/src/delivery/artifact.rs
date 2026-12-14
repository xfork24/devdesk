//! Exact identity and immutable bytes for a prepared local file seal.
use crate::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSeal {
    pub artifact: Artifact,
    pub bytes: u64,
}
impl ArtifactSeal {
    pub fn directory_name(category: &str) -> &str {
        match category {
            "protocol" => "protocols",
            "conversation" => "conversations",
            "workflow-outputs" => "deliveries",
            _ => category,
        }
    }

    /// The application supplies the operation-bound identity. Domain rules do
    /// not allocate identities, inspect paths or observe wall time.
    pub fn prepare(
        id: Id,
        owner: &MaterialOwner,
        category: &str,
        body: &str,
        origin: Origin,
    ) -> Result<Self> {
        let category = Self::directory_name(category);
        let (project_id, folder) = match owner {
            MaterialOwner::Global => (None, "global".to_owned()),
            MaterialOwner::Project { id } => (Some(id.clone()), format!("project-{id}")),
        };
        let partition = "root";
        for part in [folder.as_str(), partition, category, id.as_str()] {
            require(
                !part.is_empty()
                    && part.len() <= 256
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "非法 Artifact 身份或归属路径",
            )?;
        }
        require(body.len() <= 64 * 1024 * 1024, "单个 Artifact 超出封存预算")?;
        let json = ["snapshots", "deliveries", "proposals"].contains(&category);
        let extension = if json { "json" } else { "md" };
        Ok(Self {
            artifact: Artifact {
                id: id.clone(),
                project_id,
                relative_path: format!(
                    "artifacts/{folder}/{partition}/{category}/{id}.{extension}"
                ),
                sha256: format!("{:x}", Sha256::digest(body.as_bytes())),
                media_type: if json {
                    "application/json"
                } else {
                    "text/markdown; charset=utf-8"
                }
                .into(),
                origin,
            },
            bytes: body.len() as u64,
        })
    }
    pub fn validate_body(&self, body: &str) -> Result<()> {
        require(
            body.len() as u64 == self.bytes
                && format!("{:x}", Sha256::digest(body.as_bytes())) == self.artifact.sha256,
            "封存正文与原始内容身份不符",
        )
    }
}

/// Portable pin for one immutable file. A path or an unqualified file ID is
/// never sufficient to cross a project boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialRef {
    pub project_id: Id,
    pub material_id: Id,
    pub revision: u64,
    pub sha256: String,
    pub name: String,
    pub size: u64,
    pub media_type: String,
    pub purpose: String,
}

impl MaterialRef {
    pub const MAX_BYTES: usize = 64 * 1024 * 1024;
    pub fn validate_name(name: &str, purpose: &str) -> Result<()> {
        require(
            !name.trim().is_empty()
                && !matches!(name, "." | "..")
                && name.len() <= 255
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
                && !purpose.trim().is_empty()
                && purpose.len() <= 128
                && !purpose.chars().any(char::is_control),
            "请提供有效的文件名和用途",
        )
    }
    pub fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }
    pub fn verify(&self, bytes: &[u8]) -> Result<()> {
        require(
            self.size == bytes.len() as u64 && self.sha256 == Self::digest(bytes),
            "封存材料的大小或摘要不匹配",
        )
    }
}

impl ArtifactSeal {
    pub fn binary(
        id: Id,
        owner: &MaterialOwner,
        media_type: &str,
        bytes: &[u8],
        origin: Origin,
    ) -> Result<Self> {
        require(
            bytes.len() <= MaterialRef::MAX_BYTES,
            "单个文件不能超过 64 MiB",
        )?;
        let mut seal = Self::prepare(id, owner, "materials", "", origin)?;
        seal.artifact
            .relative_path
            .truncate(seal.artifact.relative_path.len() - 3);
        seal.artifact.relative_path.push_str(".bin");
        seal.artifact.media_type = media_type.into();
        seal.artifact.sha256 = MaterialRef::digest(bytes);
        seal.bytes = bytes.len() as u64;
        Ok(seal)
    }
}

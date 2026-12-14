//! Only a committed pin grants access. The blob and its project-scoped
//! provenance are published together, using a deterministic artifact identity.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    workflow_resources::version,
    *,
};

fn key(id: &str) -> String {
    format!("material:{id}")
}
fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| err("storage", e.to_string()))
}

struct Intake<'a> {
    request: &'a str,
    author: &'a str,
    name: &'a str,
    purpose: &'a str,
    parent: Option<&'a MaterialRef>,
    source: Option<&'a MaterialRef>,
    origin: Origin,
}

impl Engine {
    fn material_scope(&self, project: &str) -> Result<()> {
        let StoreNamespace::Engineering { project_id } = self.store.namespace() else {
            return Err(err("permission_denied", "配置库不能存取文件材料"));
        };
        if project_id.as_deref().unwrap_or(GLOBAL_DISCUSSION_NAMESPACE) != project {
            return Err(err("permission_denied", "材料归属与当前项目不符"));
        }
        Ok(())
    }

    fn material_record(
        &self,
        reference: &MaterialRef,
    ) -> Result<(ResourceSnapshot, ConfigurationRecord)> {
        self.material_scope(&reference.project_id)?;
        let row = one(
            self.store.as_ref(),
            "governance",
            &key(&reference.material_id),
        )?;
        let record = restored(self, &row)?;
        require(
            record.r#type == "file_material"
                && record.scope.project_id() == self.store.project_id().as_deref()
                && record.data["reference"] == json!(reference),
            "材料引用、用途、版本或内容已变化",
        )?;
        Ok((row, record))
    }
    /// Keep references separate from user text and revalidate before a new dispatch.
    pub(crate) fn input_files(
        &self,
        value: &Value,
        session: Option<&str>,
    ) -> Result<(Vec<MaterialRef>, Vec<ResourceVersion>)> {
        let Some(raw) = value.get("materials") else {
            return Ok((vec![], vec![]));
        };
        let refs: Vec<MaterialRef> = serde_json::from_value(raw.clone())
            .map_err(|_| err("invalid_params", "材料清单不是有效的版本引用"))?;
        require(
            refs.len() <= 32
                && refs
                    .iter()
                    .try_fold(0u64, |n, r| n.checked_add(r.size))
                    .is_some_and(|n| n <= MaterialRef::MAX_BYTES as u64),
            "单次补充最多 32 份材料，总量不超过 64 MiB",
        )?;
        let mut ids = std::collections::BTreeSet::new();
        let mut guards = Vec::with_capacity(refs.len());
        for item in &refs {
            require(
                !item.purpose.starts_with("holdout:"),
                "独立留验材料不可作为会话或工作输入",
            )?;
            require(ids.insert(&item.material_id), "请勿重复选择同一份材料")?;
            if item.project_id == GLOBAL_DISCUSSION_NAMESPACE {
                require(
                    session.is_some_and(|id| item.purpose.strip_prefix("discussion:") == Some(id)),
                    "材料不属于当前独立讨论",
                )?;
            }
            guards.push(self.material_witness(item)?);
        }
        Ok((refs, guards))
    }
    pub(crate) fn discussion_files(
        &self,
        turn: &str,
        session: &str,
    ) -> Result<(Vec<MaterialRef>, Vec<ResourceVersion>)> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &format!("conversation-context:{turn}"),
        )?;
        if row.value.is_none() {
            return Ok((vec![], vec![]));
        }
        let record = restored(self, &row)?;
        require(
            record.immutable
                && record.r#type == "conversation_context"
                && record.definition_id == turn
                && record.data["session_id"] == session,
            "原讨论材料来源不符",
        )?;
        let source = record.data["material_source"].as_str().unwrap_or(session);
        let (files, mut guards) = self.input_files(&record.data, Some(source))?;
        guards.push(version(&row));
        Ok((files, guards))
    }
    pub(crate) fn inspect_input_files(&self, files: &[MaterialRef]) -> Result<Value> {
        if files.is_empty() {
            return Ok(Value::Null);
        }
        let inspector = self
            .extension_service::<ports::MaterialInspector>()
            .ok_or_else(|| err("unsupported", "此 Host 未配置材料分析"))?;
        let mut views = Vec::with_capacity(files.len());
        for batch in files.chunks(8) {
            self.inspect_batch(&inspector, batch, 48 * 1024 / files.len(), &mut views)?;
        }
        Ok(json!({"materials":files,"inspection":views}))
    }
    fn inspect_batch(
        &self,
        inspector: &ports::MaterialInspector,
        files: &[MaterialRef],
        limit: usize,
        views: &mut Vec<Value>,
    ) -> Result<()> {
        let command_id = configuration_hash(&("discussion-inspect/v1", files));
        let data = match (inspector.0)(
            self,
            &files[0].project_id,
            &json!({"operation":"inspect","command_id":command_id,"materials":files}),
        ) {
            Ok(data) => data,
            // A decoder rejecting an individual document is a clarification
            // for the user. Authorization, integrity and service errors still
            // stop dispatch. Keep other valid inputs available for discussion.
            Err(e)
                if e.is(ErrorCode::InvalidParams)
                    && e.context.iter().any(|c| {
                        c.operation == "material.process" && c.details["code"] == "invalid_material"
                    }) =>
            {
                if let [file] = files {
                    views.push(json!({"name":file.name,"sha256":file.sha256,
                        "partial":true,"error":e.message.chars().take(256).collect::<String>()}));
                } else {
                    for file in files {
                        self.inspect_batch(inspector, std::slice::from_ref(file), limit, views)?;
                    }
                }
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        // Never send a silently truncated JSON fragment. Bound each view
        // independently so a large sheet cannot crowd out the other inputs.
        let items = data["materials"]
            .as_array()
            .ok_or_else(|| err("storage", "解析结果缺少材料索引"))?;
        require(items.len() == files.len(), "解析结果数量不符")?;
        for (file, view) in files.iter().zip(items) {
            require(view["sha256"] == file.sha256, "解析结果与请求内容不符")?;
            if view.to_string().len() <= limit {
                views.push(view.clone());
            } else {
                let excerpt = view.to_string();
                let mut end = limit.min(excerpt.len());
                while !excerpt.is_char_boundary(end) {
                    end -= 1;
                }
                views.push(json!({"name":file.name,"sha256":file.sha256,"partial":true,"excerpt":&excerpt[..end]}));
            }
        }
        Ok(())
    }
    pub fn validate_material(&self, reference: &MaterialRef) -> Result<()> {
        self.material_witness(reference).map(|_| ())
    }
    pub(crate) fn material_witness(&self, reference: &MaterialRef) -> Result<ResourceVersion> {
        let (row, record) = self.material_record(reference)?;
        if !record.data["revocation"].is_null() {
            return Err(err("permission_denied", "材料授权已撤回"));
        }
        Ok(version(&row))
    }
    pub fn describe_material(&self, project: &str, material_id: &str) -> Result<MaterialRef> {
        self.material_scope(project)?;
        let row = one(self.store.as_ref(), "governance", &key(material_id))?;
        let data = restored(self, &row)?.data;
        let reference: MaterialRef = decode(data["reference"].clone())?;
        require(
            reference.material_id == material_id && reference.project_id == project,
            "材料标识错误",
        )?;
        self.validate_material(&reference)?;
        Ok(reference)
    }
    pub fn read_material(&self, reference: &MaterialRef) -> Result<Vec<u8>> {
        let before = self.material_witness(reference)?;
        let artifact: Artifact = decode(
            one(self.store.as_ref(), "artifact", &reference.material_id)?
                .value
                .ok_or_else(|| err("not_found", "材料文件记录已丢失"))?,
        )?;
        require(
            artifact.id == reference.material_id
                && artifact.sha256 == reference.sha256
                && artifact.project_id == self.store.project_id()
                && artifact.media_type == reference.media_type,
            "材料引用与封存文件不符",
        )?;
        let bytes = self.artifacts.read_binary(&artifact)?;
        reference.verify(&bytes)?;
        require(
            self.material_witness(reference)? == before,
            "材料授权已变化",
        )?;
        Ok(bytes)
    }

    /// A tool result can be retried after losing the sealing receipt without
    /// forking the same immutable result.
    pub fn seal_material(
        &self,
        project: &str,
        name: &str,
        purpose: &str,
        bytes: &[u8],
    ) -> Result<MaterialRef> {
        let request = configuration_hash(&(project, name, purpose, MaterialRef::digest(bytes)));
        self.publish_material(
            project,
            bytes,
            Intake {
                request: &request,
                author: "tool",
                name,
                purpose,
                source: None,
                parent: None,
                origin: Origin::External,
            },
        )
    }

    pub fn upload_material(
        &self,
        request: &str,
        author: &str,
        reference: &MaterialRef,
        parent: Option<&MaterialRef>,
        bytes: &[u8],
    ) -> Result<MaterialRef> {
        reference.verify(bytes)?;
        self.publish_material(
            &reference.project_id,
            bytes,
            Intake {
                request,
                author,
                name: &reference.name,
                purpose: &reference.purpose,
                parent,
                source: None,
                origin: Origin::Human,
            },
        )
    }

    /// The caller is responsible for authorization on both projects. The
    /// destination stores a local copy, not a pointer into a foreign database.
    pub fn share_material(
        &self,
        target: &Engine,
        reference: &MaterialRef,
        request_id: &str,
        author: &str,
    ) -> Result<MaterialRef> {
        require(
            !reference.purpose.starts_with("holdout:"),
            "独立留验材料不得跨项目转交",
        )?;
        require(
            self.material_record(reference)?.1.data["source"].is_null(),
            "未经原项目授权不能转授材料",
        )?;
        let project = target
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "缺少目标项目"))?;
        require(project != reference.project_id, "不可向本项目重复授权")?;
        let bytes = self.read_material(reference)?;
        let result = target.publish_material(
            &project,
            &bytes,
            Intake {
                request: request_id,
                author,
                name: &reference.name,
                purpose: &reference.purpose,
                parent: None,
                source: Some(reference),
                origin: Origin::External,
            },
        )?;
        target.validate_material(&result)?;
        Ok(result)
    }

    pub fn revoke_material(
        &self,
        reference: &MaterialRef,
        source_project: &str,
        request_id: &str,
        author: &str,
    ) -> Result<()> {
        let (row, mut current) = self.material_record(reference)?;
        require(
            current.data["source"]["project_id"] == source_project,
            "原授权项目不匹配",
        )?;
        let fingerprint = configuration_hash(&(reference, source_project, author));
        let command_id = format!("material-revoke:{request_id}");
        if self
            .store
            .replay_commit(&command_id, &fingerprint)?
            .is_some()
        {
            return Ok(());
        }
        require(current.data["revocation"].is_null(), "授权已撤回")?;
        let mut data = current.data.clone();
        data["revocation"] = json!({"at":now(),"by":author,"request_id":request_id});
        update_record(&mut current, data);
        self.store.commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: ReadSet::new(vec![version(&row)])?,
            changes: vec![ResourceChange {
                resource: row.resource,
                value: self.store.encode_runtime_record(&current)?,
            }],
            result: json!({"revoked":true}),
            time: now() as i64,
        })?;
        Ok(())
    }

    fn publish_material(
        &self,
        project: &str,
        bytes: &[u8],
        intake: Intake<'_>,
    ) -> Result<MaterialRef> {
        let Intake {
            request,
            author,
            name,
            purpose,
            parent,
            source,
            origin,
        } = intake;
        self.material_scope(project)?;
        MaterialRef::validate_name(name, purpose)?;
        require(
            bytes.len() <= MaterialRef::MAX_BYTES
                && !request.is_empty()
                && request.len() <= 256
                && !author.is_empty()
                && author.len() <= 256,
            "材料大小或操作标识不合法",
        )?;
        let digest = MaterialRef::digest(bytes);
        let fingerprint = configuration_hash(&(
            project, author, name, purpose, parent, source, origin, &digest,
        ));
        let command_id = format!("material-seal:{request}");
        if let Some(receipt) = self.store.replay_commit(&command_id, &fingerprint)? {
            return decode(receipt.result);
        }
        let mut versions = Vec::new();
        let revision = if let Some(prior) = parent {
            versions.push(self.material_witness(prior)?);
            require(prior.purpose == purpose, "换版不能修改材料用途")?;
            prior
                .revision
                .checked_add(1)
                .ok_or_else(|| err("invalid_params", "材料版本溢出"))?
        } else {
            1
        };
        let media_type = self.artifacts.material_type(name, bytes)?;
        let material_id = stable_object_id(self.store.as_ref(), &command_id, "material")?;
        let reference = MaterialRef {
            project_id: project.into(),
            material_id: material_id.clone(),
            revision,
            sha256: digest,
            name: name.into(),
            size: bytes.len() as u64,
            media_type,
            purpose: purpose.into(),
        };
        let seal = ArtifactSeal::binary(
            material_id.clone(),
            &material_owner(self.store.project_id().as_deref())?,
            &reference.media_type,
            bytes,
            origin,
        )?;
        let sealed = self.artifacts.seal_binary(&seal, bytes)?;
        require(
            json!(sealed) == json!(seal.artifact),
            "封存回执与原身份不符",
        )?;
        let mut row = record(
            "file_material",
            material_id.clone(),
            self.store
                .project_id()
                .map_or_else(Scope::global, Scope::project),
            name.into(),
            revision,
            None,
            json!({"reference":reference,"parent":parent,"source":source,"author":author,"request_id":request}),
            source.is_none(),
        );
        row.id = key(&material_id);
        let changes = vec![
            ResourceChange {
                resource: ResourceKey::new("artifact", material_id),
                value: json!(sealed),
            },
            ResourceChange {
                resource: ResourceKey::new("governance", &row.id),
                value: self.store.encode_runtime_record(&row)?,
            },
        ];
        versions.extend(changes.iter().map(|c| ResourceVersion {
            resource: c.resource.clone(),
            revision: 0,
        }));
        let result = self.store.commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: ReadSet::new(versions)?,
            changes,
            result: json!(reference),
            time: now() as i64,
        })?;
        decode(result.result)
    }
}

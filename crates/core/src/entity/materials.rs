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
    origin: Origin,
}

const BLOCK: usize = 1 << 20;

#[derive(Clone, Copy)]
enum Read {
    Metadata,
    Full,
    Range { start: u64, end: u64 },
}

enum Body<'a> {
    Bytes(&'a [u8]),
    Upload(&'a MaterialRef, &'a mut dyn ports::MaterialReader),
}

struct ResolvedMaterial {
    witness: ResourceVersion,
    delivery: Option<FileDelivery>,
    bytes: Option<Vec<u8>>,
}

impl Engine {
    pub(crate) fn material_domain(&self, project: &str) -> Result<Id> {
        self.material_scope(project)?;
        Ok(match self.extension_service::<ports::MaterialDirectory>() {
            Some(directory) => directory.0.domain(project)?,
            None => None,
        }
        .unwrap_or_else(|| "core".into()))
    }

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
        Ok(self.resolve_material(reference, Read::Metadata, 0)?.witness)
    }
    pub fn material_delivery(&self, reference: &MaterialRef) -> Result<Option<FileDelivery>> {
        Ok(self
            .resolve_material(reference, Read::Metadata, 0)?
            .delivery)
    }
    pub fn describe_material(&self, project: &str, material_id: &str) -> Result<MaterialRef> {
        Ok(self.linked_material(project, material_id)?.0)
    }
    pub(crate) fn linked_material(
        &self,
        project: &str,
        material_id: &str,
    ) -> Result<(MaterialRef, ResourceVersion, Option<FileDelivery>)> {
        self.material_scope(project)?;
        let row = one(self.store.as_ref(), "governance", &key(material_id))?;
        let data = restored(self, &row)?.data;
        let reference: MaterialRef = decode(data["reference"].clone())?;
        require(
            reference.material_id == material_id && reference.project_id == project,
            "材料标识错误",
        )?;
        let resolved = self.resolve_material(&reference, Read::Metadata, 0)?;
        Ok((reference, resolved.witness, resolved.delivery))
    }
    pub fn read_material(&self, reference: &MaterialRef) -> Result<Vec<u8>> {
        self.resolve_material(reference, Read::Full, 0)?
            .bytes
            .ok_or_else(|| err("storage", "材料原件缺失"))
    }

    pub fn read_material_range(
        &self,
        reference: &MaterialRef,
        start: u64,
        length: u64,
    ) -> Result<Vec<u8>> {
        let end = start
            .checked_add(length)
            .filter(|end| length > 0 && length <= BLOCK as u64 && *end <= reference.size)
            .ok_or_else(|| err("invalid_params", "单次读取最多 1 MiB，范围不能超过材料大小"))?;
        self.resolve_material(reference, Read::Range { start, end }, 0)?
            .bytes
            .ok_or_else(|| err("storage", "材料原件缺失"))
    }

    fn material_slice(
        &self,
        artifact: &Artifact,
        pin: &MaterialRef,
        start: u64,
        end: u64,
        hashes: &Value,
    ) -> Result<Vec<u8>> {
        let first = start / BLOCK as u64;
        let left = first * BLOCK as u64;
        let right = end
            .div_ceil(BLOCK as u64)
            .saturating_mul(BLOCK as u64)
            .min(pin.size);
        if let Some(digests) = hashes.as_array()
            && let Some(mut bytes) = self.artifacts.read_binary_blocks(
                artifact,
                pin.size,
                left,
                (right - left) as usize,
            )?
        {
            require(bytes.len() as u64 == right - left, "材料分块长度不符")?;
            for (index, chunk) in bytes.chunks(BLOCK).enumerate() {
                require(
                    digests.get(first as usize + index).and_then(Value::as_str)
                        == Some(MaterialRef::digest(chunk).as_str()),
                    "材料分块摘要不符",
                )?;
            }
            let offset = (start - left) as usize;
            bytes.copy_within(offset..(end - left) as usize, 0);
            bytes.truncate((end - start) as usize);
            return Ok(bytes);
        }
        // Pre-index pins and archived payloads retain full digest verification.
        let bytes = self.artifacts.read_binary(artifact)?;
        pin.verify(&bytes)?;
        Ok(bytes[start as usize..end as usize].to_vec())
    }

    /// Resolve the exact pin at each hop. A downstream loan never outlives
    /// an upstream revocation. Legacy records stored a separate local artifact.
    fn resolve_material(
        &self,
        reference: &MaterialRef,
        read: Read,
        depth: usize,
    ) -> Result<ResolvedMaterial> {
        require(depth < 32, "材料授权链过长")?;
        let (row, record) = self.material_record(reference)?;
        if !record.data["revocation"].is_null() {
            return Err(err("permission_denied", "材料授权已撤回"));
        }
        let witness = version(&row);
        let data = &record.data;
        let delivery: Option<FileDelivery> = decode(data["delivery"].clone())?;
        if let Some(d) = &delivery {
            d.validate(reference)?;
        }
        let bytes = if data["location"] == "grant" {
            let source: MaterialRef = decode(data["source"].clone())?;
            require(
                source.project_id != reference.project_id
                    && !source.purpose.starts_with("holdout:")
                    && source.sha256 == reference.sha256
                    && source.size == reference.size
                    && source.media_type == reference.media_type
                    && source.revision == reference.revision,
                "转交版本与来源不符",
            )?;
            let directory = self
                .extension_service::<ports::MaterialDirectory>()
                .ok_or_else(|| err("permission_denied", "材料授权来源不可用"))?;
            let origin = directory.0.open(&source.project_id)?;
            let resolved = origin.resolve_material(&source, read, depth + 1)?;
            require(delivery == resolved.delivery, "材料归属或规范已变化")?;
            resolved.bytes
        } else {
            let id = match data["location"].as_str() {
                None if !data
                    .as_object()
                    .is_some_and(|d| d.contains_key("location") || d.contains_key("delivery")) =>
                {
                    &reference.material_id
                }
                Some("original" | "alias") => {
                    let d = delivery
                        .as_ref()
                        .ok_or_else(|| err("storage", "文件交付记录缺失"))?;
                    require(
                        d.owner.project_id == reference.project_id && data["source"].is_null(),
                        "文件原件不属于本项目",
                    )?;
                    if data["location"] == "alias" {
                        let (_, original) = self.material_record(&d.source)?;
                        require(
                            original.immutable
                                && original.data["location"] == "original"
                                && original.data["delivery"] == data["delivery"],
                            "文件原交付已变化",
                        )?;
                    } else {
                        require(d.source == *reference, "文件原版本与交付不符")?;
                    }
                    &d.source.material_id
                }
                _ => return Err(err("storage", "材料位置无效")),
            };
            if !matches!(read, Read::Metadata) {
                let artifact: Artifact = decode(
                    one(self.store.as_ref(), "artifact", id)?
                        .value
                        .ok_or_else(|| err("not_found", "材料文件记录已丢失"))?,
                )?;
                require(
                    artifact.id == *id
                        && artifact.sha256 == reference.sha256
                        && artifact.project_id == self.store.project_id()
                        && artifact.media_type == reference.media_type,
                    "材料引用与封存文件不符",
                )?;
                Some(match read {
                    Read::Range { start, end } => self.material_slice(
                        &artifact,
                        reference,
                        start,
                        end,
                        &data["block_digests"],
                    )?,
                    _ => self.artifacts.read_binary(&artifact)?,
                })
            } else {
                None
            }
        };
        if let Some(body) = &bytes {
            if matches!(read, Read::Full) {
                reference.verify(body)?;
            }
            if !record.immutable {
                let (after, active) = self.material_record(reference)?;
                require(
                    version(&after) == witness && active.data["revocation"].is_null(),
                    "材料授权已变化",
                )?;
            }
        }
        Ok(ResolvedMaterial {
            witness,
            delivery,
            bytes,
        })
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
        self.seal_scoped_material(project, name, purpose, "tool", bytes)
    }

    /// The isolation key comes from Host-owned request context, never a
    /// reducer-supplied file path or subject.
    pub fn seal_scoped_material(
        &self,
        project: &str,
        name: &str,
        purpose: &str,
        isolation: &str,
        bytes: &[u8],
    ) -> Result<MaterialRef> {
        let mut request = configuration_hash(&(project, name, purpose, MaterialRef::digest(bytes)));
        if isolation != "tool" {
            request = configuration_hash(&(isolation, request));
        }
        self.publish_material(
            project,
            Body::Bytes(bytes),
            Intake {
                request: &request,
                author: isolation,
                name,
                purpose,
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
            Body::Bytes(bytes),
            Intake {
                request,
                author,
                name: &reference.name,
                purpose: &reference.purpose,
                parent,
                origin: Origin::Human,
            },
        )
    }

    pub fn upload_material_stream(
        &self,
        request: &str,
        author: &str,
        reference: &MaterialRef,
        parent: Option<&MaterialRef>,
        source: &mut dyn ports::MaterialReader,
    ) -> Result<MaterialRef> {
        self.publish_material(
            &reference.project_id,
            Body::Upload(reference, source),
            Intake {
                request,
                author,
                name: &reference.name,
                purpose: &reference.purpose,
                parent,
                origin: Origin::Human,
            },
        )
    }

    /// The operator can grant access only to a project-owned original.
    pub fn share_material(
        &self,
        target: &Engine,
        reference: &MaterialRef,
        request_id: &str,
        author: &str,
    ) -> Result<MaterialRef> {
        require(
            self.material_record(reference)?.1.data["source"].is_null(),
            "未经原项目授权不能转授材料",
        )?;
        self.grant_material(
            target,
            reference,
            request_id,
            author,
            &reference.purpose,
            false,
        )
    }

    /// Only Host-authorized service edges can transitively forward a service
    /// loan. Every read traverses the full chain of exact, revocable grants.
    pub fn forward_service_file(
        &self,
        target: &Engine,
        reference: &MaterialRef,
        request_id: &str,
        purpose: &str,
    ) -> Result<MaterialRef> {
        let (_, record) = self.material_record(reference)?;
        require(
            matches!(purpose, "input" | "result")
                && !reference.purpose.starts_with("discussion:")
                && (record.data["source"].is_null() || record.data["service_edge"] == true),
            "此材料没有服务转交授权",
        )?;
        self.grant_material(target, reference, request_id, "service.call", purpose, true)
    }

    pub fn share_archive(
        &self,
        target: &Engine,
        reference: &MaterialRef,
        request_id: &str,
    ) -> Result<MaterialRef> {
        require(
            self.material_record(reference)?.1.data["source"].is_null()
                && reference.purpose == "domain-package"
                && reference.media_type == "application/zip",
            "归档不属于构建项目",
        )?;
        self.grant_material(
            target,
            reference,
            request_id,
            "workflow.delegation",
            "package",
            false,
        )
    }

    fn grant_material(
        &self,
        target: &Engine,
        reference: &MaterialRef,
        request_id: &str,
        author: &str,
        purpose: &str,
        service_edge: bool,
    ) -> Result<MaterialRef> {
        require(
            !reference.purpose.starts_with("holdout:")
                && !request_id.is_empty()
                && request_id.len() <= 256
                && !author.is_empty()
                && author.len() <= 256,
            "独立留验材料不得跨项目转交，授权操作须有来源",
        )?;
        let project = target
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "缺少目标项目"))?;
        require(project != reference.project_id, "不可向本项目重复授权")?;
        let resolved = self.resolve_material(reference, Read::Full, 0)?;
        let command_id = format!("material-seal:{request_id}");
        // Preserve old operation fingerprints, including the old archive purpose.
        let fingerprint = configuration_hash(&(
            &project,
            author,
            &reference.name,
            &reference.purpose,
            Option::<&MaterialRef>::None,
            Some(reference),
            Origin::External,
            &reference.sha256,
        ));
        let pin = if let Some(receipt) = target.store.replay_commit(&command_id, &fingerprint)? {
            decode(receipt.result)?
        } else {
            let id = stable_object_id(target.store.as_ref(), &command_id, "material")?;
            let pin = MaterialRef {
                project_id: project.clone(),
                material_id: id.clone(),
                purpose: purpose.to_owned(),
                ..reference.clone()
            };
            let mut row = record(
                "file_material",
                id.clone(),
                Scope::project(project),
                pin.name.clone(),
                pin.revision,
                None,
                json!({"reference":pin,"location":"grant","source":reference,"author":author,"request_id":request_id,
                    "delivery":resolved.delivery, "service_edge":service_edge}),
                false,
            );
            row.id = key(&id);
            let resource = ResourceKey::new("governance", &row.id);
            let receipt = target.store.commit_changes(&PreparedChangeSet {
                command_id,
                fingerprint,
                read_set: ReadSet::new(vec![ResourceVersion {
                    resource: resource.clone(),
                    revision: 0,
                }])?,
                changes: vec![ResourceChange {
                    resource,
                    value: target.store.encode_runtime_record(&row)?,
                }],
                result: json!(pin),
                time: now() as i64,
            })?;
            decode(receipt.result)?
        };
        target.validate_material(&pin)?;
        Ok(pin)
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
        mut body: Body<'_>,
        intake: Intake<'_>,
    ) -> Result<MaterialRef> {
        let Intake {
            request,
            author,
            name,
            purpose,
            parent,
            origin,
        } = intake;
        self.material_scope(project)?;
        MaterialRef::validate_name(name, purpose)?;
        require(
            !request.is_empty()
                && request.len() <= 256
                && !author.is_empty()
                && author.len() <= 256,
            "材料大小或操作标识不合法",
        )?;
        let (digest, size, blocks) = match &mut body {
            Body::Bytes(bytes) => (
                MaterialRef::digest(bytes),
                bytes.len() as u64,
                bytes
                    .chunks(BLOCK)
                    .map(MaterialRef::digest)
                    .collect::<Vec<_>>(),
            ),
            Body::Upload(pin, source) => (
                pin.sha256.clone(),
                pin.size,
                self.artifacts.verify_upload(pin, *source)?,
            ),
        };
        let fingerprint = configuration_hash(&(
            project,
            author,
            name,
            purpose,
            parent,
            Option::<&MaterialRef>::None,
            origin,
            &digest,
        ));
        let command_id = format!("material-seal:{request}");
        if let Some(receipt) = self.store.replay_commit(&command_id, &fingerprint)? {
            if receipt.result["rejected"] == true {
                return Err(err("invalid_material", "此文件未通过格式检查"));
            }
            let pin = decode(receipt.result)?;
            self.validate_material(&pin)?;
            return Ok(pin);
        }
        let mut versions = Vec::new();
        let revision = if let Some(prior) = parent {
            versions.push(self.material_witness(prior)?);
            require(
                prior.purpose == purpose && self.material_record(prior)?.1.data["source"].is_null(),
                "换版只能由原项目执行，不能修改材料用途",
            )?;
            prior
                .revision
                .checked_add(1)
                .ok_or_else(|| err("invalid_params", "材料版本溢出"))?
        } else {
            1
        };
        let identified = match &mut body {
            Body::Bytes(bytes) => self.artifacts.material_type(name, bytes),
            Body::Upload(_, source) => self.artifacts.upload_type(name, *source),
        };
        let (media_type, rejection) = match identified {
            Ok(mime) => (mime, None),
            Err(error) if error.code == "invalid_material" || error.code == "invalid_params" => {
                ("application/octet-stream".to_owned(), Some(error))
            }
            Err(error) => return Err(error),
        };
        let role = if purpose.starts_with("holdout:") || purpose == "trial" {
            FileCustodian::Verifier
        } else if purpose.starts_with("discussion:") {
            FileCustodian::Discussion
        } else if origin == Origin::Human {
            FileCustodian::Intake
        } else if matches!(purpose, "domain-package" | "package") {
            FileCustodian::Builder
        } else {
            FileCustodian::Processor
        };
        let domain = self.material_domain(project)?;
        // Content addressing never crosses the project, caller's isolation
        // scope, purpose or trust boundary. A new name needs only a local pin.
        let content = configuration_hash(&(
            "material-body/v1",
            project,
            &domain,
            author,
            purpose,
            origin,
            &media_type,
            &digest,
            rejection.is_some(),
        ));
        let body_id = stable_object_id(self.store.as_ref(), &content, "material")?;
        let body_row = one(self.store.as_ref(), "governance", &key(&body_id))?;
        let alias = body_row.value.is_some();
        let material_id = if alias {
            stable_object_id(self.store.as_ref(), &command_id, "material")?
        } else {
            body_id.clone()
        };
        let mut reference = MaterialRef {
            project_id: project.into(),
            material_id: material_id.clone(),
            revision,
            sha256: digest,
            name: name.into(),
            size,
            media_type,
            purpose: purpose.into(),
        };
        let mut changes = vec![];
        let delivery = if alias {
            let original = restored(self, &body_row)?;
            let d: FileDelivery = decode(original.data["delivery"].clone())?;
            require(
                original.immutable
                    && original.data["location"] == "original"
                    && d.source.material_id == body_id
                    && d.owner.domain_id == domain
                    && d.owner.role == role
                    && original.data["author"] == author
                    && d.source.purpose == purpose
                    && d.status
                        == if rejection.is_some() {
                            "rejected"
                        } else {
                            "sealed"
                        },
                "文件保管范围不符",
            )?;
            reference.revision = d.revision;
            if rejection.is_none() {
                d.validate(&reference)?;
                self.read_material(&d.source)?;
            }
            versions.push(version(&body_row));
            d
        } else {
            let delivery = FileDelivery::new(&reference, domain, role, rejection.is_some())?;
            let mut seal = ArtifactSeal::binary(
                material_id.clone(),
                &material_owner(self.store.project_id().as_deref())?,
                &reference.media_type,
                &[],
                origin,
            )?;
            seal.artifact.sha256 = reference.sha256.clone();
            seal.bytes = size;
            let sealed = match body {
                Body::Bytes(bytes) => self.artifacts.seal_binary(&seal, bytes)?,
                Body::Upload(_, source) => self.artifacts.seal_upload(&seal, source)?,
            };
            require(
                json!(sealed) == json!(seal.artifact),
                "封存回执与原身份不符",
            )?;
            changes.push(ResourceChange {
                resource: ResourceKey::new("artifact", &material_id),
                value: json!(sealed),
            });
            delivery
        };
        let mut row = record(
            if rejection.is_some() {
                "file_rejection"
            } else {
                "file_material"
            },
            material_id.clone(),
            self.store
                .project_id()
                .map_or_else(Scope::global, Scope::project),
            name.into(),
            reference.revision,
            None,
            json!({"reference":reference,"parent":parent,"author":author,"request_id":request,
                "location":if alias {"alias"} else {"original"},"delivery":delivery,
                "rejection":rejection.as_ref().map(|e|json!({"code":e.code,"reason":e.message}))}),
            true,
        );
        // The immutable pin, never an upload claim or sidecar, vouches
        // for every complete block needed to verify a range read.
        if size > BLOCK as u64 && rejection.is_none() {
            row.data["block_digests"] = json!(blocks);
        }
        row.id = key(&material_id);
        changes.push(ResourceChange {
            resource: ResourceKey::new("governance", &row.id),
            value: self.store.encode_runtime_record(&row)?,
        });
        versions.extend(changes.iter().map(|c| ResourceVersion {
            resource: c.resource.clone(),
            revision: 0,
        }));
        let result = self.store.commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: ReadSet::new(versions)?,
            changes,
            result: if rejection.is_some() {
                json!({"rejected":true,"material_id":material_id})
            } else {
                json!(reference)
            },
            time: now() as i64,
        })?;
        if let Some(error) = rejection {
            return Err(error);
        }
        decode(result.result)
    }
}

impl crate::MaterialAccess for Engine {
    fn read_material(&self, reference: &MaterialRef) -> Result<Vec<u8>> {
        let bytes = Engine::read_material(self, reference)?;
        reference.verify(&bytes)?;
        Ok(bytes)
    }

    fn seal_material(
        &self,
        project: &str,
        name: &str,
        purpose: &str,
        isolation: &str,
        bytes: &[u8],
    ) -> Result<MaterialRef> {
        MaterialRef::validate_name(name, purpose)?;
        require(!bytes.is_empty(), "封存材料不能为空")?;
        self.seal_scoped_material(project, name, purpose, isolation, bytes)
    }
}

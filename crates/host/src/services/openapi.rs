//! OpenAPI 3.1 for one published service version, generated from its public contract and the
//! shared shapes in `schemas/service-api.schema.json`. The document describes the REST binding
//! (`rest.rs`) with the concrete project, service and version in the paths, so a generated
//! client needs no further configuration than a base URL and a token.
use super::*;

const SHARED: &str = include_str!("../../../../schemas/service-api.schema.json");
const PROBLEM: &str = "#/components/responses/Problem";

/// Rewrites `#/$defs/X` references of the shared schema file to OpenAPI component references.
fn relocate(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(target)) = map.get_mut("$ref")
                && let Some(name) = target.strip_prefix("#/$defs/")
            {
                *target = format!("#/components/schemas/{name}");
            }
            map.values_mut().for_each(relocate);
        }
        Value::Array(items) => items.iter_mut().for_each(relocate),
        _ => {}
    }
}

/// A package schema embedded as a component. Its own `#/...` references must keep resolving
/// inside it, so a schema that has any gets a `$id` and becomes its own schema resource.
fn embedded(schema: &Value, id: String) -> Value {
    let mut out = if schema.is_object() {
        schema.clone()
    } else {
        json!({})
    };
    if out.get("$id").is_none() && out.to_string().contains("\"$ref\":\"#") {
        out["$id"] = json!(id);
    }
    out
}

fn reference(name: &str) -> Value {
    json!({"$ref": format!("#/components/schemas/{name}")})
}

fn json_body(schema: Value, required: bool) -> Value {
    json!({"required": required, "content": {"application/json": {"schema": schema}}})
}

fn ok(description: &str, schema: Value) -> Value {
    json!({"description": description, "content": {"application/json": {"schema": schema}}})
}

fn operation(id: &str, summary: &str, responses: Value) -> Value {
    let mut responses = responses;
    responses["default"] = json!({"$ref": PROBLEM});
    json!({"operationId": id, "summary": summary, "responses": responses})
}

fn param(name: &str, place: &str, required: bool, schema: Value, description: &str) -> Value {
    json!({"name": name, "in": place, "required": required, "schema": schema, "description": description})
}

fn idempotency(target: &str) -> Value {
    param(
        "Idempotency-Key",
        "header",
        false,
        json!({"type":"string","minLength":1,"maxLength":256}),
        &format!("等同正文的 `{target}`。重试同一操作时使用同一个值。"),
    )
}

fn paging() -> Vec<Value> {
    vec![
        param(
            "limit",
            "query",
            false,
            json!({"type":"integer","minimum":1,"maximum":256}),
            "每页条数",
        ),
        param(
            "cursor",
            "query",
            false,
            json!({"type":"integer","minimum":0}),
            "上一页的 next_cursor",
        ),
    ]
}

fn stream(description: &str) -> Value {
    json!({"description": description, "content": {"text/event-stream": {"schema": {"type":"string"}}}})
}

fn with_params(mut op: Value, params: Vec<Value>) -> Value {
    op["parameters"] = json!(params);
    op
}

fn with_body(mut op: Value, body: Value) -> Value {
    op["requestBody"] = body;
    op
}

/// Component schemas: every shared shape plus the service's own input, output and bodies.
fn components(def: &Value, service: &str, version: u64) -> Result<Value> {
    let shared: Value = serde_json::from_str(SHARED).map_err(|_| invalid())?;
    let mut schemas = shared["$defs"].clone();
    relocate(&mut schemas);
    let urn = |part: &str| format!("urn:devdesk:service:{service}:{version}:{part}");
    schemas["Input"] = embedded(&def["input_schema"], urn("input"));
    schemas["Output"] = embedded(&def["output_schema"], urn("output"));
    schemas["Request"] = json!({"allOf": [reference("ServiceSnapshot"), {"type":"object","properties": {
        "input": {"anyOf": [reference("Input"), {"type":"null"}]},
        "result": {"anyOf": [reference("Output"), {"type":"null"}]}
    }}]});
    schemas["RequestPage"] = json!({"type":"object","required":["items","next_cursor"],"properties":{
        "items":{"type":"array","items":reference("Request")},"next_cursor":{"type":["integer","null"]}}});
    let modes = def["modes"].clone();
    schemas["SubmitBody"] = json!({"type":"object","required":["input"],"properties":{
        "input": reference("Input"),
        "interaction_mode": {"enum": if modes.is_array() { modes } else { json!(["none"]) }},
        "files": {"type":"array","items":{"type":"string"},"description":"上传提交后得到的 file_id，按顺序"},
        "request_key": {"type":"string","minLength":1,"maxLength":256,"description":"也可用 Idempotency-Key 请求头"}
    }});
    let interactions = def["interactions"].as_array().cloned().unwrap_or_default();
    let mut actions: Vec<Value> = interactions
        .iter()
        .flat_map(|i| i["actions"].as_array().cloned().unwrap_or_default())
        .collect();
    actions.dedup();
    let answers: Vec<Value> = interactions
        .iter()
        .enumerate()
        .map(|(n, i)| embedded(&i["answer_schema"], urn(&format!("answer:{n}"))))
        .collect();
    schemas["RespondBody"] = json!({"type":"object","required":["action","revision"],"properties":{
        "action": if actions.is_empty() { json!({"type":"string"}) } else { json!({"enum": actions}) },
        "answer": if answers.is_empty() { json!({}) } else { json!({"anyOf": answers}) },
        "revision": {"type":"integer","description":"待办的 revision"},
        "sha256": reference("Sha256"),
        "files": {"type":"array","items":{"type":"string"}},
        "assertion": {"type":"object"},
        "signature": {"type":"string"},
        "command_id": {"type":"string","description":"也可用 Idempotency-Key 请求头"}
    }});
    schemas["CancelBody"] = json!({"type":"object","properties":{"reason":{"type":"string"},
        "command_id":{"type":"string"}}});
    schemas["AcknowledgeBody"] = json!({"type":"object","required":["file_id","revision","sha256"],"properties":{
        "file_id":reference("Identifier"),"revision":{"type":"integer"},"sha256":reference("Sha256"),
        "command_id":{"type":"string"}}});
    Ok(json!({
        "schemas": schemas,
        "securitySchemes": {"bearer": {"type":"http","scheme":"bearer",
            "description":"操作员用 service.grant 签发的 ds_ 令牌。只给网站后端，不进浏览器和 URL。"}},
        "responses": {"Problem": {"description":"RFC 9457 问题详情；code 是稳定错误码",
            "content": {"application/problem+json": {"schema": reference("ServiceProblem")}}}}
    }))
}

/// Paths for the service scope prefix: describe, OpenAPI, requests, events, resources, uploads.
fn scope_paths(def: &Value, prefix: &str) -> Value {
    let mut paths = json!({});
    paths[prefix] = json!({"get": operation("describe", "读取服务契约", json!({"200": ok("公开契约", json!({"type":"object"}))}))});
    paths[format!("{prefix}/openapi")] = json!({"get": operation("openapi", "本文档", json!({"200": ok("OpenAPI 3.1", json!({"type":"object"}))}))});
    let created = json!({"description":"已受理；Location 指向请求",
        "headers":{"Location":{"schema":{"type":"string"}}},
        "content":{"application/json":{"schema":reference("ServiceReceipt")}}});
    paths[format!("{prefix}/requests")] = json!({
        "post": with_params(with_body(operation("submit", "提交请求", json!({"201": created})),
            json_body(reference("SubmitBody"), true)), vec![idempotency("request_key")]),
        "get": with_params(operation("listRequests", "列出可见请求", json!({"200": ok("一页请求", reference("RequestPage"))})), paging())
    });
    paths[format!("{prefix}/events")] = json!({"get": with_params(
    operation("scopeEvents", "本服务版本下调用方可见的全部事件（SSE）", json!({"200": stream("SSE；id 是全局游标")})),
    vec![
        param("Last-Event-ID", "header", false, json!({"type":"string"}), "断线续接"),
        param("cursor", "query", false, json!({"type":"integer","minimum":0}), "起始游标，默认 0"),
    ])});
    for (name, schema) in def["resources"].as_object().into_iter().flatten() {
        let state = json!({"type":"object","required":["revision","value"],"properties":{
            "revision":{"type":"integer","minimum":0},"value":{"anyOf":[schema.clone(),{"type":"null"}]}}});
        paths[format!("{prefix}/queries/{name}")] = json!({"post": with_body(
            operation(&format!("query_{name}"), "读取私有资源", json!({"200": ok("当前值", state.clone())})),
            json_body(json!({"type":"object","required":["target"],"properties":{"target":{"type":"string"}}}), true))});
        paths[format!("{prefix}/commands/{name}")] = json!({"post": with_params(with_body(
            operation(&format!("command_{name}"), "条件写入私有资源", json!({"200": ok("写入后的值", state)})),
            json_body(json!({"type":"object","required":["target","expected_revision","input"],"properties":{
                "target":{"type":"string"},"expected_revision":{"type":"integer"},"input":schema,
                "command_id":{"type":"string"}}}), true)), vec![idempotency("command_id")])});
    }
    if def["max_files"].as_u64().unwrap_or(0) > 0 {
        let upload = param(
            "upload",
            "path",
            true,
            json!({"type":"string"}),
            "upload_id",
        );
        paths[format!("{prefix}/uploads")] = json!({"post": with_params(with_body(
            operation("uploadBegin", "开始上传", json!({"201": ok("upload_id、offset、chunk_size", json!({"type":"object"}))})),
            json_body(json!({"type":"object","required":["name","size","sha256"],"properties":{
                "name":{"type":"string"},"size":{"type":"integer"},"sha256":reference("Sha256"),
                "media_type":{"type":"string"},"command_id":{"type":"string"}}}), true)),
            vec![idempotency("command_id")])});
        paths[format!("{prefix}/uploads/{{upload}}/chunks")] = json!({"post": with_params(with_body(
            operation("uploadChunk", "追加一块", json!({"200": ok("新的偏移量", json!({"type":"object"}))})),
            json!({"required":true,"content":{"application/octet-stream":{"schema":{"type":"string","contentMediaType":"application/octet-stream"}}}})),
            vec![upload.clone(),
                param("offset", "query", true, json!({"type":"integer","minimum":0}), "本块起点"),
                param("sha256", "query", true, reference("Sha256"), "本块摘要")])});
        for (action, summary) in [("commit", "提交上传，得到 file_id"), ("cancel", "放弃上传")]
        {
            paths[format!("{prefix}/uploads/{{upload}}/{action}")] = json!({"post": with_params(
                operation(&format!("upload_{action}"), summary, json!({"200": ok("结果", json!({"type":"object"}))})),
                vec![upload.clone()])});
        }
    }
    paths
}

/// Paths addressed by request id.
fn request_paths() -> Value {
    let id = param(
        "request",
        "path",
        true,
        json!({"type":"string"}),
        "request_id",
    );
    let command = |op: &str, summary: &str, body: &str, extra: Vec<Value>| {
        let mut params = vec![id.clone(), idempotency("command_id")];
        params.extend(extra);
        json!({"post": with_params(with_body(
            operation(op, summary, json!({"200": ok("请求快照", reference("Request"))})),
            json_body(reference(body), false)), params)})
    };
    json!({
        "/v1/requests/{request}": {"get": with_params(
            operation("getRequest", "读取请求", json!({"200": ok("请求快照", reference("Request"))})), vec![id.clone()])},
        "/v1/requests/{request}/files": {"get": with_params(
            operation("listFiles", "列出文件", json!({"200": ok("一页文件", json!({"type":"object","properties":{
                "items":{"type":"array","items":reference("ServiceFileMeta")},"next_cursor":{"type":["integer","null"]}}}))})),
            [vec![id.clone()], paging()].concat())},
        "/v1/requests/{request}/files/{file}": {"get": with_params(
            operation("downloadFile", "下载文件；核对 ETag 与 sha256", json!({"200": {"description":"文件字节",
                "content":{"application/octet-stream":{"schema":{"type":"string","contentMediaType":"application/octet-stream"}}}}})),
            vec![id.clone(), param("file", "path", true, json!({"type":"string"}), "file_id"),
                param("revision", "query", true, json!({"type":"integer","minimum":1}), "文件修订")])},
        "/v1/requests/{request}/events": {"get": with_params(
            operation("requestEvents", "单个请求的事件（SSE），到终态结束", json!({"200": stream("SSE；id 是请求内 seq")})),
            vec![id.clone(), param("Last-Event-ID", "header", false, json!({"type":"string"}), "断线续接"),
                param("cursor", "query", false, json!({"type":"integer","minimum":0}), "起始 seq")])},
        "/v1/requests/{request}/interaction-link": {"get": with_params(
            operation("interactionLink", "待人签署时的 Host 页面路径", json!({"200": ok("链接", reference("ServiceInteractionLinkResult"))})),
            vec![id.clone()])},
        "/v1/requests/{request}/cancel": command("cancel", "申请取消", "CancelBody", vec![]),
        "/v1/requests/{request}/acknowledge": command("acknowledge", "签收交付文件", "AcknowledgeBody", vec![]),
        "/v1/requests/{request}/interactions/{interaction}/respond": command("respond", "答复待办", "RespondBody",
            vec![param("interaction", "path", true, json!({"type":"string"}), "interaction_id")]),
    })
}

/// The OpenAPI document for one service version of one project. `def` is the public contract.
pub(super) fn document(def: &Value, project: &str) -> Result<Value> {
    let service = text(def, "id")?;
    let version = def["version"].as_u64().ok_or_else(invalid)?;
    let prefix = format!("/v1/projects/{project}/services/{service}/versions/{version}");
    let mut paths = scope_paths(def, &prefix);
    if let (Some(target), Some(more)) = (paths.as_object_mut(), request_paths().as_object()) {
        target.extend(more.clone());
    }
    Ok(json!({
        "openapi": "3.1.0",
        "jsonSchemaDialect": "https://json-schema.org/draft/2020-12/schema",
        "info": {"title": def["title"].as_str().unwrap_or(service), "version": version.to_string(),
            "description": "DevDesk 领域服务的 REST 绑定。与 JSON-RPC `POST /rpc` 的 service.* 方法等价，错误为 RFC 9457 problem+json。"},
        "servers": [{"url": "/"}],
        "security": [{"bearer": []}],
        "paths": paths,
        "components": components(def, service, version)?,
        "x-devdesk-contract": def,
    }))
}

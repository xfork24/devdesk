//! What a deployment file refers to on this machine: other configurations, certificates and lists.
use super::together::Rules;
use super::*;
use devdesk_adapters::{outbound_http, service_cluster::settings};
use std::path::Path;

fn finding(at: &[&str], expected: &str, found: impl Into<String>) -> Finding {
    let at = at.iter().map(|step| (*step).to_owned()).collect();
    Finding::new(at, Kind::File, expected, found)
}

/// The file, and why it could not be read as a process reads it.
pub(super) fn read(path: &str) -> (Value, Vec<Finding>) {
    let expected = "可以读取的普通文件，权限 600，不是符号链接";
    let reason = match private_config(path) {
        Ok(cfg) if cfg.is_object() => return (cfg, vec![]),
        Ok(_) => {
            return (
                Value::Null,
                vec![finding(&[], "JSON 对象", "其他类型的 JSON")],
            );
        }
        Err(code) => code,
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return (Value::Null, vec![finding(&[], expected, error.to_string())]),
    };
    match serde_json::from_slice::<Value>(&bytes) {
        // Everything else can still be said about a file that others may read.
        Ok(cfg) if cfg.is_object() && reason == "private_config_required" => {
            (cfg, vec![finding(&[], expected, "权限不对，或是符号链接")])
        }
        Ok(_) => (Value::Null, vec![finding(&[], "JSON 对象", "其他内容")]),
        Err(error) => {
            let (line, column) = (error.line(), error.column());
            let found = format!("第 {line} 行第 {column} 列不是有效的 JSON");
            (Value::Null, vec![finding(&[], "有效的 JSON", found)])
        }
    }
}

/// The other configurations a file names, with what each of them is for.
pub(super) fn named(who: Who, cfg: &Value) -> Vec<(Who, String)> {
    let texts = |values: Vec<&Value>, who: Who| -> Vec<_> {
        let paths = values.into_iter().filter_map(Value::as_str);
        let paths = paths.filter(|path| Path::new(path).is_absolute());
        paths.map(|path| (who, path.to_owned())).collect()
    };
    let map = |field: &str| cfg[field].as_object().into_iter().flat_map(|m| m.values());
    let mut found = match who {
        Who::Control => texts(map("catalog").collect(), Who::Control),
        Who::Runtime => texts(
            cfg["runtime_pool"]
                .as_array()
                .into_iter()
                .flatten()
                .collect(),
            who,
        ),
        _ => vec![],
    };
    if matches!(who, Who::Control | Who::Runtime | Who::Adapter) {
        found.extend(texts(map("delegate_files").collect(), Who::Peer));
    }
    found
}

/// Two configurations of one process may not write the same scope or offer the same service.
/// `all`: the main one first, then the others in the order of `named`.
pub(super) fn twice(who: Who, all: &[Value]) -> Option<Finding> {
    let role = who.role()?;
    let members = all[0][if role == Role::Control {
        "catalog"
    } else {
        "runtime_pool"
    }]
    .clone();
    let members = members
        .as_object()
        .map(|m| m.len())
        .or(members.as_array().map(Vec::len));
    let all = &all[..all.len().min(1 + members.unwrap_or(0))];
    members::distinct(role, &mut all.iter().filter(|cfg| !cfg.is_null())).err()?;
    let field = if role == Role::Control {
        "catalog"
    } else {
        "runtime_pool"
    };
    let expected = "作用域（tenant 与 namespace）和服务身份都不重复的配置";
    let mut found = finding(&[field], expected, "两份配置相同");
    found.kind = Kind::Conflict;
    Some(found)
}

pub(super) fn rules(who: Who, cfg: &Value, found: &mut Vec<Finding>) {
    let rules = Rules { cfg, found };
    let mut new = vec![];
    let authorities: &[&[&str]] = match who {
        Who::Agent => &[&["control_ca"]],
        _ => &[
            &["adapter_ca"],
            &["alerts", "ca"],
            &["durability", "manager", "authority"],
            &["object_store", "authority"],
            &["mirror", "object_store", "authority"],
        ],
    };
    for at in authorities {
        new.extend(certificate(
            at,
            at.iter().fold(cfg, |value, step| &value[*step]),
        ));
    }
    for (name, model) in cfg["models"].as_object().into_iter().flatten() {
        new.extend(certificate(&["models", name, "ca"], &model["ca"]));
    }
    if let Some(database) = cfg["database"].as_str()
        && rules.sound(&["database"])
        && settings::authority(database).is_err()
    {
        let expected = "sslrootcert 指向可以读取的 PEM 证书";
        new.push(finding(&["database"], expected, "不能读取，或没有证书"));
    }
    for at in [
        &["object_store", "credentials_file"][..],
        &["mirror", "object_store", "credentials_file"],
    ] {
        let path = at.iter().fold(cfg, |value, step| &value[*step]);
        if path
            .as_str()
            .is_some_and(|path| private_config(path).is_err())
        {
            let expected = "可以读取的 JSON 文件，权限 600，不是符号链接";
            new.push(finding(at, expected, "不能使用的文件"));
        }
    }
    if cfg["withdrawals_file"].is_string() && admission::live_policy(cfg).is_err() {
        let expected = "权限 600 的 JSON，version 为 1，digests、grants、key_ids 为文本数组";
        new.push(finding(&["withdrawals_file"], expected, "不能使用的文件"));
    }
    if let Some(root) = cfg["web_root"].as_str()
        && !Path::new(root).join("cluster.html").is_file()
    {
        let expected = "Web Core 的构建目录，其中有 cluster.html";
        new.push(finding(&["web_root"], expected, "没有 cluster.html"));
    }
    rules.found.extend(new);
}

fn certificate(at: &[&str], path: &Value) -> Option<Finding> {
    let path = path.as_str()?;
    let whole = std::fs::read(path).ok();
    let usable = whole.is_some_and(|pem| outbound_http::Client::inside(Some(&pem)).is_ok());
    (!usable).then(|| finding(at, "可以读取的 PEM 证书文件", "不能读取，或没有证书"))
}

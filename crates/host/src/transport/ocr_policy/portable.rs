//! Stateless subset available to the leased worker. The caller owns the
//! immutable file set and checks the signed service operation list. Never
//! interpret an effect's OCR profile, path, endpoint, credential or engine.
use super::*;

pub(crate) fn portable(
    args: &Value,
    engines: &Value,
    files: &[Value],
    check: impl Fn(Duration) -> Result<()>,
) -> Result<Value> {
    require(args.get("ocr").is_none(), "识别引擎必须来自冻结服务契约")?;
    match args["operation"].as_str() {
        Some("recognize") => recognize(args, engines, files, check),
        Some("sheet_write" | "workbook") => {
            check(Duration::from_secs(90))?;
            sheet(args)
        }
        _ => Err(err("invalid_params", "当前执行池不支持该材料操作")),
    }
}

fn recognize(
    args: &Value,
    engines: &Value,
    files: &[Value],
    check: impl Fn(Duration) -> Result<()>,
) -> Result<Value> {
    let ids = args["materials"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= files.len())
        .ok_or_else(|| err("invalid_params", "识别需要当前调用的材料"))?;
    let mut inputs = vec![];
    let mut sizes = vec![];
    for id in ids {
        let item = files
            .iter()
            .find(|f| id.is_string() && f["file_id"] == *id)
            .ok_or_else(|| err("invalid_params", "材料不属于当前调用"))?;
        let name = item["filename"]
            .as_str()
            .filter(|n| !n.is_empty() && !n.contains(['/', '\\']))
            .ok_or_else(|| err("invalid_params", "材料文件名无效"))?;
        let bytes = item["content_base64"]
            .as_str()
            .and_then(|s| STANDARD.decode(s).ok())
            .ok_or_else(|| err("invalid_params", "材料编码无效"))?;
        let digest = MaterialRef::digest(&bytes);
        require(
            item.get("sha256").is_none_or(|s| *s == digest),
            "输入摘要不匹配",
        )?;
        sizes.push(bytes.len() as u64);
        inputs.push(json!({"name":name,"content_base64":item["content_base64"],"sha256":digest}));
    }
    let models = on_device_models();
    let profile = if engines.is_array() {
        chosen(&json!({"engines":engines}), &models)?
    } else {
        require(engines["id"] == "runtime", "OCR 服务授权无效")?;
        engines.clone()
    };
    let context = json!({"batch_id":profile["batch_id"],"selected":profile["id"],"profiles":[profile],"local_models":models});
    let mut request = json!({"operation":"recognize","materials":inputs});
    for key in ["regions", "document"] {
        if let Some(value) = args.get(key) {
            request[key] = value.clone();
        }
    }
    let mut result = recognition_batches::run(&request, &sizes, |batch| {
        check(recognition_batches::process_timeout(&batch))?;
        run_with_context(&batch, Some(&context))
    })
    .map_err(|failure| failure.0)?;
    let outputs = result["materials"]
        .as_array_mut()
        .filter(|out| out.len() == inputs.len())
        .ok_or_else(|| err("invalid_response", "OCR 材料回执数量不一致"))?;
    for ((output, input), id) in outputs.iter_mut().zip(&inputs).zip(ids) {
        require(
            output["sha256"] == input["sha256"],
            "OCR 材料回执摘要不匹配",
        )?;
        output["file_id"] = id.clone();
    }
    Ok(result)
}

fn sheet(args: &Value) -> Result<Value> {
    let name = args["filename"]
        .as_str()
        .filter(|s| {
            s.ends_with(".xlsx")
                && s.len() > 5
                && s.len() <= 128
                && !s.contains(['/', '\\'])
                && !s.chars().any(char::is_control)
        })
        .ok_or_else(|| err("invalid_params", "需要不含路径的 .xlsx 文件名"))?;
    require(
        args.get("materials")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
        "生成工作簿不接受输入文件",
    )?;
    let mut request = json!({"operation":args["operation"],"materials":[],"filename":name});
    let field = if args["operation"] == "workbook" {
        "workbook"
    } else {
        "document"
    };
    require(args[field].is_object(), "缺少工作簿定义")?;
    request[field] = args[field].clone();
    let mut result = run_with_context(&request, None)?;
    let encoded = result
        .as_object_mut()
        .and_then(|r| r.remove("output_base64"))
        .ok_or_else(|| err("invalid_response", "处理器未返回文档"))?;
    let bytes = encoded
        .as_str()
        .and_then(|s| STANDARD.decode(s).ok())
        .ok_or_else(|| err("invalid_response", "文档编码无效"))?;
    require(
        result["verified"] == true
            && result["sha256"] == MaterialRef::digest(&bytes)
            && container_matches(Some(".xlsx"), &bytes),
        "文档格式、回读或摘要校验失败",
    )?;
    result["output"] = json!({
        "name":name,"filename":name,"sha256":result["sha256"],"size":bytes.len(),
        "content_base64":encoded,"revision":1,
        "media_type":"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    });
    Ok(result)
}

#[cfg(test)]
#[test]
fn portable_rejects_undeclared_materials_overrides_and_paths() {
    let engines = json!(["ocr.local/1"]);
    let files = [json!({"file_id":"mine","content_base64":"YQ==","filename":"x.png"})];
    for args in [
        json!({"operation":"recognize","materials":["other"]}),
        json!({"operation":"recognize","materials":["mine"],"ocr":{"profile":"paid"}}),
        json!({"operation":"sheet_write","filename":"../x.xlsx"}),
        json!({"operation":"workbook","filename":"../x.xlsx","workbook":{}}),
        json!({"operation":"workbook","filename":"x.xlsx","document":{}}),
        json!({"operation":"workbook","filename":"x.xlsx","workbook":{},"materials":["other"]}),
        json!({"operation":"document_capabilities"}),
    ] {
        assert!(portable(&args, &engines, &files, |_| Ok(())).is_err());
    }
    assert!(
        portable(
            &json!({"operation":"recognize","materials":["mine"]}),
            &json!(["never/1"]),
            &files,
            |_| Ok(())
        )
        .is_err()
    );
}

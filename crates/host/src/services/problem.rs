//! RFC 9457 problem details for the REST binding. Every `/v1` failure carries the standard
//! HTTP status of its stable code and the same code as the JSON-RPC binding's `data.code`.
use super::*;
use crate::{HeaderValue, IntoResponse, Response, StatusCode, header};

pub(super) const MEDIA_TYPE: &str = "application/problem+json";
/// Code of a failure the Host could not attribute to the request (a crashed worker task).
pub(super) const INTERNAL: &str = "internal";
/// Members a domain's error data may not overwrite.
const RESERVED: [&str; 6] = ["type", "title", "status", "detail", "instance", "code"];

pub(super) fn status(code: &str) -> StatusCode {
    if code == INTERNAL {
        StatusCode::INTERNAL_SERVER_ERROR
    } else {
        http::error_status(code)
    }
}

fn title(code: &str) -> &'static str {
    match code {
        "unauthenticated" => "未认证",
        "grant_expired" => "凭据已失效",
        "permission_denied" => "无权访问",
        "invalid_params" => "参数无效",
        "not_found" => "不存在",
        "idempotency_conflict" => "幂等键冲突",
        "revision_conflict" => "版本冲突",
        "interaction_closed" => "待办已关闭",
        "interaction_expired" => "待办已过期",
        "rate_limited" => "请求过多",
        "storage_busy" => "暂时繁忙",
        INTERNAL => "内部错误",
        _ => "请求失败",
    }
}

/// The problem object for `e`. `instance` is the request path (never the query string).
pub(super) fn body(e: Error, instance: &str) -> Value {
    let code = e.code.clone();
    let detail = e.message.clone();
    let status = status(&code).as_u16();
    let data = crate::failure(e)["data"].clone();
    let mut out = json!({
        "type": format!("urn:devdesk:problem:{code}"),
        "title": title(&code),
        "status": status,
        "detail": detail,
        "code": code,
        "instance": instance,
    });
    if let (Some(target), Some(extra)) = (out.as_object_mut(), data.as_object()) {
        for (k, v) in extra {
            if !RESERVED.contains(&k.as_str()) {
                target.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

pub(super) fn response(e: Error, instance: &str) -> Response {
    let status = status(&e.code);
    let mut response = (status, body(e, instance).to_string()).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(MEDIA_TYPE));
    match status {
        StatusCode::SERVICE_UNAVAILABLE => {
            headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        StatusCode::TOO_MANY_REQUESTS => {
            headers.insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        }
        StatusCode::UNAUTHORIZED => {
            headers.insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"devdesk-service\""),
            );
        }
        _ => {}
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_carries_the_standard_status_and_the_stable_code() {
        let e = err("grant_expired", "令牌已过期");
        let b = body(e.clone(), "/v1/requests/x");
        assert_eq!(b["status"], 401);
        assert_eq!(b["code"], "grant_expired");
        assert_eq!(b["type"], "urn:devdesk:problem:grant_expired");
        assert_eq!(b["detail"], "令牌已过期");
        assert_eq!(b["instance"], "/v1/requests/x");
        let r = response(e, "/v1/requests/x");
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(r.headers()[header::CONTENT_TYPE], MEDIA_TYPE);
        assert!(r.headers().contains_key(header::WWW_AUTHENTICATE));
        for (code, status) in [
            ("unauthenticated", 401),
            ("permission_denied", 403),
            ("invalid_params", 400),
            ("idempotency_conflict", 409),
            ("interaction_expired", 410),
            ("rate_limited", 429),
            ("storage_busy", 503),
            (INTERNAL, 500),
        ] {
            assert_eq!(body(err(code, "x"), "/")["status"], status, "{code}");
        }
        let busy = response(err("storage_busy", "x"), "/");
        assert_eq!(busy.headers()[header::RETRY_AFTER], "1");
    }

    #[test]
    fn domain_error_data_is_an_extension_member_but_cannot_overwrite_the_core() {
        let e = err("domain_service_rejected", "领域拒绝").with_context(
            "domain handler",
            json!({"reason":"quota","status":999,"code":"spoofed"}),
        );
        let b = body(e, "/v1/x");
        assert_eq!(b["reason"], "quota");
        assert_eq!(b["status"], 403);
        assert_eq!(b["code"], "domain_service_rejected");
    }
}

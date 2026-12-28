//! The gateway against a provider that answers over a real socket.
use super::{super::config::Prices, *};
use std::net::TcpListener;

fn model(port: u16, protocol: Protocol) -> Model {
    Model {
        endpoint: format!("http://127.0.0.1:{port}/v4"),
        protocol,
        name: "stand-in-1".into(),
        credential: Some("provider-credential".into()),
        ca: None,
        context_window: 1000,
        max_output_tokens: 200,
        call_ms: 1000,
        prices: Some(Prices {
            input: 1_000_000,
            cached: 0,
            output: 2_000_000,
        }),
    }
}

/// Reads one request, answers with `reply` and closes. Gives back what it was asked.
fn provider(reply: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let asked = std::thread::spawn(move || {
        let (mut stream, _) = socket.accept().unwrap();
        let (mut seen, mut part) = (vec![], [0u8; 4096]);
        loop {
            let read = stream.read(&mut part).unwrap();
            seen.extend_from_slice(&part[..read]);
            let text = String::from_utf8_lossy(&seen).into_owned();
            let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                let lower = head.to_lowercase();
                let length = lower.split("content-length: ").nth(1).unwrap_or("0");
                let length = length.split("\r\n").next().unwrap();
                body.len() >= length.parse::<usize>().unwrap()
            });
            if whole || read == 0 {
                break;
            }
        }
        stream.write_all(reply.as_bytes()).unwrap();
        String::from_utf8(seen).unwrap()
    });
    (port, asked)
}

fn ask(reply: &'static str) -> Reply {
    let (port, asked) = provider(reply);
    let sent = json!({"model":"stand-in-1","messages":[]});
    let limit = Duration::from_secs(5);
    let answer = exchange(&model(port, Protocol::OpenAi), &sent, limit, || false);
    let seen = asked.join().unwrap();
    assert!(seen.starts_with("POST /v4/chat/completions HTTP/1.1\r\n"));
    assert!(seen.contains("Authorization: Bearer provider-credential\r\n"));
    answer
}

const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"lo\",\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"deliver\",\"arguments\":\"{\\\"a\\\"\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\":1}\"}}]}}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":7,\"prompt_tokens_details\":{\"cached_tokens\":20}}}\n\n\
data: [DONE]\n\n";

#[test]
fn a_whole_answer_is_read_and_counted() {
    let reply = ask(STREAM);
    assert_eq!((reply.outcome, reply.status), (Outcome::Answered, 200));
    assert_eq!(reply.kind, "text/event-stream");
    let said = reply.said.unwrap();
    assert_eq!(said.text, "hello");
    assert_eq!(said.calls, [("deliver".into(), "{\"a\":1}".into())]);
    assert_eq!(
        said.usage(&model(1, Protocol::OpenAi)),
        json!({"input":30,"cached":20,"output":7,"micros":44})
    );
}

#[test]
fn only_a_refusal_before_the_work_costs_nothing() {
    let limited = ask("HTTP/1.1 429 Too Many\r\nRetry-After: 7\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(limited.outcome, Outcome::Refused);
    assert_eq!(
        (limited.setback(), limited.retry_after_ms),
        ("model_rate_limited", 7000)
    );
    for (reply, outcome, code) in [
        ("503 Busy", Outcome::Refused, "model_unavailable"),
        ("401 No", Outcome::Refused, "model_refused"),
        ("302 Elsewhere", Outcome::Refused, "model_refused"),
        ("500 Oops", Outcome::Unknown, ""),
        ("502 Bad", Outcome::Unknown, ""),
        ("504 Late", Outcome::Unknown, ""),
        ("408 Late", Outcome::Unknown, ""),
    ] {
        let text = format!(
            "HTTP/1.1 {reply}\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n"
        );
        let seen = ask(Box::leak(text.into_boxed_str()));
        assert_eq!(seen.outcome, outcome, "{reply}");
        if !code.is_empty() {
            assert_eq!(seen.setback(), code, "{reply}");
        }
    }
}

#[test]
fn an_answer_that_broke_off_is_not_known() {
    let end = STREAM.find("data: [DONE]").unwrap();
    for broken in [
        "",
        "HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"choices\"",
        &STREAM[..end],
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n<html>sign in</html>",
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {\"error\":{\"message\":\"x\"}}\n\ndata: [DONE]\n\n",
    ] {
        assert_eq!(ask(broken).outcome, Outcome::Unknown, "{broken}");
    }
}

#[test]
fn a_provider_nobody_reached_was_not_asked() {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let limit = Duration::from_secs(5);
    let reply = exchange(&model(port, Protocol::OpenAi), &json!({}), limit, || false);
    assert_eq!(reply.outcome, Outcome::Unsent);
    assert_eq!(reply.setback(), "model_unavailable");
}

#[test]
fn whoever_stops_waiting_does_not_know_the_end() {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let began = Instant::now();
    let limit = Duration::from_secs(30);
    let reply = exchange(&model(port, Protocol::OpenAi), &json!({}), limit, || true);
    assert_eq!(reply.outcome, Outcome::Unknown);
    assert!(began.elapsed() < Duration::from_secs(5));
    // At the minimum admitted budget the connection can be established
    // and the body sent, even though the provider never answers.
    let limit = Duration::from_secs(1);
    let reply = exchange(&model(port, Protocol::OpenAi), &json!({}), limit, || false);
    assert_eq!(reply.outcome, Outcome::Unknown);
}

#[test]
fn a_subsecond_grant_never_contacts_the_provider() {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let endpoint = model(socket.local_addr().unwrap().port(), Protocol::OpenAi);
    for ms in [0, 300, 999] {
        let reply = exchange(&endpoint, &json!({}), Duration::from_millis(ms), || false);
        assert_eq!(reply.outcome, Outcome::Unsent);
    }
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn nothing_but_the_configured_model_and_method_gets_through() {
    let model = model(1, Protocol::OpenAi);
    let path = "/chat/completions";
    let good = json!({"model":"stand-in-1","messages":[],"max_tokens":9999,
        "tools":[{"type":"function","function":{"name":"deliver"}}]});
    let sent = admit(&model, "POST", path, &good.to_string()).unwrap();
    assert_eq!(sent["max_tokens"], 200);
    let open = json!({"model":"stand-in-1","messages":[]}).to_string();
    assert_eq!(
        admit(&model, "POST", path, &open).unwrap()["max_tokens"],
        200
    );
    for (method, path) in [
        ("GET", path),
        ("POST", "/files"),
        ("POST", "/chat/completions?key=1"),
        ("POST", "http://elsewhere.example/chat/completions"),
    ] {
        assert!(
            admit(&model, method, path, &open).is_err(),
            "{method} {path}"
        );
    }
    for (field, value) in [
        ("model", json!("stand-in-2")),
        ("n", json!(4)),
        ("service_tier", json!("priority")),
        ("tools", json!([{"type":"web_search"}])),
    ] {
        let mut wrong = good.clone();
        wrong[field] = value;
        let refusal = admit(&model, "POST", path, &wrong.to_string());
        assert!(refusal.is_err(), "{field}");
    }
    assert!(admit(&model, "POST", path, "[]").is_err());
}

#[test]
fn the_other_protocol_is_understood_as_well() {
    let model = model(1, Protocol::Anthropic);
    let body = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":4,\"output_tokens\":1}}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"name\":\"deliver\"}}\n\n\
data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n\
data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n";
    assert_eq!(answer::read(&model, body), None, "it has not ended");
    let whole = format!("{body}data: {{\"type\":\"message_stop\"}}\n\n");
    let said = answer::read(&model, &whole).unwrap();
    assert_eq!(
        (said.input, said.cached, said.output),
        (Some(10), 4, Some(9))
    );
    assert_eq!((said.text.as_str(), said.calls.len()), ("ok", 1));
}

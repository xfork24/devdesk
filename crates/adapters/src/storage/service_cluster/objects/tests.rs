use super::*;
use serde_json::json;
use std::{
    io::BufRead,
    net::{TcpListener, TcpStream},
    sync::Arc,
    thread,
};

const ADDRESS: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// A place that answers as the test says. The test sees the head of every request.
struct Place {
    bucket: String,
    seen: Arc<Mutex<Vec<String>>>,
}
impl Place {
    fn new(answer: impl Fn(usize, &str, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let bucket = format!("http://{}/bucket", server.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let (heads, answer) = (seen.clone(), Arc::new(answer));
        thread::spawn(move || {
            for socket in server.incoming() {
                let (mut socket, heads, answer) = (socket.unwrap(), heads.clone(), answer.clone());
                thread::spawn(move || {
                    let head = head(&socket);
                    let number = {
                        let mut heads = heads.lock().unwrap();
                        heads.push(head.clone());
                        heads.len()
                    };
                    answer(number, &head, &mut socket);
                });
            }
        });
        Self { bucket, seen }
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
    fn open(&self, more: Value) -> Objects {
        let mut place = json!({"bucket":self.bucket,"access":"id","secret":"key"});
        if more["credentials_file"].is_string() || more["credentials_command"].is_array() {
            place = json!({"bucket":self.bucket});
        }
        place["object_store"] = more;
        Objects::open(&place, "scope").unwrap()
    }
}
/// Reads the body too, so that closing the socket does not reset it.
fn head(socket: &TcpStream) -> String {
    let mut from = std::io::BufReader::new(socket);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = size.trim().parse().unwrap();
        }
        head += &line;
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).unwrap();
    head
}
fn say(socket: &mut TcpStream, status: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nETag: \"e\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(head.as_bytes());
    let _ = socket.write_all(body);
}
fn field<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
        .unwrap_or_default()
}

#[test]
fn a_transfer_ends_when_nothing_moves_and_not_before() {
    let digest = MaterialRef::digest(&[7; 6000]);
    // Six seconds for the whole, with a limit of three for each pause.
    let slow = Place::new(|_, _, socket| {
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6000\r\n\r\n");
        for _ in 0..6 {
            thread::sleep(Duration::from_secs(1));
            let _ = socket.write_all(&[7; 1000]);
        }
    });
    let place = slow.open(json!({"stall_ms":3000}));
    assert_eq!(place.look(ADDRESS, &digest).unwrap(), [7; 6000]);
    assert!(!place.rests());
    for silent in [
        // Nothing at all, and nothing after half of the answer.
        Place::new(|_, _, _| thread::sleep(Duration::from_secs(60))),
        Place::new(|_, _, socket| {
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n01");
            thread::sleep(Duration::from_secs(60));
        }),
    ] {
        let place = silent.open(json!({"stall_ms":2000}));
        let begun = Instant::now();
        assert_eq!(place.look(ADDRESS, &digest), Err(Fault::Away));
        assert!(begun.elapsed() < Duration::from_secs(20));
        assert!(place.rests());
        assert_eq!(
            place.seal(ADDRESS, b"0123").unwrap_err(),
            "object_unavailable"
        );
        assert_eq!(
            silent.seen().len(),
            2,
            "a lost write is not read back at once"
        );
    }
}

#[test]
fn what_a_place_says_is_told_from_its_silence() {
    let digest = MaterialRef::digest(b"right");
    let answers = |status: &'static str, body: &'static [u8]| {
        Place::new(move |_, _, socket| say(socket, status, body))
            .open(json!({}))
            .look(ADDRESS, &digest)
    };
    assert_eq!(answers("200 OK", b"right").unwrap(), b"right");
    assert_eq!(answers("200 OK", b"wrong"), Err(Fault::Corrupt));
    assert_eq!(answers("404 Not Found", b""), Err(Fault::Missing));
    assert_eq!(answers("503 Slow Down", b""), Err(Fault::Away));
    assert_eq!(answers("403 Forbidden", b""), Err(Fault::Away));
    let text = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\neTag: \"x\"\r\n";
    assert_eq!(heads(text), (200, Some("\"x\"".into())));
    let body = b"<Error><Code>AccessDenied</Code><AWSAccessKeyId>id</AWSAccessKeyId></Error>";
    assert_eq!(reason(body), "AccessDenied");
}

#[test]
fn region_and_session_token_are_signed() {
    let place = Place::new(|_, _, socket| say(socket, "200 OK", b"x"));
    let digest = MaterialRef::digest(b"x");
    place.open(json!({})).look(ADDRESS, &digest).unwrap();
    let options = json!({"region":"eu-central-1","session_token":"to/k+en=="});
    place.open(options).look(ADDRESS, &digest).unwrap();
    let seen = place.seen();
    assert!(field(&seen[0], "authorization").contains("/us-east-1/s3/"));
    let signed = field(&seen[1], "authorization");
    assert!(signed.contains("/eu-central-1/s3/"), "{signed}");
    assert!(signed.contains("x-amz-security-token"), "{signed}");
    assert_eq!(field(&seen[1], "x-amz-security-token"), "to/k+en==");
}

fn key(access: &str, seconds: i64) -> String {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    let end = chrono::DateTime::from_timestamp(now + seconds, 0).unwrap();
    json!({"Version":1,"AccessKeyId":access,"SecretAccessKey":"s","SessionToken":"t",
        "Expiration":end.to_rfc3339()})
    .to_string()
}
fn user(head: &str) -> String {
    let signed = field(head, "authorization");
    let (_, rest) = signed.split_once("Credential=").unwrap();
    rest.split('/').next().unwrap().to_owned()
}

#[test]
fn keys_that_end_are_fetched_again() {
    let digest = MaterialRef::digest(b"x");
    // `gone` is refused although its time has not come.
    let place = Place::new(|_, head, socket| match user(head).as_str() {
        "gone" => say(socket, "403 Forbidden", b""),
        _ => say(socket, "200 OK", b"x"),
    });
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("keys");
    let write = |text: &str| std::fs::write(&file, text).unwrap();
    let users = |place: &Place| place.seen().iter().map(|h| user(h)).collect::<Vec<_>>();

    write(&key("one", 3600));
    let from_file = place.open(json!({"credentials_file":file}));
    from_file.look(ADDRESS, &digest).unwrap();
    write(&key("two", 3600));
    from_file.look(ADDRESS, &digest).unwrap();
    write("half a fi");
    assert_eq!(from_file.look(ADDRESS, &digest), Err(Fault::Away));
    assert_eq!(users(&place), ["one", "two"]);

    // The program is not asked again before the key ends or is refused.
    let count = home.path().join("count");
    let program = format!("echo x >> {}; cat {}", count.display(), file.display());
    let asked = || std::fs::read_to_string(&count).unwrap().lines().count();
    write(&key("three", 3600));
    let from_program = place.open(json!({"credentials_command":["/bin/sh","-c",program]}));
    from_program.look(ADDRESS, &digest).unwrap();
    write(&key("gone", 200));
    from_program.look(ADDRESS, &digest).unwrap();
    assert_eq!((users(&place).len(), asked()), (4, 1));
    let from_program = place.open(json!({"credentials_command":["/bin/sh","-c",program]}));
    assert_eq!(from_program.look(ADDRESS, &digest), Err(Fault::Away));
    write(&key("four", 3600));
    from_program.look(ADDRESS, &digest).unwrap();
    assert_eq!(users(&place).last().unwrap(), "four");
    // It fails while the old key still lasts.
    write(&key("five", 200));
    let from_program = place.open(json!({"credentials_command":["/bin/sh","-c",program]}));
    from_program.look(ADDRESS, &digest).unwrap();
    std::fs::remove_file(&file).unwrap();
    from_program.look(ADDRESS, &digest).unwrap();
    assert_eq!(users(&place).last().unwrap(), "five");
}

#[test]
fn a_large_file_goes_in_parts_and_a_lost_part_is_sent_again() {
    let data = vec![7u8; (11 << 20) + 5];
    let whole = data.clone();
    let place = Place::new(move |number, head, socket| {
        if head.starts_with("POST") && head.contains("?uploads=") {
            say(socket, "200 OK", b"<R><UploadId>a+b/c</UploadId></R>");
        } else if number == 3 {
            say(socket, "500 Internal Server Error", b"");
        } else if head.starts_with("GET") {
            say(socket, "200 OK", &whole);
        } else {
            say(socket, "200 OK", b"");
        }
    });
    let store = place.open(json!({"part_bytes":5 << 20}));
    store.seal(ADDRESS, &data).unwrap();
    let lines: Vec<_> = place
        .seen()
        .iter()
        .map(|head| {
            let line = head.lines().next().unwrap();
            let line = line.replace(&format!("/bucket/scope/{ADDRESS}"), "");
            line.replace(" HTTP/1.1", "")
        })
        .collect();
    assert_eq!(
        lines,
        [
            "POST ?uploads=",
            "PUT ?partNumber=1&uploadId=a%2Bb%2Fc",
            "PUT ?partNumber=2&uploadId=a%2Bb%2Fc",
            "PUT ?partNumber=2&uploadId=a%2Bb%2Fc",
            "PUT ?partNumber=3&uploadId=a%2Bb%2Fc",
            "POST ?uploadId=a%2Bb%2Fc",
            "GET ",
        ]
    );
    store.seal(ADDRESS, &data[..5 << 20]).unwrap_err();
    assert!(field(&place.seen()[7], "if-none-match") == "*");
}

#[test]
fn a_place_is_described_completely_or_not_at_all() {
    let open = |place: Value| Objects::open(&place, "scope").err();
    let bucket = "https://bucket.s3.eu-west-1.example";
    assert_eq!(
        open(json!({"bucket":bucket,"access":"a","secret":"s"})),
        None
    );
    for wrong in [
        json!({"bucket":bucket}),
        json!({"bucket":bucket,"access":"a:b","secret":"s"}),
        json!({"bucket":"http://store.example/b","access":"a","secret":"s"}),
        json!({"bucket":"https://a:b@store.example/b","access":"a","secret":"s"}),
        json!({"bucket":bucket,"access":"a","secret":"s","object_store":{"regoin":"x"}}),
        json!({"bucket":bucket,"access":"a","secret":"s","object_store":{"region":"a b"}}),
        json!({"bucket":bucket,"access":"a","secret":"s","object_store":{"credentials_file":"/k"}}),
        json!({"bucket":bucket,"object_store":{"credentials_command":[]}}),
        json!({"bucket":bucket,"access":"a","secret":"s","object_store":{"part_bytes":1000}}),
    ] {
        let refusal = open(wrong.clone());
        assert_eq!(refusal.as_deref(), Some("invalid_object_config"), "{wrong}");
    }
}

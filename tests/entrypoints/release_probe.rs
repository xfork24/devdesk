//! Fixed, offline WASM worker for the disposable release race probe only.
//! Project existing evidence into the same fields as release_smoke.WORKER.
use serde_json::{Value, json};
use std::cell::RefCell;

thread_local! {
    static BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_alloc(len: usize) -> *mut u8 {
    assert!(len <= 2 * 1024 * 1024);
    BYTES.with_borrow_mut(|bytes| {
        bytes.resize(len, 0);
        bytes.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_handle(pointer: usize, len: usize) -> u64 {
    BYTES.with_borrow_mut(|bytes| {
        assert_eq!(pointer, bytes.as_ptr() as usize);
        assert_eq!(len, bytes.len());
        let request: Value = serde_json::from_slice(bytes).unwrap();
        let params = &request["params"];
        let input = &params["input"];
        let candidate = &input["candidate"];
        let result = match (request["method"].as_str(), params["handler"].as_str()) {
            (Some("describe"), _) => json!({"api":2, "handlers":[
                "release-probe.acceptance", "release-probe.release","release-probe.requirements"
            ]}),
            (Some("invoke"), Some("release-probe.requirements")) => input.clone(),
            (Some("invoke"), Some("release-probe.acceptance")) => json!({
                "archive_sha256":candidate["archive"]["sha256"],
                "sample_sha256":candidate["sample"]["sha256"],
                "passed":candidate["trial"]["trial"]["audit"]["verified"],
                "checks":["Synthetic audit",candidate["trial"]["trial"]["execution_id"]]
            }),
            (Some("invoke"), Some("release-probe.release")) => {
                assert!(
                    input["requirements"]["complete"] == true
                        && input["requirements"]["open"] == json!([])
                );
                json!({
                    "requirements_confirmation":candidate["requirements"],"open":[],
                    "archive_sha256":candidate["archive"]["sha256"],
                    "review_digest":candidate["review_digest"],
                    "title":candidate["title"],"domain":candidate["domain"],
                    "baseline":candidate["baseline"]
                })
            }
            _ => panic!("unknown handler"),
        };
        *bytes = serde_json::to_vec(&json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
            .unwrap();
        ((bytes.as_ptr() as u64) << 32) | bytes.len() as u64
    })
}

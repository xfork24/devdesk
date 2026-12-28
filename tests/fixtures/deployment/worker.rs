//! The intake service as a WebAssembly guest, for the deployment test only. It answers a request
//! in one step and says that no container was involved.
use serde_json::{Value, json};
use std::cell::RefCell;

const SAVE: &str = "intake-register.save";
const REGISTER: &str = "intake-register.register";

thread_local! {
    static BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_alloc(len: usize) -> *mut u8 {
    BYTES.with_borrow_mut(|bytes| {
        bytes.resize(len, 0);
        bytes.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_handle(pointer: usize, len: usize) -> u64 {
    BYTES.with_borrow_mut(|bytes| {
        assert_eq!((pointer, len), (bytes.as_ptr() as usize, bytes.len()));
        let request: Value = serde_json::from_slice(bytes).unwrap();
        let params = &request["params"];
        let result = match (request["method"].as_str(), params["handler"].as_str()) {
            (Some("describe"), _) => json!({"api":2,"handlers":[REGISTER, SAVE]}),
            (Some("invoke"), Some(REGISTER)) => json!({
                "state":{"stage":"done"},
                "effect":{"kind":"complete","files":[],
                    "result":{"title":params["input"]["input"]["title"],"confirmed":false}}
            }),
            _ => panic!("unknown handler"),
        };
        *bytes = serde_json::to_vec(&json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
            .unwrap();
        ((bytes.as_ptr() as u64) << 32) | bytes.len() as u64
    })
}

//! Minimal DevDesk WASM ABI v1 guest. Build for wasm32-unknown-unknown.
use serde_json::{Value, json};
use std::cell::RefCell;

const MAX_BYTES: usize = 2 * 1024 * 1024;
// The SDK fills this fixed-width string in both the source and the prebuilt module.
const HANDLER: &str = "devdesk-wasm-abi-v1-template.ping~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~";

#[derive(Default)]
struct Buffers {
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = RefCell::new(Buffers::default());
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_alloc(length: usize) -> *mut u8 {
    assert!(length <= MAX_BYTES);
    BUFFERS.with_borrow_mut(|buffers| {
        buffers.input.resize(length, 0);
        buffers.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn devdesk_handle(pointer: usize, length: usize) -> u64 {
    BUFFERS.with_borrow_mut(|buffers| {
        // The caller writes into the input allocation between the two ABI calls.
        assert_eq!(pointer, buffers.input.as_ptr() as usize);
        assert_eq!(length, buffers.input.len());
        let request: Value = serde_json::from_slice(&buffers.input).expect("valid JSON-RPC input");
        let id = &request["id"];
        let handler = HANDLER.trim_end_matches('~');
        let response = match request["method"].as_str() {
            Some("describe") => {
                json!({"jsonrpc":"2.0","id":id,"result":{"api":2,"handlers":[handler]}})
            }
            Some("invoke") if request["params"]["handler"] == handler => {
                json!({"jsonrpc":"2.0","id":id,"result":{"pong":handler}})
            }
            _ => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method or handler not found"}}),
        };
        buffers.output = serde_json::to_vec(&response).expect("serializable JSON-RPC response");
        assert!(buffers.output.len() <= MAX_BYTES);
        ((buffers.output.as_ptr() as u64) << 32) | buffers.output.len() as u64
    })
}

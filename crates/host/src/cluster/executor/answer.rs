//! What a model has answered, read from the wire of its provider: enough to tell whether the answer
//! is complete, what it was charged for, and what the next turn has to know of it.
use super::*;

#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Said {
    pub text: String,
    /// Name and arguments, the arguments as the text the model wrote.
    pub calls: Vec<(String, String)>,
    pub input: Option<u64>,
    pub cached: u64,
    pub output: Option<u64>,
}
impl Said {
    pub fn usage(&self, model: &Model) -> Value {
        let (input, output) = (self.input, self.output);
        let micros = input
            .zip(output)
            .and_then(|(input, output)| model.micros(input, self.cached, output));
        json!({"input":input,"cached":self.cached,"output":output,"micros":micros})
    }
}

/// `None` if the answer broke off, reported an error, or is not one at all.
pub(super) fn read(model: &Model, body: &str) -> Option<Said> {
    let single = serde_json::from_str::<Value>(body).ok();
    match (model.protocol, single) {
        (Protocol::OpenAi, Some(whole)) => openai_whole(&whole),
        (Protocol::OpenAi, None) => openai_stream(body),
        (Protocol::Anthropic, Some(whole)) => anthropic_whole(&whole),
        (Protocol::Anthropic, None) => anthropic_stream(body),
    }
}

fn frames(body: &str) -> impl Iterator<Item = &str> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
}

fn openai_usage(said: &mut Said, usage: &Value) {
    if let Some(prompt) = usage["prompt_tokens"].as_u64() {
        let details = &usage["prompt_tokens_details"]["cached_tokens"];
        said.cached = details.as_u64().unwrap_or(0).min(prompt);
        said.input = Some(prompt - said.cached);
        said.output = usage["completion_tokens"].as_u64();
    }
}

fn openai_whole(whole: &Value) -> Option<Said> {
    let message = &whole["choices"].as_array()?.first()?["message"];
    let mut said = Said {
        text: message["content"].as_str().unwrap_or_default().into(),
        ..Said::default()
    };
    for call in message["tool_calls"].as_array().into_iter().flatten() {
        said.calls.push((
            call["function"]["name"].as_str()?.into(),
            call["function"]["arguments"].as_str()?.into(),
        ));
    }
    openai_usage(&mut said, &whole["usage"]);
    Some(said)
}

/// The n-th call of an answer that comes in pieces.
fn piece(said: &mut Said, index: usize) -> Option<&mut (String, String)> {
    // A provider numbers them one by one. Anything else is not an answer.
    if index > said.calls.len() {
        return None;
    }
    if index == said.calls.len() {
        said.calls.push(Default::default());
    }
    said.calls.get_mut(index)
}

fn openai_stream(body: &str) -> Option<Said> {
    let mut said = Said::default();
    for data in frames(body) {
        if data == "[DONE]" {
            return Some(said);
        }
        let frame: Value = serde_json::from_str(data).ok()?;
        if !frame["error"].is_null() {
            return None;
        }
        openai_usage(&mut said, &frame["usage"]);
        let delta = &frame["choices"][0]["delta"];
        said.text
            .push_str(delta["content"].as_str().unwrap_or_default());
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            let index = usize::try_from(part["index"].as_u64().unwrap_or(0)).ok()?;
            let (name, arguments) = piece(&mut said, index)?;
            let function = &part["function"];
            name.push_str(function["name"].as_str().unwrap_or_default());
            arguments.push_str(function["arguments"].as_str().unwrap_or_default());
        }
    }
    None
}

fn anthropic_usage(said: &mut Said, usage: &Value) {
    if let Some(input) = usage["input_tokens"].as_u64() {
        // Writing to the cache costs more than reading fresh input, never less.
        let written = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
        said.input = Some(input + written);
        said.cached = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
    }
    if let Some(output) = usage["output_tokens"].as_u64() {
        said.output = Some(output);
    }
}

fn anthropic_whole(whole: &Value) -> Option<Said> {
    let mut said = Said::default();
    for block in whole["content"].as_array()? {
        match block["type"].as_str() {
            Some("text") => said.text.push_str(block["text"].as_str()?),
            Some("tool_use") => said
                .calls
                .push((block["name"].as_str()?.into(), block["input"].to_string())),
            _ => (),
        }
    }
    anthropic_usage(&mut said, &whole["usage"]);
    Some(said)
}

fn anthropic_stream(body: &str) -> Option<Said> {
    let mut said = Said::default();
    for data in frames(body) {
        let frame: Value = serde_json::from_str(data).ok()?;
        match frame["type"].as_str()? {
            "message_start" => anthropic_usage(&mut said, &frame["message"]["usage"]),
            "message_delta" => anthropic_usage(&mut said, &frame["usage"]),
            "content_block_start" if frame["content_block"]["type"] == "tool_use" => {
                let name = frame["content_block"]["name"].as_str()?.to_owned();
                said.calls.push((name, String::new()));
            }
            "content_block_delta" => {
                let delta = &frame["delta"];
                said.text
                    .push_str(delta["text"].as_str().unwrap_or_default());
                if let Some(part) = delta["partial_json"].as_str() {
                    said.calls.last_mut()?.1.push_str(part);
                }
            }
            "message_stop" => return Some(said),
            "error" => return None,
            _ => (),
        }
    }
    None
}

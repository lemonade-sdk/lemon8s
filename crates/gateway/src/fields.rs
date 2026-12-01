//! What the gateway lets through in a request body, and what it sets itself (R10): no fields that
//! steer Lemonade's engines or their prompt cache, on the Responses API nothing that reaches a
//! stored conversation, and on the Messages API only the fields and content blocks it serves.
//!
//! A body is never built into a tree: its top-level fields stay the raw JSON they came in, and
//! the Responses API's input items and the Messages API's messages, blocks, and tools are read one
//! at a time, so a body takes about its own size in memory however it's shaped.

use std::fmt;

use http::StatusCode;
use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use serde_json::error::Category;
use serde_json::value::RawValue;

use crate::refusal::Refusal;

/// The routes that carry a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    ChatCompletions,
    Responses,
    Messages,
}

/// Fields the operator owns: a request naming one is refused, so a client can't steer the engine's
/// slots, prompt cache, context, or launch arguments.
const OPERATOR_FIELDS: [&str; 6] = [
    "id_slot",
    "cache_prompt",
    "n_cache_reuse",
    "ctx_size",
    "n_ctx",
    "lora",
];

/// Responses API fields that reach a stored response or conversation.
const STATEFUL_FIELDS: [&str; 2] = ["previous_response_id", "conversation"];

/// Responses API input items that carry their content inline. An item without a type is a
/// message only if it has a role; otherwise, like `item_reference`, it names a stored item.
const INPUT_ITEM_TYPES: [&str; 4] = [
    "message",
    "function_call",
    "function_call_output",
    "reasoning",
];

/// Messages API fields sent on to the engine. Any other is refused, but those `STRIPPED`.
const MESSAGES_FIELDS: [&str; 12] = [
    "model",
    "messages",
    "max_tokens",
    "system",
    "stop_sequences",
    "stream",
    "temperature",
    "top_p",
    "top_k",
    "tools",
    "tool_choice",
    "output_config",
];

/// Messages API fields that clients such as Claude Code send and Lemonade doesn't apply to local
/// models: dropped, so a relayed provider doesn't get them either. Each block and tool also loses
/// its `cache_control`.
const STRIPPED: [&str; 4] = [
    "cache_control",
    "thinking",
    "metadata",
    "context_management",
];

/// Content blocks a message may carry. An image's source is base64: Lemonade drops any other.
const BLOCK_TYPES: [&str; 4] = ["text", "image", "tool_use", "tool_result"];

/// Content blocks a tool result may carry. Lemonade drops its images.
const RESULT_TYPES: [&str; 2] = ["text", "image"];

/// The Messages API's lists of objects, by their top-level field.
const LISTS: [(&str, List); 3] = [
    ("messages", List::Messages),
    ("system", List::System),
    ("tools", List::Tools),
];

/// Top-level fields a body may have: no client sends more, and each is held while it waits.
const MAX_FIELDS: usize = 128;

/// A checked body: its top-level fields as they came in, and the model it names.
pub struct Checked<'a> {
    route: Route,
    fields: Vec<(String, &'a RawValue)>,
    pub model: String,
}

/// An object's top-level fields, or why they were refused.
struct TopLevel<'a>(Result<Vec<(String, &'a RawValue)>, Refusal>);

impl<'de> Deserialize<'de> for TopLevel<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = TopLevel<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields: Vec<(String, &'de RawValue)> = Vec::new();
                let mut refused = None;
                while let Some(key) = map.next_key::<String>()? {
                    if refused.is_some() {
                        map.next_value::<IgnoredAny>()?;
                    } else if fields.len() == MAX_FIELDS {
                        refused = Some(Refusal::new(
                            StatusCode::BAD_REQUEST,
                            "too_many_fields",
                            format!("a body has at most {MAX_FIELDS} fields"),
                        ));
                        map.next_value::<IgnoredAny>()?;
                    } else if fields.iter().any(|(k, _)| *k == key) {
                        refused = Some(Refusal::new(
                            StatusCode::BAD_REQUEST,
                            "duplicate_field",
                            format!("{key} appears twice"),
                        ));
                        map.next_value::<IgnoredAny>()?;
                    } else {
                        fields.push((key, map.next_value()?));
                    }
                }
                Ok(TopLevel(refused.map_or(Ok(fields), Err)))
            }
        }
        deserializer.deserialize_map(Fields)
    }
}

fn top_level(body: &[u8]) -> Result<Vec<(String, &RawValue)>, Refusal> {
    match serde_json::from_slice::<TopLevel>(body) {
        Ok(TopLevel(fields)) => fields,
        Err(error) if error.classify() == Category::Data => Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "the body is not a JSON object",
        )),
        Err(_) => Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "invalid_json",
            "the body is not valid JSON",
        )),
    }
}

/// What a Responses API input item says about itself.
#[derive(Deserialize)]
struct InputItem {
    #[serde(rename = "type")]
    kind: Option<String>,
    role: Option<IgnoredAny>,
}

/// The first input item that names stored state or a type that isn't served, if any; items are
/// read one at a time and dropped.
struct InputItems(Option<Refusal>);

impl<'de> Deserialize<'de> for InputItems {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Items;
        impl<'de> Visitor<'de> for Items {
            type Value = InputItems;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of input items")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
                let mut refused = None;
                while let Some(item) = items.next_element::<InputItem>()? {
                    let problem = match (item.kind.as_deref(), item.role.is_some()) {
                        (Some(kind), _) if INPUT_ITEM_TYPES.contains(&kind) => None,
                        (None, true) => None,
                        (Some("item_reference") | None, _) => Some(Refusal::new(
                            StatusCode::BAD_REQUEST,
                            "stored_state",
                            "an input item without its content names a stored item, which this server doesn't keep",
                        )),
                        (Some(kind), _) => Some(Refusal::new(
                            StatusCode::BAD_REQUEST,
                            "unsupported_input",
                            format!("input items of type {kind} aren't served"),
                        )),
                    };
                    refused = refused.or(problem);
                }
                Ok(InputItems(refused))
            }
        }
        deserializer.deserialize_seq(Items)
    }
}

/// What a Messages API image block's source says about itself.
#[derive(Deserialize)]
struct Source {
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// A list of objects in a Messages API body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Messages,
    /// A message's content blocks.
    Blocks,
    /// A tool result's content blocks.
    Results,
    /// The system prompt's blocks: text only.
    System,
    Tools,
}

/// Reads a list of objects one at a time: refuses a content block of a type that isn't served,
/// and with `out`, writes each object there without its `cache_control`.
struct Objects<'o> {
    list: List,
    out: Option<&'o mut Vec<u8>>,
}

impl<'de> DeserializeSeed<'de> for Objects<'_> {
    type Value = Result<(), Refusal>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Objects<'_> {
    type Value = Result<(), Refusal>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of objects")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut items: A) -> Result<Self::Value, A::Error> {
        let (served, place): (&[&str], &str) = match self.list {
            List::Blocks => (&BLOCK_TYPES, "a message"),
            List::Results => (&RESULT_TYPES, "a tool result"),
            List::System => (&["text"], "a system prompt"),
            List::Messages | List::Tools => (&[], ""),
        };
        let nested = match self.list {
            List::Messages => Some(List::Blocks),
            List::Blocks => Some(List::Results),
            List::Results | List::System | List::Tools => None,
        };
        let mut refused = None;
        let mut separator = b'[';
        while let Some(TopLevel(fields)) = items.next_element::<TopLevel<'de>>()? {
            let fields = match fields {
                Ok(fields) if refused.is_none() => fields,
                Ok(_) => continue,
                Err(refusal) => {
                    refused = refused.or(Some(refusal));
                    continue;
                }
            };
            if !served.is_empty() {
                let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
                let kind = field("type").and_then(|v| serde_json::from_str::<String>(v.get()).ok());
                let base64 = || {
                    field("source")
                        .and_then(|v| serde_json::from_str::<Source>(v.get()).ok())
                        .is_some_and(|source| source.kind.as_deref() == Some("base64"))
                };
                let problem = match kind.as_deref() {
                    None => Some(format!("untyped blocks aren't served in {place}")),
                    Some(kind) if !served.contains(&kind) => {
                        Some(format!("{kind} blocks aren't served in {place}"))
                    }
                    Some("image") if !base64() => {
                        Some("an image block is served only with a base64 source".to_owned())
                    }
                    Some(_) => None,
                };
                if let Some(message) = problem {
                    refused = Some(Refusal::new(
                        StatusCode::BAD_REQUEST,
                        "unsupported_input",
                        message,
                    ));
                    continue;
                }
            }
            let content = |key: &str, value: &RawValue| {
                nested.filter(|_| key == "content" && value.get().starts_with('['))
            };
            let written = match self.out.as_deref_mut() {
                Some(out) => {
                    out.push(separator);
                    object(out, &fields, &["cache_control"], &[], content)
                }
                None => fields.iter().try_for_each(|(key, value)| {
                    content(key, value).map_or(Ok(()), |list| objects(value.get(), list, None))
                }),
            };
            refused = written.err();
            separator = b',';
        }
        if let Some(out) = self.out {
            if separator == b'[' {
                out.push(separator);
            }
            out.push(b']');
        }
        Ok(refused.map_or(Ok(()), Err))
    }
}

/// Reads `list` from its JSON, `raw`, as `Objects` does.
fn objects(raw: &str, list: List, out: Option<&mut Vec<u8>>) -> Result<(), Refusal> {
    Objects { list, out }
        .deserialize(&mut serde_json::Deserializer::from_str(raw))
        .unwrap_or_else(|_| {
            Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "each message, content block, and tool is a JSON object",
            ))
        })
}

/// Checks `body` for `route`, and keeps its fields for `Checked::body_for`.
pub fn check(route: Route, body: &[u8]) -> Result<Checked<'_>, Refusal> {
    let fields = top_level(body)?;
    let raw = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.get());
    let model = raw("model")
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .filter(|model| !model.is_empty())
        .ok_or_else(|| {
            Refusal::new(
                StatusCode::BAD_REQUEST,
                "missing_model",
                "the body names no model",
            )
        })?;
    if let Some((field, _)) = fields
        .iter()
        .find(|(k, _)| OPERATOR_FIELDS.contains(&k.as_str()) || k.ends_with("_args"))
    {
        return Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "operator_field",
            format!("{field} is set by the operator, not in a request"),
        ));
    }
    if route == Route::Responses {
        if let Some(field) = STATEFUL_FIELDS.iter().find(|f| raw(f).is_some()) {
            return Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                "stored_state",
                format!("{field} reaches a stored response, which this server doesn't keep"),
            ));
        }
        if let Some(input) = raw("input").filter(|v| v.starts_with('[')) {
            match serde_json::from_str::<InputItems>(input) {
                Ok(InputItems(None)) => {}
                Ok(InputItems(Some(refusal))) => return Err(refusal),
                Err(_) => {
                    return Err(Refusal::new(
                        StatusCode::BAD_REQUEST,
                        "invalid_body",
                        "each input item is a JSON object",
                    ));
                }
            }
        }
    }
    if route == Route::Messages {
        if let Some((field, _)) = fields.iter().find(|(k, _)| {
            !MESSAGES_FIELDS.contains(&k.as_str()) && !STRIPPED.contains(&k.as_str())
        }) {
            return Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                "unsupported_field",
                format!("{field} isn't served on the Messages API"),
            ));
        }
        for (field, list) in LISTS {
            if let Some(value) = raw(field).filter(|v| v.starts_with('[')) {
                objects(value, list, None)?;
            }
        }
    }
    Ok(Checked {
        route,
        fields,
        model,
    })
}

/// Writes an object of `fields` as they came in, without `replaced`, then `extra`, to `out`. A field
/// that `list` names a list of objects is written as `objects` writes it.
fn object(
    out: &mut Vec<u8>,
    fields: &[(String, &RawValue)],
    replaced: &[&str],
    extra: &[(&str, Value)],
    list: impl Fn(&str, &RawValue) -> Option<List>,
) -> Result<(), Refusal> {
    out.push(b'{');
    for (key, value) in fields
        .iter()
        .filter(|(k, _)| !replaced.contains(&k.as_str()))
    {
        out.extend_from_slice(Value::String(key.clone()).to_string().as_bytes());
        out.push(b':');
        match list(key, value) {
            Some(list) => objects(value.get(), list, Some(out))?,
            None => out.extend_from_slice(value.get().as_bytes()),
        }
        out.push(b',');
    }
    for (key, value) in extra {
        out.extend_from_slice(format!("\"{key}\":{value},").as_bytes());
    }
    if out.last() == Some(&b',') {
        out.pop();
    }
    out.push(b'}');
    Ok(())
}

impl Checked<'_> {
    /// The body to send the engine: `model` set to the engine's name in Lemonade, on the
    /// Responses API nothing stored, and on the Messages API without what it strips.
    pub fn body_for(&self, engine_model: &str) -> Result<Vec<u8>, Refusal> {
        let size = self
            .fields
            .iter()
            .map(|(k, v)| k.len() + v.get().len() + 4)
            .sum::<usize>();
        let mut out = Vec::with_capacity(size + 128);
        let mut extra = vec![("model", Value::String(engine_model.to_owned()))];
        let mut replaced = vec!["model"];
        match self.route {
            Route::ChatCompletions => {}
            Route::Responses => {
                extra.push(("store", Value::Bool(false)));
                replaced.push("store");
            }
            Route::Messages => replaced.extend(STRIPPED),
        }
        object(&mut out, &self.fields, &replaced, &extra, |key, value| {
            LISTS
                .iter()
                .find(|(field, _)| *field == key)
                .filter(|_| self.route == Route::Messages && value.get().starts_with('['))
                .map(|(_, list)| *list)
        })?;
        Ok(out)
    }
}

/// An answer with its `model` set to `model`, if it's an object that names one.
pub fn with_model(answer: &[u8], model: &str) -> Option<Vec<u8>> {
    let fields = top_level(answer).ok()?;
    if !fields.iter().any(|(k, _)| k == "model") {
        return None;
    }
    let mut out = Vec::with_capacity(answer.len() + model.len() + 16);
    object(
        &mut out,
        &fields,
        &["model"],
        &[("model", Value::String(model.to_owned()))],
        |_, _| None,
    )
    .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sent(route: Route, body: &Value) -> Value {
        let bytes = body.to_string();
        let checked = check(route, bytes.as_bytes()).unwrap();
        serde_json::from_slice(&checked.body_for("user.engine").unwrap()).unwrap()
    }

    fn refused(route: Route, body: &str) -> &'static str {
        match check(route, body.as_bytes()) {
            Ok(_) => "",
            Err(refusal) => refusal.code,
        }
    }

    #[test]
    fn chat_goes_to_the_engine_as_it_came_but_for_the_model() {
        let body = json!({"model": "Qwen3-0.6B", "messages": [], "temperature": 0});
        assert_eq!(
            check(Route::ChatCompletions, body.to_string().as_bytes())
                .unwrap()
                .model,
            "Qwen3-0.6B"
        );
        assert_eq!(
            sent(Route::ChatCompletions, &body),
            json!({"model": "user.engine", "messages": [], "temperature": 0})
        );
    }

    #[test]
    fn responses_are_never_stored() {
        let sent = sent(
            Route::Responses,
            &json!({"model": "m", "input": "hi", "store": true}),
        );
        assert_eq!(
            sent,
            json!({"model": "user.engine", "input": "hi", "store": false})
        );
    }

    #[test]
    fn operator_fields_are_refused_on_every_route() {
        for route in [Route::ChatCompletions, Route::Responses, Route::Messages] {
            for field in [
                "id_slot",
                "cache_prompt",
                "n_cache_reuse",
                "ctx_size",
                "n_ctx",
                "lora",
                "llamacpp_args",
            ] {
                let body = format!(r#"{{"model": "m", "input": "hi", "{field}": 1}}"#);
                assert_eq!(refused(route, &body), "operator_field", "{field}");
            }
        }
    }

    #[test]
    fn stored_state_is_refused_on_the_responses_api() {
        for body in [
            r#"{"model": "m", "previous_response_id": "resp_1"}"#,
            r#"{"model": "m", "conversation": "conv_1"}"#,
            r#"{"model": "m", "input": [{"type": "item_reference", "id": "msg_1"}]}"#,
            r#"{"model": "m", "input": [{"id": "msg_1"}]}"#,
        ] {
            assert_eq!(refused(Route::Responses, body), "stored_state", "{body}");
        }
    }

    #[test]
    fn input_items_with_their_content_are_served_and_other_types_refused() {
        let body = r#"{"model": "m", "input": [
            {"role": "user", "content": "hi"},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
            {"type": "function_call_output", "call_id": "c", "output": "42"}
        ]}"#;
        assert_eq!(refused(Route::Responses, body), "");
        let body = r#"{"model": "m", "input": [{"type": "image_generation_call", "id": "x"}]}"#;
        assert_eq!(refused(Route::Responses, body), "unsupported_input");
    }

    #[test]
    fn a_body_without_a_model_or_not_an_object_or_not_json_is_refused() {
        assert_eq!(
            refused(Route::ChatCompletions, r#"{"messages": []}"#),
            "missing_model"
        );
        assert_eq!(refused(Route::ChatCompletions, "[1]"), "invalid_body");
        assert_eq!(refused(Route::ChatCompletions, "{"), "invalid_json");
    }

    #[test]
    fn a_field_given_twice_or_too_many_fields_are_refused() {
        assert_eq!(
            refused(
                Route::ChatCompletions,
                r#"{"model": "m", "temperature": 0, "temperature": 1}"#
            ),
            "duplicate_field"
        );
        let many = (0..=MAX_FIELDS)
            .map(|i| format!(r#","f{i}":0"#))
            .collect::<Vec<_>>()
            .concat();
        let body = format!(r#"{{"model": "m"{many}}}"#);
        assert_eq!(refused(Route::ChatCompletions, &body), "too_many_fields");
    }

    #[test]
    fn a_body_of_many_small_values_or_deep_nesting_takes_no_more_than_its_size() {
        let numbers = format!(
            r#"{{"model": "m", "messages": [{}0]}}"#,
            "0,".repeat(4 << 20)
        );
        let checked = check(Route::ChatCompletions, numbers.as_bytes()).unwrap();
        assert_eq!(checked.fields.len(), 2);
        assert!(checked.body_for("user.engine").unwrap().len() < numbers.len() + 64);
        let items = format!(
            r#"{{"model": "m", "input": [{}{{"role": "user"}}]}}"#,
            r#"{"role": "user"},"#.repeat(1 << 18)
        );
        assert_eq!(refused(Route::Responses, &items), "");
        let deep = format!(
            r#"{{"model": "m", "messages": {}{}}}"#,
            "[".repeat(10_000),
            "]".repeat(10_000)
        );
        let checked = check(Route::ChatCompletions, deep.as_bytes()).unwrap();
        assert_eq!(checked.fields.len(), 2);
        assert!(checked.body_for("user.engine").unwrap().len() < deep.len() + 64);
    }

    #[test]
    fn messages_go_to_the_engine_without_cache_hints_thinking_or_metadata() {
        let messages = sent(
            Route::Messages,
            &json!({
                "model": "m",
                "max_tokens": 64,
                "cache_control": {"type": "ephemeral"},
                "thinking": {"type": "enabled", "budget_tokens": 1024},
                "metadata": {"user_id": "ana"},
                "context_management": {"edits": []},
                "system": [{"type": "text", "text": "Be brief.", "cache_control": {"type": "ephemeral"}}],
                "tools": [{
                    "name": "multiply",
                    "input_schema": {"type": "object", "properties": {"cache_control": {"type": "string"}}},
                    "cache_control": {"type": "ephemeral"}
                }],
                "messages": [
                    {"role": "user", "content": "What is 7 times 6?"},
                    {"role": "assistant", "content": [
                        {"type": "text", "text": "Let me check."},
                        {"type": "tool_use", "id": "t1", "name": "multiply", "input": {"cache_control": "kept"}}
                    ]},
                    {"role": "user", "content": [{
                        "type": "tool_result",
                        "tool_use_id": "t1",
                        "content": [
                            {"type": "text", "text": "42", "cache_control": {"type": "ephemeral"}},
                            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}, "cache_control": {"type": "ephemeral"}}
                        ],
                        "cache_control": {"type": "ephemeral"}
                    }]}
                ]
            }),
        );
        assert_eq!(
            messages,
            json!({
                "model": "user.engine",
                "max_tokens": 64,
                "system": [{"type": "text", "text": "Be brief."}],
                "tools": [{
                    "name": "multiply",
                    "input_schema": {"type": "object", "properties": {"cache_control": {"type": "string"}}}
                }],
                "messages": [
                    {"role": "user", "content": "What is 7 times 6?"},
                    {"role": "assistant", "content": [
                        {"type": "text", "text": "Let me check."},
                        {"type": "tool_use", "id": "t1", "name": "multiply", "input": {"cache_control": "kept"}}
                    ]},
                    {"role": "user", "content": [{
                        "type": "tool_result",
                        "tool_use_id": "t1",
                        "content": [
                            {"type": "text", "text": "42"},
                            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}
                        ]
                    }]}
                ]
            })
        );
        let empty = sent(
            Route::Messages,
            &json!({"model": "m", "messages": [], "system": "Be brief.", "tools": []}),
        );
        assert_eq!(
            empty,
            json!({"model": "user.engine", "messages": [], "system": "Be brief.", "tools": []})
        );
    }

    #[test]
    fn messages_fields_outside_the_ones_served_are_refused() {
        for field in [
            "container",
            "service_tier",
            "speed",
            "inference_geo",
            "store",
        ] {
            let body = format!(r#"{{"model": "m", "messages": [], "{field}": 1}}"#);
            assert_eq!(
                refused(Route::Messages, &body),
                "unsupported_field",
                "{field}"
            );
        }
    }

    #[test]
    fn messages_carry_only_text_base64_image_tool_use_and_tool_result_blocks() {
        let image = r#"{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}"#;
        for body in [
            format!(r#"{{"model": "m", "messages": [{{"role": "user", "content": [{image}]}}]}}"#),
            format!(
                r#"{{"model": "m", "messages": [{{"role": "user", "content": [{{"type": "tool_result", "tool_use_id": "t", "content": [{image}, {{"type": "text", "text": "42"}}]}}]}}]}}"#
            ),
        ] {
            assert_eq!(refused(Route::Messages, &body), "", "{body}");
        }
        for body in [
            r#"{"model": "m", "messages": [{"role": "user", "content": [{"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}}]}]}"#,
            r#"{"model": "m", "messages": [{"role": "user", "content": [{"type": "image", "source": {"type": "file", "file_id": "file_1"}}]}]}"#,
            r#"{"model": "m", "messages": [{"role": "user", "content": [{"type": "document", "source": {"type": "base64"}}]}]}"#,
            r#"{"model": "m", "messages": [{"role": "user", "content": [{"text": "no type"}]}]}"#,
            r#"{"model": "m", "messages": [{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": [{"type": "document"}]}]}]}"#,
            r#"{"model": "m", "messages": [], "system": [{"type": "tool_use", "id": "t", "name": "n", "input": {}}]}"#,
        ] {
            assert_eq!(
                refused(Route::Messages, body),
                "unsupported_input",
                "{body}"
            );
        }
        for body in [
            r#"{"model": "m", "messages": ["hi"]}"#,
            r#"{"model": "m", "messages": [{"role": "user", "content": [1]}]}"#,
            r#"{"model": "m", "messages": [], "tools": [[]]}"#,
        ] {
            assert_eq!(refused(Route::Messages, body), "invalid_body", "{body}");
        }
    }

    #[test]
    fn messages_of_many_small_blocks_take_no_more_than_their_size() {
        let body = format!(
            r#"{{"model": "m", "messages": [{{"role": "user", "content": [{}{{"type": "text", "text": "a"}}]}}]}}"#,
            r#"{"type": "text", "text": "a", "cache_control": {"type": "ephemeral"}},"#
                .repeat(1 << 16)
        );
        let checked = check(Route::Messages, body.as_bytes()).unwrap();
        let sent = checked.body_for("user.engine").unwrap();
        assert!(sent.len() < body.len());
        let sent: Value = serde_json::from_slice(&sent).unwrap();
        assert_eq!(
            sent["messages"][0]["content"].as_array().unwrap().len(),
            (1 << 16) + 1
        );
    }

    #[test]
    fn an_answer_gives_back_the_model_as_the_client_named_it() {
        let answer = br#"{"model": "user.engine", "choices": [{"message": {"content": "42"}}]}"#;
        let given: Value =
            serde_json::from_slice(&with_model(answer, "Qwen3-0.6B").unwrap()).unwrap();
        assert_eq!(
            given,
            json!({"model": "Qwen3-0.6B", "choices": [{"message": {"content": "42"}}]})
        );
        assert!(with_model(b"data: not json", "m").is_none());
    }
}

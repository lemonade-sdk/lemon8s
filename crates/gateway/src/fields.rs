//! What the gateway lets through in a request body, and what it sets itself (R10): no prompt
//! cache within a tag, no fields that steer Lemonade's engines, and on the Responses API nothing
//! that reaches a stored conversation.

use http::StatusCode;
use serde_json::{Map, Value};

use crate::refusal::Refusal;

/// The routes that carry a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    ChatCompletions,
    Responses,
}

/// Fields the operator owns: a request naming one is refused, so a client can't steer the engine's
/// slots, context, or launch arguments.
const OPERATOR_FIELDS: [&str; 4] = ["id_slot", "ctx_size", "n_ctx", "lora"];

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

/// Checks `body` for `route` and sets the fields the gateway owns. Returns the model it names.
pub fn apply(route: Route, body: &mut Value) -> Result<String, Refusal> {
    let Value::Object(fields) = body else {
        return Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "the body is not a JSON object",
        ));
    };
    let model = match fields.get("model") {
        Some(Value::String(model)) if !model.is_empty() => model.clone(),
        _ => {
            return Err(Refusal::new(
                StatusCode::BAD_REQUEST,
                "missing_model",
                "the body names no model",
            ));
        }
    };
    if let Some(field) = fields
        .keys()
        .find(|k| OPERATOR_FIELDS.contains(&k.as_str()) || k.ends_with("_args"))
    {
        return Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "operator_field",
            format!("{field} is set by the operator, not in a request"),
        ));
    }
    if route == Route::Responses {
        refuse_stored_state(fields)?;
        fields.insert("store".to_owned(), Value::Bool(false));
    }
    fields.insert("cache_prompt".to_owned(), Value::Bool(false));
    Ok(model)
}

fn refuse_stored_state(fields: &Map<String, Value>) -> Result<(), Refusal> {
    if let Some(field) = STATEFUL_FIELDS.iter().find(|f| fields.contains_key(**f)) {
        return Err(Refusal::new(
            StatusCode::BAD_REQUEST,
            "stored_state",
            format!("{field} reaches a stored response, which this server doesn't keep"),
        ));
    }
    for item in fields
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some(kind) if INPUT_ITEM_TYPES.contains(&kind) => {}
            None if item.get("role").is_some() => {}
            Some("item_reference") | None => {
                return Err(Refusal::new(
                    StatusCode::BAD_REQUEST,
                    "stored_state",
                    "an input item without its content names a stored item, which this server doesn't keep",
                ));
            }
            Some(kind) => {
                return Err(Refusal::new(
                    StatusCode::BAD_REQUEST,
                    "unsupported_input",
                    format!("input items of type {kind} aren't served"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn chat_gets_the_cache_off_even_when_the_client_asks_for_it() {
        let mut body = json!({"model": "Qwen3-0.6B", "messages": [], "cache_prompt": true});
        assert_eq!(
            apply(Route::ChatCompletions, &mut body).unwrap(),
            "Qwen3-0.6B"
        );
        assert_eq!(body["cache_prompt"], json!(false));
        assert!(body.get("store").is_none());
    }

    #[test]
    fn responses_are_never_stored_and_get_the_cache_off() {
        let mut body = json!({"model": "m", "input": "hi", "store": true});
        apply(Route::Responses, &mut body).unwrap();
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["cache_prompt"], json!(false));
    }

    #[test]
    fn operator_fields_are_refused_on_both_routes() {
        for route in [Route::ChatCompletions, Route::Responses] {
            for field in ["id_slot", "ctx_size", "n_ctx", "lora", "llamacpp_args"] {
                let mut body = json!({"model": "m", "input": "hi"});
                body[field] = json!(1);
                let refused = apply(route, &mut body).unwrap_err();
                assert_eq!(refused.code, "operator_field", "{field}");
                assert_eq!(refused.status, StatusCode::BAD_REQUEST);
            }
        }
    }

    #[test]
    fn stored_state_is_refused_on_the_responses_api() {
        for (field, value) in [
            ("previous_response_id", json!("resp_1")),
            ("conversation", json!("conv_1")),
            ("input", json!([{"type": "item_reference", "id": "msg_1"}])),
            ("input", json!([{"id": "msg_1"}])),
        ] {
            let mut body = json!({"model": "m", "input": "hi"});
            body[field] = value;
            assert_eq!(
                apply(Route::Responses, &mut body).unwrap_err().code,
                "stored_state",
                "{body}"
            );
        }
    }

    #[test]
    fn input_items_with_their_content_are_served_and_other_types_refused() {
        let mut body = json!({"model": "m", "input": [
            {"role": "user", "content": "hi"},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
            {"type": "function_call_output", "call_id": "c", "output": "42"},
        ]});
        apply(Route::Responses, &mut body).unwrap();
        let mut body =
            json!({"model": "m", "input": [{"type": "image_generation_call", "id": "x"}]});
        assert_eq!(
            apply(Route::Responses, &mut body).unwrap_err().code,
            "unsupported_input"
        );
    }

    #[test]
    fn a_body_without_a_model_or_not_an_object_is_refused() {
        assert_eq!(
            apply(Route::ChatCompletions, &mut json!({"messages": []}))
                .unwrap_err()
                .code,
            "missing_model"
        );
        assert_eq!(
            apply(Route::ChatCompletions, &mut json!([1]))
                .unwrap_err()
                .code,
            "invalid_body"
        );
    }
}

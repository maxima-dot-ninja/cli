//! Turning `key=value` words, or one JSON object, into the call: the path segments, and the rest as a
//! query or a body. Vaulty spreads a tool's `args` object into `key=value` words, with anything that is
//! not a plain value written as JSON, so that is the shape read here.

use crate::ops::{Method, Op};
use crate::{Fail, SETUP};
use serde_json::{Map, Value};

/// Fields that are always text, so a title of "2027" or a charter of "true" is never read as a number
/// or a yes. Everything else is read as JSON when it parses, which is how lists and numbers arrive.
const TEXT: &[&str] = &[
    "id",
    "plan_id",
    "step_id",
    "prerequisite_step_id",
    "prerequisite_id",
    "proposed_from_step_id",
    "title",
    "charter",
    "purpose",
    "owner",
    "notes",
    "action",
    "choice",
    "claim_token",
    "if_late",
    "label",
    "message_id",
    "updated",
    "starts",
    "due",
    "google_updated",
    "changed_since",
    "status",
    "state",
    "vaulty_conversation_id",
    "method",
    "path",
];

pub fn parse(words: &[String]) -> Result<Map<String, Value>, Fail> {
    let mut args = Map::new();
    for word in words {
        if word.trim_start().starts_with('{') {
            let Ok(Value::Object(object)) = serde_json::from_str::<Value>(word) else {
                return Err(Fail::new(SETUP, format!("`{}` is not a JSON object", short(word))));
            };
            args.extend(object);
            continue;
        }
        let Some((key, value)) = word.split_once('=') else {
            return Err(Fail::new(SETUP, format!("`{}` should be key=value", short(word))));
        };
        args.insert(key.to_string(), read_value(key, value));
    }
    Ok(args)
}

fn read_value(key: &str, value: &str) -> Value {
    if TEXT.contains(&key) {
        return Value::String(value.to_string());
    }
    serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.to_string()))
}

fn short(word: &str) -> String {
    word.chars().take(60).collect()
}

/// A Message-ID is stored without its angle brackets, the way the api keeps it.
pub fn bare_message_id(value: &str) -> String {
    value.trim().trim_start_matches('<').trim_end_matches('>').to_string()
}

/// The path's segments with every `{name}` filled, and the arguments left over.
pub fn fill(op: &Op, args: &Map<String, Value>) -> Result<(Vec<String>, Map<String, Value>), Fail> {
    let mut rest = args.clone();
    let mut segments = Vec::new();
    for part in op.path.split('/').filter(|part| !part.is_empty()) {
        let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) else {
            segments.push(part.to_string());
            continue;
        };
        let value = rest.remove(name).map(text).unwrap_or_default();
        if value.trim().is_empty() {
            return Err(Fail::new(SETUP, format!("{} needs `{name}`", op.name)));
        }
        let value = if name == "message_id" { bare_message_id(&value) } else { value };
        segments.push(value);
    }
    Ok((segments, rest))
}

pub fn text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        other => other.to_string(),
    }
}

/// GET and DELETE carry what is left as a query. POST and PATCH carry it as a JSON body.
pub fn carries_body(method: Method) -> bool {
    matches!(method, Method::Post | Method::Patch)
}

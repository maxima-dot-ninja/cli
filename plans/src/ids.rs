//! The ids a caller writes. The api makes a retry a replay by the caller's own id, so the same call
//! must carry the same ids every time it is sent. Vaulty gives every tool call a stable
//! `VAULTY_TOOL_CALL_ID`, and every id made here comes from it. In a terminal, where there is no tool
//! call, the ids come from the arguments themselves, so the same command sent twice is the same call.
//!
//! A build can name its steps with short keys such as "pack" instead of UUIDs. Each key that the body
//! defines, as a step's or a proposed charter's `id`, becomes one UUID, and every reference to that key
//! in the same body becomes the same UUID. A reference to anything else, such as the passport step in
//! another plan, has to be that step's real id, and is left alone.

use serde_json::{Map, Value};
use uuid::Uuid;

const NAMESPACE: Uuid = Uuid::from_u128(0x6c8e_1a52_3b7d_4f0e_9a41_2d5c_7b9e_8f10);

/// Each list in a build body, and the fields in it that hold a step's or a charter's id.
const REFERENCES: &[(&str, &[&str])] = &[
    ("steps", &["id"]),
    ("dependencies", &["step_id", "prerequisite_step_id"]),
    ("emails", &["step_id"]),
    ("proposed_plans", &["id", "proposed_from_step_id"]),
];

pub struct Ids {
    seed: String,
    /// Every key that was turned into a UUID, so the caller can see which id each step got.
    pub named: Map<String, Value>,
}

impl Ids {
    pub fn new(args: &Map<String, Value>) -> Self {
        let call = std::env::var("VAULTY_TOOL_CALL_ID").unwrap_or_default();
        let seed = match call.trim().is_empty() {
            true => Uuid::new_v5(&NAMESPACE, Value::Object(args.clone()).to_string().as_bytes()).to_string(),
            false => call.trim().to_string(),
        };
        Ids { seed, named: Map::new() }
    }

    fn make(&self, key: &str) -> String {
        Uuid::new_v5(&NAMESPACE, format!("{}:{key}", self.seed).as_bytes()).to_string()
    }

    /// One caller id: kept when it is a UUID, made from the call when it is missing, and made from
    /// its key when it is a key.
    fn own(&mut self, args: &mut Map<String, Value>, field: &str, missing: &str) {
        let given = args.get(field).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let id = match (given.is_empty(), canonical(&given)) {
            (true, _) => self.make(missing),
            (false, Some(uuid)) => uuid,
            (false, None) => self.remember(&given),
        };
        args.insert(field.to_string(), Value::String(id));
    }

    fn remember(&mut self, key: &str) -> String {
        let id = self.make(key);
        self.named.insert(key.to_string(), Value::String(id.clone()));
        id
    }

    pub fn resolve(&mut self, op: &str, args: &mut Map<String, Value>) {
        match op {
            "write_charter" => self.charter(args),
            "add_step" => self.own(args, "id", "step"),
            "build" => self.build(args),
            _ => {}
        }
    }

    fn charter(&mut self, args: &mut Map<String, Value>) {
        self.own(args, "id", "charter");
        let thread = std::env::var("VAULTY_CONVERSATION_ID").unwrap_or_default();
        if !args.contains_key("vaulty_conversation_id") && !thread.trim().is_empty() {
            args.insert("vaulty_conversation_id".into(), Value::String(thread.trim().to_string()));
        }
    }

    fn build(&mut self, args: &mut Map<String, Value>) {
        for (list, prefix) in [("steps", "step"), ("proposed_plans", "charter")] {
            let Some(Value::Array(rows)) = args.get_mut(list) else { continue };
            for (at, row) in rows.iter_mut().enumerate() {
                let Some(row) = row.as_object_mut() else { continue };
                let given = row.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
                let known = canonical(&given).is_some() || self.named.contains_key(&given);
                if given.is_empty() {
                    row.insert("id".into(), Value::String(self.make(&format!("{prefix}:{at}"))));
                }
                if !given.is_empty() && !known {
                    self.remember(&given);
                }
            }
        }
        for (list, fields) in REFERENCES {
            let Some(Value::Array(rows)) = args.get_mut(*list) else { continue };
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                for field in *fields {
                    self.swap(row, field);
                }
            }
        }
    }

    /// A reference to a key this body defined becomes its UUID, and a UUID is written the one way.
    fn swap(&self, row: &mut Map<String, Value>, field: &str) {
        let Some(given) = row.get(field).and_then(Value::as_str).map(|s| s.trim().to_string()) else {
            return;
        };
        let id =
            self.named.get(&given).and_then(Value::as_str).map(str::to_string).or_else(|| canonical(&given));
        if let Some(id) = id {
            row.insert(field.to_string(), Value::String(id));
        }
    }
}

/// A UUID in its hyphenated lower-case form, whichever way it was written.
fn canonical(text: &str) -> Option<String> {
    Uuid::parse_str(text).ok().map(|uuid| uuid.hyphenated().to_string())
}

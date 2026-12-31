use crate::api::gmail::{build_raw_email, GmailApi};
use crate::client::GoogleClient;
use crate::error::{Result, VgoogError};
use serde_json::Value;

fn str_field<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn str_opt<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

/// The id, by whichever name the caller used. An empty one used to reach Gmail as
/// `/messages/?format=full`, which is the LIST endpoint: asked for one message, it answered with the
/// inbox, and the agent reported that the tool "returns lists instead of bodies".
fn id_of<'a>(args: &'a Value, action: &str, names: &[&str]) -> Result<&'a str> {
    names
        .iter()
        .find_map(|name| str_opt(args, name).filter(|id| !id.trim().is_empty()))
        .ok_or_else(|| VgoogError::Other(format!("{action} needs `id` — the id list_messages / list_threads gave you")))
}

const MESSAGE_ID: [&str; 3] = ["id", "message_id", "messageId"];
const THREAD_ID: [&str; 3] = ["id", "thread_id", "threadId"];

fn u32_field(args: &Value, key: &str, default: u32) -> u32 {
    args.get(key).and_then(|v| v.as_u64()).map(|v| v as u32).unwrap_or(default)
}

/// A list of names, given either as an array or as one comma-separated string — Google documents the
/// array, and agents write "From,Subject,Date".
fn names(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::String(joined)) => joined.split(',').map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect(),
        _ => str_array(args, key),
    }
}

fn str_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// The message to save or send, as base64url RFC 2822. Callers arrive with one of three shapes: our
/// `raw`, Gmail's own `{"message": {"raw": ...}}`, or plain `to` / `subject` / `body` (top level or
/// under `message`). Reading only the first meant the other two sent Gmail an empty string, and
/// Gmail saved a blank draft with only From and Date — no error, just a lost message.
fn raw_message(args: &Value) -> Result<String> {
    let raw = str_opt(args, "raw")
        .or_else(|| args.pointer("/message/raw").and_then(Value::as_str))
        .unwrap_or("");
    if !raw.is_empty() {
        return Ok(raw.to_string());
    }

    let fields = args.get("message").filter(|m| m.is_object()).unwrap_or(args);
    let to = str_field(fields, "to");
    if to.is_empty() {
        return Err(VgoogError::Other(
            "needs raw (base64url RFC 2822), message.raw, or to with subject and body".into(),
        ));
    }
    Ok(build_raw_email(to, str_field(fields, "subject"), str_field(fields, "body"), str_opt(fields, "cc"), str_opt(fields, "bcc")))
}

/// The thread a draft is filed in, by whichever name the caller used. Gmail only puts a draft in a
/// thread when the request names it: a reply with the right In-Reply-To, References and Subject but
/// no threadId was saved as a conversation of its own, and the owner never saw it under the email
/// it answered.
fn thread_of(args: &Value) -> Option<&str> {
    ["thread_id", "threadId"]
        .iter()
        .find_map(|name| str_opt(args, name))
        .or_else(|| args.pointer("/message/threadId").and_then(Value::as_str))
        .filter(|id| !id.trim().is_empty())
}

/// The message from `raw_file`: a whole RFC 822 message on disk, not base64. A message with an
/// attachment does not fit in an argument — argv stops at 1 MB on macOS, and a 6 MB video is 8 MB of
/// base64.
fn raw_file(args: &Value) -> Result<Option<Vec<u8>>> {
    let Some(path) = str_opt(args, "raw_file").filter(|path| !path.trim().is_empty()) else { return Ok(None) };
    let message = std::fs::read(path).map_err(|e| VgoogError::Other(format!("could not read raw_file {path}: {e}")))?;
    if message.is_empty() {
        return Err(VgoogError::Other(format!("raw_file {path} is empty, and Gmail would save a blank draft")));
    }
    Ok(Some(message))
}

/// Creates a draft, or rewrites draft `id`. A `raw_file` goes up through Gmail's upload endpoint;
/// every other shape goes as a JSON `raw`.
async fn draft(api: &GmailApi<'_>, id: Option<&str>, args: &Value) -> Result<Value> {
    let thread = thread_of(args);
    if let Some(message) = raw_file(args)? {
        return api.upload_draft(id, message, thread).await;
    }
    let raw = raw_message(args)?;
    match id {
        Some(id) => api.update_draft(id, &raw, thread).await,
        None => api.create_draft(&raw, thread).await,
    }
}

pub async fn execute(client: &GoogleClient, action: &str, args: Value) -> Result<Value> {
    let api = GmailApi::new(client);
    match action {
        "list_messages" => {
            api.list_messages(str_opt(&args, "query"), None, u32_field(&args, "max_results", 20), str_opt(&args, "page_token")).await
        }
        // Readable unless one of Gmail's other shapes is asked for by name: headers, decoded text,
        // attachments. "full" is readable too — agents pass it meaning "everything", and got 44 KB
        // of base64 they then paid another model to decode.
        "get_message" => {
            let id = id_of(&args, action, &MESSAGE_ID)?;
            match str_opt(&args, "format").filter(|format| *format != "full") {
                Some(format) => api.get_message(id, format, &names(&args, "metadata_headers")).await,
                None => api.get_message(id, "full", &[]).await.map(|full| super::readable::message(&full)),
            }
        }
        "send_message" => api.send_message(&raw_message(&args)?).await,
        "trash_message" => api.trash_message(str_field(&args, "id")).await,
        "untrash_message" => api.untrash_message(str_field(&args, "id")).await,
        "delete_message" => api.delete_message(str_field(&args, "id")).await,
        "modify_message" => {
            let add = str_array(&args, "add_labels");
            let remove = str_array(&args, "remove_labels");
            // Gmail answers this with "no label updates were provided", which reads like a
            // permissions problem and is not one. Say what was actually missing.
            if add.is_empty() && remove.is_empty() {
                return Err(VgoogError::Other(
                    "modify_message needs add_labels or remove_labels (arrays of label IDs; addLabelIds / removeLabelIds also accepted)".into(),
                ));
            }
            let add_refs: Vec<&str> = add.iter().map(|s| s.as_str()).collect();
            let remove_refs: Vec<&str> = remove.iter().map(|s| s.as_str()).collect();
            api.modify_message(str_field(&args, "id"), &add_refs, &remove_refs).await
        }
        "batch_modify_messages" => {
            let ids = str_array(&args, "ids");
            let add = str_array(&args, "add_labels");
            let remove = str_array(&args, "remove_labels");
            if add.is_empty() && remove.is_empty() {
                return Err(VgoogError::Other(
                    "batch_modify_messages needs add_labels or remove_labels (arrays of label IDs; addLabelIds / removeLabelIds also accepted)".into(),
                ));
            }
            let id_refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
            let add_refs: Vec<&str> = add.iter().map(|s| s.as_str()).collect();
            let remove_refs: Vec<&str> = remove.iter().map(|s| s.as_str()).collect();
            api.batch_modify_messages(&id_refs, &add_refs, &remove_refs).await
        }
        "batch_delete_messages" => {
            let ids = str_array(&args, "ids");
            let id_refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
            api.batch_delete_messages(&id_refs).await
        }
        "get_attachment" => api.get_attachment(str_field(&args, "message_id"), str_field(&args, "attachment_id")).await,
        "list_threads" => api.list_threads(str_opt(&args, "query"), u32_field(&args, "max_results", 20), str_opt(&args, "page_token")).await,
        "get_thread" => {
            let id = id_of(&args, action, &THREAD_ID)?;
            match str_opt(&args, "format").filter(|format| *format != "full") {
                Some(format) => api.get_thread(id, format).await,
                None => api.get_thread(id, "full").await.map(|full| super::readable::thread(&full)),
            }
        }
        "trash_thread" => api.trash_thread(str_field(&args, "id")).await,
        "untrash_thread" => api.untrash_thread(str_field(&args, "id")).await,
        "delete_thread" => api.delete_thread(str_field(&args, "id")).await,
        "modify_thread" => {
            let add = str_array(&args, "add_labels");
            let remove = str_array(&args, "remove_labels");
            if add.is_empty() && remove.is_empty() {
                return Err(VgoogError::Other(
                    "modify_thread needs add_labels or remove_labels (arrays of label IDs; addLabelIds / removeLabelIds also accepted)".into(),
                ));
            }
            let add_refs: Vec<&str> = add.iter().map(|s| s.as_str()).collect();
            let remove_refs: Vec<&str> = remove.iter().map(|s| s.as_str()).collect();
            api.modify_thread(str_field(&args, "id"), &add_refs, &remove_refs).await
        }
        "list_labels" => api.list_labels().await,
        "get_label" => api.get_label(str_field(&args, "id")).await,
        "create_label" => api.create_label(
            str_field(&args, "name"),
            str_opt(&args, "label_list_visibility").unwrap_or("labelShow"),
            str_opt(&args, "message_list_visibility").unwrap_or("show"),
        ).await,
        "update_label" => api.update_label(str_field(&args, "id"), str_field(&args, "name")).await,
        "delete_label" => api.delete_label(str_field(&args, "id")).await,
        "list_drafts" => api.list_drafts(u32_field(&args, "max_results", 20), str_opt(&args, "page_token")).await,
        "get_draft" => api.get_draft(str_field(&args, "id"), str_opt(&args, "format").unwrap_or("full")).await,
        "create_draft" => draft(&api, None, &args).await,
        "update_draft" => draft(&api, Some(str_field(&args, "id")), &args).await,
        "send_draft" => api.send_draft(str_field(&args, "id")).await,
        "delete_draft" => api.delete_draft(str_field(&args, "id")).await,
        "get_vacation_settings" => api.get_vacation_settings().await,
        "update_vacation_settings" => api.update_vacation_settings(&args["settings"]).await,
        "get_auto_forwarding" => api.get_auto_forwarding().await,
        "update_auto_forwarding" => api.update_auto_forwarding(&args["settings"]).await,
        "get_imap_settings" => api.get_imap_settings().await,
        "update_imap_settings" => api.update_imap_settings(&args["settings"]).await,
        "get_pop_settings" => api.get_pop_settings().await,
        "update_pop_settings" => api.update_pop_settings(&args["settings"]).await,
        "get_language_settings" => api.get_language_settings().await,
        "update_language_settings" => api.update_language_settings(str_field(&args, "display_language")).await,
        "list_filters" => api.list_filters().await,
        "get_filter" => api.get_filter(str_field(&args, "id")).await,
        "create_filter" => api.create_filter(&args["filter"]).await,
        "delete_filter" => api.delete_filter(str_field(&args, "id")).await,
        "list_forwarding_addresses" => api.list_forwarding_addresses().await,
        "create_forwarding_address" => api.create_forwarding_address(str_field(&args, "email")).await,
        "delete_forwarding_address" => api.delete_forwarding_address(str_field(&args, "email")).await,
        "list_send_as" => api.list_send_as().await,
        "get_send_as" => api.get_send_as(str_field(&args, "email")).await,
        "create_send_as" => api.create_send_as(&args["send_as"]).await,
        "update_send_as" => api.update_send_as(str_field(&args, "email"), &args["send_as"]).await,
        "delete_send_as" => api.delete_send_as(str_field(&args, "email")).await,
        "verify_send_as" => api.verify_send_as(str_field(&args, "email")).await,
        "list_delegates" => api.list_delegates().await,
        "add_delegate" => api.add_delegate(str_field(&args, "email")).await,
        "remove_delegate" => api.remove_delegate(str_field(&args, "email")).await,
        "get_profile" => api.get_profile().await,
        "list_history" => api.list_history(
            str_field(&args, "start_history_id"),
            u32_field(&args, "max_results", 100),
            str_opt(&args, "page_token"),
        ).await,
        _ => Err(VgoogError::Other(format!("Unknown gmail action: {action}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn raw_passes_through() {
        assert_eq!(raw_message(&json!({ "raw": "abc" })).unwrap(), "abc");
    }

    #[test]
    fn gmail_message_shape_is_read() {
        // The shape that produced blank drafts: Gmail's request body, handed over as-is.
        assert_eq!(raw_message(&json!({ "message": { "raw": "abc" } })).unwrap(), "abc");
    }

    #[test]
    fn plain_fields_are_built_into_a_message() {
        let expected = build_raw_email("a@b.c", "Hi", "Body", None, None);
        assert_eq!(raw_message(&json!({ "to": "a@b.c", "subject": "Hi", "body": "Body" })).unwrap(), expected);
        assert_eq!(raw_message(&json!({ "message": { "to": "a@b.c", "subject": "Hi", "body": "Body" } })).unwrap(), expected);
    }

    #[test]
    fn no_message_is_refused_rather_than_saved_blank() {
        assert!(raw_message(&json!({})).is_err());
        assert!(raw_message(&json!({ "raw": "" })).is_err());
    }

    #[test]
    fn thread_is_read_by_any_name() {
        assert_eq!(thread_of(&json!({ "raw": "abc", "thread_id": "t1" })), Some("t1"));
        assert_eq!(thread_of(&json!({ "raw": "abc", "threadId": "t1" })), Some("t1"));
        assert_eq!(thread_of(&json!({ "message": { "raw": "abc", "threadId": "t1" } })), Some("t1"));
        assert_eq!(thread_of(&json!({ "raw": "abc", "thread_id": " " })), None);
        assert_eq!(thread_of(&json!({ "raw": "abc" })), None);
    }

    #[test]
    fn raw_file_is_read_whole_and_never_blank() {
        let dir = std::env::temp_dir().join(format!("vgoog-raw-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (full, empty) = (dir.join("full.eml"), dir.join("empty.eml"));
        std::fs::write(&full, b"From: a\r\n\r\nhi").unwrap();
        std::fs::write(&empty, b"").unwrap();

        assert_eq!(raw_file(&json!({ "raw_file": full })).unwrap(), Some(b"From: a\r\n\r\nhi".to_vec()));
        assert_eq!(raw_file(&json!({ "raw": "abc" })).unwrap(), None);
        assert!(raw_file(&json!({ "raw_file": empty })).is_err());
        assert!(raw_file(&json!({ "raw_file": dir.join("missing.eml") })).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! `plans tools`: every operation, with its arguments and its effect. The table in `ops.rs` is what
//! the program knows. The api lists its own routes at `GET /docs/postman`, so the live list is read
//! too and the Plans routes in it are matched to the table. A route the api gained after this build
//! still shows up, under `unlisted`, and `plans call route` reaches it the same day.

use crate::api;
use crate::ops::{route, OPS};
use serde_json::{json, Value};
use std::time::Duration;

/// The first path segments that make a route a Plans route.
const ROOTS: &[&str] = &["plans", "steps"];

struct Live {
    method: String,
    route: String,
    title: String,
    body: Vec<String>,
}

/// The same route with its parameter names dropped, so `:prerequisite_id` and `:id` still match.
fn shape(method: &str, path: &str) -> String {
    let parts: Vec<&str> =
        path.split('/').map(|part| if part.starts_with(':') { ":" } else { part }).collect();
    format!("{} {}", method.to_uppercase(), parts.join("/"))
}

fn walk(items: &Value, found: &mut Vec<Live>) {
    for item in items.as_array().into_iter().flatten() {
        walk(&item["item"], found);
        let request = &item["request"];
        let Some(method) = request["method"].as_str() else { continue };
        let segments: Vec<&str> = request["url"]["path"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .skip(1)
            .collect();
        if !segments.first().is_some_and(|first| ROOTS.contains(first)) {
            continue;
        }
        let raw = request["body"]["raw"].as_str().unwrap_or("{}");
        let body = serde_json::from_str::<Value>(raw).ok();
        let body =
            body.as_ref().and_then(Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default();
        let title = item["name"].as_str().unwrap_or_default().to_string();
        found.push(Live {
            method: method.to_uppercase(),
            route: format!("/{}", segments.join("/")),
            title,
            body,
        });
    }
}

fn live() -> Result<Vec<Live>, String> {
    let url = api::url(&["docs".into(), "postman".into()]).map_err(|fail| fail.error)?;
    let client = api::client(Duration::from_secs(8)).map_err(|fail| fail.error)?;
    let response = client.get(url).send().map_err(|e| format!("the api could not be reached: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("the api answered {} to GET /v1/docs/postman", response.status().as_u16()));
    }
    let collection: Value = response.json().map_err(|e| format!("the route list did not parse: {e}"))?;
    let mut found = Vec::new();
    walk(&collection["item"], &mut found);
    Ok(found)
}

pub fn list() -> Value {
    let (routes, problem) = match live() {
        Ok(routes) => (routes, None),
        Err(problem) => (Vec::new(), Some(problem)),
    };
    let operations: Vec<Value> = OPS
        .iter()
        .map(|op| {
            let path = route(op.path);
            let seen = routes.iter().find(|r| shape(&r.method, &r.route) == shape(op.method.word(), &path));
            json!({
                "op": op.name, "group": op.group, "method": op.method.word(), "route": format!("/v1{path}"),
                "effect": op.effect.word(), "args": op.args, "does": op.does,
                "live": problem.is_none().then_some(seen.is_some()),
            })
        })
        .collect();
    let known: Vec<String> = OPS.iter().map(|op| shape(op.method.word(), &route(op.path))).collect();
    let unlisted: Vec<Value> = routes
        .iter()
        .filter(|r| !known.contains(&shape(&r.method, &r.route)))
        .map(|r| {
            json!({
                "method": r.method, "route": format!("/v1{}", r.route), "title": r.title, "body": r.body,
                "call": format!("plans call route method={} path={} …", r.method, r.route),
            })
        })
        .collect();
    let source = match &problem {
        None => json!({ "source": "live", "checked": "GET /v1/docs/postman" }),
        Some(why) => json!({ "source": "static", "note": format!("This is the built-in list only: {why}.") }),
    };
    json!({ "ok": true, "source": source, "operations": operations, "unlisted": unlisted })
}

//! The prop merge engine.
//!
//! A faithful port of the rules the official JavaScript client applies in
//! `Response::mergeProps` and `CurrentPage::mergeOncePropsIntoResponse`, so a
//! native client merges partial responses exactly like a browser would:
//!
//! - partial reloads keep the props they didn't ask for,
//! - `mergeProps` / `prependProps` append / prepend arrays and shallow-merge objects,
//! - `deepMergeProps` merge recursively,
//! - `matchPropsOn` (`users.data.id`) replaces matching items instead of duplicating them,
//! - `scrollProps`, `liveProps` and `onceProps` metadata are preserved,
//! - once props the server skipped are restored from the current page.
//!
//! Everything here is pure data manipulation, testable without GPUI or HTTP.

use serde_json::{Map, Value};

use super::path;
use crate::protocol::Page;

/// The parts of the visit that decide how a response merges.
#[derive(Debug, Clone, Copy, Default)]
pub struct MergeContext<'a> {
    /// The props the visit asked for.
    pub only: &'a [String],
    /// The props the visit excluded.
    pub except: &'a [String],
    /// The props whose merge state the visit reset.
    pub reset: &'a [String],
    /// Whether the visit loads deferred props.
    pub deferred_request: bool,
    /// Whether existing validation errors survive a response without errors.
    pub preserve_errors: bool,
}

impl MergeContext<'_> {
    /// Whether the visit is a partial reload.
    pub fn is_partial(&self) -> bool {
        !self.only.is_empty() || !self.except.is_empty() || !self.reset.is_empty()
    }

    /// Whether the visit asked the server for `prop` (same rules as the
    /// server's partial reload filter).
    pub fn requests_prop(&self, prop: &str) -> bool {
        if self.only.is_empty() && self.except.is_empty() {
            return false;
        }
        if !self.only.is_empty() && !self.only.iter().any(|c| is_path_or_sub_path(prop, c)) {
            return false;
        }
        !self.except.iter().any(|c| is_path_or_sub_path(prop, c))
    }
}

/// Whether `path` is `candidate` or nested under it.
pub fn is_path_or_sub_path(path: &str, candidate: &str) -> bool {
    path == candidate || (path.starts_with(candidate) && path[candidate.len()..].starts_with('.'))
}

/// Merge an incoming response into the current page, in place.
///
/// Applies partial reload merging (only for partial visits to the same
/// component), then restores once props.
pub fn merge_response(current: &Page, incoming: &mut Page, ctx: &MergeContext<'_>) {
    if ctx.is_partial() && incoming.component == current.component {
        merge_partial(current, incoming, ctx);
    }
    merge_once_props(current, incoming, false);
}

fn merge_partial(current: &Page, incoming: &mut Page, ctx: &MergeContext<'_>) {
    let match_on = incoming.metadata.match_props_on.clone();

    for prop in incoming.metadata.merge_props.clone() {
        merge_prop(current, incoming, &prop, &match_on, true);
    }
    for prop in incoming.metadata.prepend_props.clone() {
        merge_prop(current, incoming, &prop, &match_on, false);
    }
    for prop in incoming.metadata.deep_merge_props.clone() {
        let existing = path::get(&current.props, &prop).cloned();
        if let Some(source) = path::get(&incoming.props, &prop).cloned() {
            let merged = deep_merge(existing, source, &prop, &match_on);
            path::set(&mut incoming.props, &prop, merged);
        }
    }

    // `only: ["user.name"]` returns a partial `user`: merge it into the current one.
    let nested_top_keys: Vec<&str> = ctx
        .only
        .iter()
        .chain(ctx.except)
        .filter(|prop| prop.contains('.'))
        .filter_map(|prop| prop.split('.').next())
        .collect();
    for key in nested_top_keys {
        if let (Some(Value::Object(existing)), Some(Value::Object(_))) =
            (current.props.get(key), incoming.props.get(key))
        {
            let Some(Value::Object(source)) = incoming.props.shift_remove(key) else {
                unreachable!()
            };
            incoming.props.insert(
                key.to_owned(),
                Value::Object(deep_merge_objects(existing.clone(), source)),
            );
        }
    }

    // Keep the props the partial reload didn't return.
    let mut props = current.props.clone();
    for (key, value) in std::mem::take(&mut incoming.props) {
        props.insert(key, value);
    }
    incoming.props = props;

    if should_preserve_errors(current, incoming, ctx) {
        if let Some(errors) = current.props.get("errors") {
            incoming.props.insert("errors".into(), errors.clone());
        }
    }

    let metadata = &mut incoming.metadata;
    metadata.scroll_props = overlay(&current.metadata.scroll_props, &metadata.scroll_props);
    metadata.live_props = overlay(&current.metadata.live_props, &metadata.live_props);
    metadata.once_props = overlay(&current.metadata.once_props, &metadata.once_props);
    // Keep the page's deferred groups, so props still loading stay known as
    // pending (the JavaScript client keeps them as `initialDeferredProps`).
    metadata.deferred_props = overlay(&current.metadata.deferred_props, &metadata.deferred_props);

    // Deferred loads replay the initial flash; a plain partial reload uses
    // whatever the server sent, clearing stale flash.
    if ctx.deferred_request {
        incoming.flash = current.flash.clone();
    }

    let mut rescued: Vec<String> = current
        .metadata
        .rescued_props
        .iter()
        .filter(|prop| !ctx.requests_prop(prop))
        .cloned()
        .collect();
    for prop in &incoming.metadata.rescued_props {
        if !rescued.contains(prop) {
            rescued.push(prop.clone());
        }
    }
    incoming.metadata.rescued_props = rescued;
}

fn overlay<V: Clone>(
    current: &indexmap::IndexMap<String, V>,
    incoming: &indexmap::IndexMap<String, V>,
) -> indexmap::IndexMap<String, V> {
    let mut merged = current.clone();
    for (key, value) in incoming {
        merged.insert(key.clone(), value.clone());
    }
    merged
}

fn merge_prop(current: &Page, incoming: &mut Page, prop: &str, match_on: &[String], append: bool) {
    let existing = path::get(&current.props, prop);
    let merged = match path::get(&incoming.props, prop) {
        Some(Value::Array(items)) => {
            let existing = match existing {
                Some(Value::Array(existing)) => existing.clone(),
                _ => Vec::new(),
            };
            Value::Array(merge_or_match_items(
                existing,
                items.clone(),
                prop,
                match_on,
                append,
            ))
        }
        Some(Value::Object(object)) => {
            let mut merged = match existing {
                Some(Value::Object(existing)) => existing.clone(),
                _ => Map::new(),
            };
            for (key, value) in object {
                merged.insert(key.clone(), value.clone());
            }
            Value::Object(merged)
        }
        _ => return,
    };
    path::set(&mut incoming.props, prop, merged);
}

fn deep_merge(
    target: Option<Value>,
    source: Value,
    match_prop: &str,
    match_on: &[String],
) -> Value {
    match source {
        Value::Array(items) => {
            let existing = match target {
                Some(Value::Array(existing)) => existing,
                _ => Vec::new(),
            };
            Value::Array(merge_or_match_items(
                existing, items, match_prop, match_on, true,
            ))
        }
        Value::Object(source) => {
            let mut target = match target {
                Some(Value::Object(target)) => target,
                _ => Map::new(),
            };
            for (key, value) in source {
                let existing = target.get(&key).cloned();
                let merged = deep_merge(existing, value, &format!("{match_prop}.{key}"), match_on);
                target.insert(key, merged);
            }
            Value::Object(target)
        }
        scalar => scalar,
    }
}

fn deep_merge_objects(
    mut target: Map<String, Value>,
    source: Map<String, Value>,
) -> Map<String, Value> {
    for (key, value) in source {
        let merged = match (target.shift_remove(&key), value) {
            (Some(Value::Object(existing)), Value::Object(incoming)) => {
                Value::Object(deep_merge_objects(existing, incoming))
            }
            (_, incoming) => incoming,
        };
        target.insert(key, merged);
    }
    target
}

/// Append or prepend `new_items` to `existing`, replacing items whose
/// `matchPropsOn` key matches instead of duplicating them.
pub fn merge_or_match_items(
    existing: Vec<Value>,
    new_items: Vec<Value>,
    match_prop: &str,
    match_on: &[String],
    append: bool,
) -> Vec<Value> {
    let key = match_on
        .iter()
        .find(|key| {
            key.rsplit_once('.')
                .is_some_and(|(parent, _)| parent == match_prop)
        })
        .and_then(|key| key.rsplit_once('.'))
        .map(|(_, unique)| unique);

    let Some(unique) = key else {
        return if append {
            existing.into_iter().chain(new_items).collect()
        } else {
            new_items.into_iter().chain(existing).collect()
        };
    };

    let id = |item: &Value| {
        item.as_object()
            .and_then(|object| object.get(unique))
            .cloned()
    };
    let new_ids: Vec<Value> = new_items.iter().filter_map(id).collect();

    if append {
        let existing_ids: Vec<Value> = existing.iter().filter_map(id).collect();
        let mut result: Vec<Value> = existing
            .into_iter()
            .map(|item| match id(&item) {
                Some(key) => new_items
                    .iter()
                    .rev()
                    .find(|candidate| id(candidate).as_ref() == Some(&key))
                    .cloned()
                    .unwrap_or(item),
                None => item,
            })
            .collect();
        result.extend(
            new_items
                .into_iter()
                .filter(|item| id(item).is_none_or(|key| !existing_ids.contains(&key))),
        );
        result
    } else {
        let untouched = existing
            .into_iter()
            .filter(|item| id(item).is_none_or(|key| !new_ids.contains(&key)));
        new_items.into_iter().chain(untouched).collect()
    }
}

fn should_preserve_errors(current: &Page, incoming: &Page, ctx: &MergeContext<'_>) -> bool {
    if !ctx.preserve_errors {
        return false;
    }
    let has_errors = |page: &Page| {
        page.props
            .get("errors")
            .and_then(Value::as_object)
            .is_some_and(|errors| !errors.is_empty())
    };
    has_errors(current) && !has_errors(incoming)
}

/// Restore once props the server skipped because the client already had them
/// (`X-Inertia-Except-Once-Props`), keeping their original expiry.
///
/// With `force`, the remembered value wins even when the response has one.
pub fn merge_once_props(current: &Page, incoming: &mut Page, force: bool) {
    let entries: Vec<(String, String)> = incoming
        .metadata
        .once_props
        .iter()
        .map(|(key, state)| (key.clone(), state.prop.clone()))
        .collect();

    for (key, prop) in entries {
        let Some(existing) = current.metadata.once_props.get(&key) else {
            continue;
        };
        if force || path::get(&incoming.props, &prop).is_none() {
            if let Some(value) = path::get(&current.props, &existing.prop).cloned() {
                path::set(&mut incoming.props, &prop, value);
            }
            if let Some(state) = incoming.metadata.once_props.get_mut(&key) {
                state.expires_at = existing.expires_at;
            }
        }
    }
}

/// The once props to announce in `X-Inertia-Except-Once-Props`: those the
/// page has loaded and that haven't expired.
pub fn loaded_once_props(page: &Page, now_millis: u64) -> Vec<String> {
    page.metadata
        .once_props
        .iter()
        .filter(|(_, state)| path::get(&page.props, &state.prop).is_some())
        .filter(|(_, state)| state.expires_at.is_none_or(|expires| expires > now_millis))
        .map(|(key, _)| key.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn page(value: Value) -> Page {
        serde_json::from_value(value).unwrap()
    }

    fn only(props: &[&str]) -> Vec<String> {
        props.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn partial_reloads_keep_props_they_did_not_request() {
        let current = page(json!({
            "component": "Users/Index", "url": "/users", "version": "1",
            "props": { "users": [1, 2], "filters": { "q": "a" }, "statistics": { "count": 2 } },
        }));
        let mut incoming = page(json!({
            "component": "Users/Index", "url": "/users", "version": "1",
            "props": { "statistics": { "count": 3 } },
        }));
        let requested = only(&["statistics"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(
            Value::Object(incoming.props),
            json!({ "users": [1, 2], "filters": { "q": "a" }, "statistics": { "count": 3 } })
        );
    }

    #[test]
    fn a_full_visit_replaces_the_props() {
        let current =
            page(json!({ "component": "A", "url": "/", "version": "1", "props": { "x": 1 } }));
        let mut incoming =
            page(json!({ "component": "A", "url": "/", "version": "1", "props": { "y": 2 } }));

        merge_response(&current, &mut incoming, &MergeContext::default());

        assert_eq!(Value::Object(incoming.props), json!({ "y": 2 }));
    }

    #[test]
    fn partial_reloads_of_another_component_are_not_merged() {
        let current =
            page(json!({ "component": "A", "url": "/", "version": "1", "props": { "x": 1 } }));
        let mut incoming =
            page(json!({ "component": "B", "url": "/", "version": "1", "props": { "y": 2 } }));
        let requested = only(&["y"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(Value::Object(incoming.props), json!({ "y": 2 }));
    }

    #[test]
    fn merge_props_append_and_prepend() {
        let current = page(json!({
            "component": "Feed", "url": "/", "version": "1",
            "props": { "posts": [1, 2], "notifications": ["b"], "meta": { "a": 1 } },
        }));
        let mut incoming = page(json!({
            "component": "Feed", "url": "/", "version": "1",
            "props": { "posts": [3], "notifications": ["a"], "meta": { "b": 2 } },
            "mergeProps": ["posts", "meta"], "prependProps": ["notifications"],
        }));
        let requested = only(&["posts", "notifications", "meta"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(incoming.props["posts"], json!([1, 2, 3]));
        assert_eq!(incoming.props["notifications"], json!(["a", "b"]));
        assert_eq!(incoming.props["meta"], json!({ "a": 1, "b": 2 }));
    }

    #[test]
    fn match_on_replaces_matching_items() {
        let current = page(json!({
            "component": "Users", "url": "/", "version": "1",
            "props": { "users": { "data": [{ "id": 1, "n": "a" }, { "id": 2, "n": "b" }] } },
        }));
        let mut incoming = page(json!({
            "component": "Users", "url": "/", "version": "1",
            "props": { "users": { "data": [{ "id": 2, "n": "B" }, { "id": 3, "n": "c" }] } },
            "mergeProps": ["users.data"], "matchPropsOn": ["users.data.id"],
        }));
        let requested = only(&["users"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(
            incoming.props["users"]["data"],
            json!([{ "id": 1, "n": "a" }, { "id": 2, "n": "B" }, { "id": 3, "n": "c" }])
        );
    }

    #[test]
    fn prepend_with_match_on_moves_matching_items_first() {
        let merged = merge_or_match_items(
            vec![json!({ "id": 1 }), json!({ "id": 2 })],
            vec![json!({ "id": 2, "new": true }), json!({ "id": 0 })],
            "items",
            &only(&["items.id"]),
            false,
        );

        assert_eq!(
            merged,
            vec![
                json!({ "id": 2, "new": true }),
                json!({ "id": 0 }),
                json!({ "id": 1 })
            ]
        );
    }

    #[test]
    fn deep_merge_merges_recursively() {
        let current = page(json!({
            "component": "Chat", "url": "/", "version": "1",
            "props": { "chat": { "messages": [{ "id": 1 }], "meta": { "a": 1, "b": 1 } } },
        }));
        let mut incoming = page(json!({
            "component": "Chat", "url": "/", "version": "1",
            "props": { "chat": { "messages": [{ "id": 2 }], "meta": { "b": 2 } } },
            "deepMergeProps": ["chat"],
        }));
        let requested = only(&["chat"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(
            incoming.props["chat"],
            json!({ "messages": [{ "id": 1 }, { "id": 2 }], "meta": { "a": 1, "b": 2 } })
        );
    }

    #[test]
    fn nested_only_paths_merge_into_the_existing_object() {
        let current = page(json!({
            "component": "P", "url": "/", "version": "1",
            "props": { "user": { "name": "a", "email": "e" } },
        }));
        let mut incoming = page(json!({
            "component": "P", "url": "/", "version": "1",
            "props": { "user": { "name": "b" } },
        }));
        let requested = only(&["user.name"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(incoming.props["user"], json!({ "name": "b", "email": "e" }));
    }

    #[test]
    fn errors_are_preserved_on_request() {
        let current = page(json!({
            "component": "F", "url": "/", "version": "1", "props": { "errors": { "name": "Required" } },
        }));
        let mut incoming = page(json!({
            "component": "F", "url": "/", "version": "1", "props": { "errors": {}, "stats": 1 },
        }));
        let requested = only(&["stats"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                preserve_errors: true,
                deferred_request: true,
                ..Default::default()
            },
        );

        assert_eq!(incoming.props["errors"], json!({ "name": "Required" }));
    }

    #[test]
    fn deferred_loads_keep_the_initial_flash() {
        let current = page(
            json!({ "component": "F", "url": "/", "version": "1", "props": {}, "flash": { "ok": 1 } }),
        );
        let mut incoming =
            page(json!({ "component": "F", "url": "/", "version": "1", "props": { "a": 1 } }));
        let requested = only(&["a"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                deferred_request: true,
                ..Default::default()
            },
        );

        assert_eq!(incoming.flash["ok"], json!(1));
    }

    #[test]
    fn once_props_are_restored_with_their_expiry() {
        let current = page(json!({
            "component": "A", "url": "/a", "version": "1", "props": { "plans": ["x"] },
            "onceProps": { "plans": { "prop": "plans", "expiresAt": 99 } },
        }));
        let mut incoming = page(json!({
            "component": "B", "url": "/b", "version": "1", "props": {},
            "onceProps": { "plans": { "prop": "plans", "expiresAt": 500 } },
        }));

        merge_response(&current, &mut incoming, &MergeContext::default());

        assert_eq!(incoming.props["plans"], json!(["x"]));
        assert_eq!(incoming.metadata.once_props["plans"].expires_at, Some(99));
    }

    #[test]
    fn loaded_once_props_skip_missing_and_expired_ones() {
        let page = page(json!({
            "component": "A", "url": "/", "version": "1", "props": { "a": 1, "b": 2 },
            "onceProps": {
                "a": { "prop": "a", "expiresAt": null },
                "b": { "prop": "b", "expiresAt": 10 },
                "c": { "prop": "c", "expiresAt": null },
            },
        }));

        assert_eq!(loaded_once_props(&page, 20), ["a"]);
        assert_eq!(loaded_once_props(&page, 5), ["a", "b"]);
    }

    #[test]
    fn rescued_props_drop_entries_the_reload_requested() {
        let mut current =
            page(json!({ "component": "A", "url": "/", "version": "1", "props": {} }));
        current.metadata.rescued_props = only(&["a", "b"]);
        let mut incoming =
            page(json!({ "component": "A", "url": "/", "version": "1", "props": {} }));
        incoming.metadata.rescued_props = only(&["c"]);
        let requested = only(&["a"]);

        merge_response(
            &current,
            &mut incoming,
            &MergeContext {
                only: &requested,
                ..Default::default()
            },
        );

        assert_eq!(incoming.metadata.rescued_props, ["b", "c"]);
    }
}

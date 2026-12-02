//! Dotted prop paths (`users.data`, `users.0.name`), as used by the protocol
//! metadata (`mergeProps`, `matchPropsOn`, `onceProps`, ...).

use serde_json::{Map, Value};

/// Get the value at a dotted path.
pub fn get<'a>(props: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut segments = path.split('.');
    let mut current = props.get(segments.next()?)?;

    for segment in segments {
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }

    Some(current)
}

/// Set the value at a dotted path, creating objects (or arrays, for integer
/// segments) along the way, like the JavaScript client.
pub fn set(props: &mut Map<String, Value>, path: &str, value: Value) {
    let segments: Vec<&str> = path.split('.').collect();
    let (first, rest) = match segments.split_first() {
        Some(split) => split,
        None => return,
    };

    if rest.is_empty() {
        props.insert((*first).to_owned(), value);
        return;
    }

    let slot = props
        .entry((*first).to_owned())
        .or_insert_with(|| container_for(rest[0]));
    set_in(slot, rest, value);
}

fn set_in(node: &mut Value, segments: &[&str], value: Value) {
    let (segment, rest) = match segments.split_first() {
        Some(split) => split,
        None => {
            *node = value;
            return;
        }
    };

    if !node.is_object() && !node.is_array() {
        *node = container_for(segment);
    }

    let child = match node {
        Value::Array(items) => match segment.parse::<usize>() {
            Ok(index) => {
                if items.len() <= index {
                    items.resize(index + 1, Value::Null);
                }
                &mut items[index]
            }
            Err(_) => {
                // A non-index segment on an array: turn it into an object.
                *node = Value::Object(Map::new());
                return set_in(node, segments, value);
            }
        },
        Value::Object(map) => map.entry((*segment).to_owned()).or_insert(Value::Null),
        _ => unreachable!(),
    };

    if rest.is_empty() {
        *child = value;
    } else {
        if !child.is_object() && !child.is_array() {
            *child = container_for(rest[0]);
        }
        set_in(child, rest, value);
    }
}

fn container_for(segment: &str) -> Value {
    let is_index = segment == "0"
        || (!segment.starts_with('0')
            && segment.bytes().all(|b| b.is_ascii_digit())
            && !segment.is_empty());

    if is_index {
        Value::Array(Vec::new())
    } else {
        Value::Object(Map::new())
    }
}

/// Remove the value at a dotted path.
pub fn remove(props: &mut Map<String, Value>, path: &str) -> Option<Value> {
    match path.rsplit_once('.') {
        None => props.shift_remove(path),
        Some((parent, key)) => {
            let parent = get_mut(props, parent)?;
            match parent {
                Value::Object(map) => map.shift_remove(key),
                _ => None,
            }
        }
    }
}

fn get_mut<'a>(props: &'a mut Map<String, Value>, path: &str) -> Option<&'a mut Value> {
    let mut segments = path.split('.');
    let mut current = props.get_mut(segments.next()?)?;

    for segment in segments {
        current = match current {
            Value::Object(map) => map.get_mut(segment)?,
            Value::Array(items) => items.get_mut(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }

    Some(current)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn props(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn gets_nested_values_and_array_items() {
        let props = props(json!({ "users": { "data": [{ "id": 1 }] } }));

        assert_eq!(get(&props, "users.data.0.id"), Some(&json!(1)));
        assert_eq!(get(&props, "users.missing"), None);
        assert_eq!(get(&props, "users.data.x"), None);
    }

    #[test]
    fn sets_values_creating_containers() {
        let mut props = Map::new();
        set(&mut props, "a.b.c", json!(1));
        set(&mut props, "list.0", json!("x"));

        assert_eq!(
            Value::Object(props),
            json!({ "a": { "b": { "c": 1 } }, "list": ["x"] })
        );
    }

    #[test]
    fn removes_values() {
        let mut props = props(json!({ "a": { "b": 1, "c": 2 } }));
        assert_eq!(remove(&mut props, "a.b"), Some(json!(1)));
        assert_eq!(Value::Object(props), json!({ "a": { "c": 2 } }));
    }
}

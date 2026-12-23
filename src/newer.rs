//! Files that a newer Sharecrab has written. What this version doesn't know in them is left out when
//! they're read, and is still there after this version has written them.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};

/// `text` as a `T` whose fields all have defaults, and the names of the values that this version can't
/// read, such as a choice that only a later version has. An error: it isn't such a file at all.
pub fn read<T: DeserializeOwned>(text: &str) -> serde_json::Result<(T, Vec<String>)> {
    let why = match serde_json::from_str(text) {
        Ok(all) => return Ok((all, Vec::new())),
        Err(e) => e,
    };
    let Ok(Value::Object(all)) = serde_json::from_str(text) else { return Err(why) };
    let alone = |k: &String, v: &Value| T::deserialize(Value::Object(Map::from_iter([(k.clone(), v.clone())]))).is_ok();
    let (known, unknown): (Map<_, _>, Map<_, _>) = all.into_iter().partition(|(k, v)| alone(k, v));
    Ok((T::deserialize(Value::Object(known))?, unknown.into_iter().map(|(k, _)| k).collect()))
}

/// As it stands in a file. (Straight to a value, 0.2 as an f32 would be 0.200000003.)
pub fn value(of: &impl Serialize) -> serde_json::Result<Value> {
    serde_json::from_str(&serde_json::to_string(of)?)
}

/// What this version makes of one entry of a list. None: it can't read it.
pub type Reads = fn(&Value) -> Option<Value>;

pub fn reads<T: Serialize + DeserializeOwned>(entry: &Value) -> Option<Value> {
    value(&T::deserialize(entry).ok()?).ok()
}

/// `now` for the place of `file`, which this version reads as `was`: what wasn't changed since stays
/// as the file has it, also what this version can't read. `lists`: the lists whose entries can hold
/// something new.
pub fn keep(file: &Map<String, Value>, was: &Value, now: Value, lists: &[(&str, Reads)]) -> Value {
    let Value::Object(mut now) = now else { return now };
    for (name, value) in &mut now {
        let (Some(there), Some(was)) = (file.get(name), was.get(name)) else { continue };
        if value == was {
            *value = there.clone();
        } else if let (Some((_, reads)), Value::Array(there), Value::Array(now)) = (lists.iter().find(|l| l.0 == name), there, &mut *value) {
            keep_entries(there, now, *reads);
        } else if value.is_object() {
            // The uploader in use can be another one of the saved ones now.
            let entries = lists.iter().filter_map(|(name, reads)| Some((file.get(*name)?.as_array()?, reads)));
            let picked = entries.flat_map(|(list, reads)| list.iter().filter(|e| reads(e).as_ref() == Some(&*value))).next();
            match picked {
                Some(entry) => *value = entry.clone(),
                None if same(there, value) => add_unknown(there, was, value),
                None => {}
            }
        }
    }
    let mut now = Value::Object(now);
    if let Value::Object(now) = &mut now {
        add_fields(file, was, now);
    }
    now
}

/// The same for a list, which can have been sorted, and had entries added, changed and taken out.
fn keep_entries(file: &[Value], now: &mut Vec<Value>, reads: Reads) {
    let mut known: Vec<(&Value, Value)> = file.iter().filter_map(|f| Some((f, reads(f)?))).collect();
    let mut changed = Vec::new();
    for entry in now.iter_mut() {
        match known.iter().position(|(_, was)| was == entry) {
            Some(at) => *entry = known.remove(at).0.clone(),
            None => changed.push(entry),
        }
    }
    for entry in changed {
        if let Some(at) = known.iter().position(|(file, _)| same(file, entry)) {
            let (file, was) = known.remove(at);
            add_unknown(file, &was, entry);
        }
    }
    for (at, entry) in file.iter().enumerate().filter(|(_, f)| reads(f).is_none()) {
        now.insert(at.min(now.len()), entry.clone());
    }
}

/// `now` is `file` after a change, not something else: a new uploader must not get what belongs to
/// another one, which can be a secret.
fn same(file: &Value, now: &Value) -> bool {
    // (Replay's hotkey comes after its row.)
    let (file, now) = (file.as_array().and_then(|f| f.last()).unwrap_or(file), now.as_array().and_then(|n| n.last()).unwrap_or(now));
    if let Some(address) = now.get("request_url") {
        return file.get("request_url") == Some(address);
    }
    ["name", "action", "key"].into_iter().any(|field| now.get(field).is_some_and(|n| Some(n) == file.get(field) && *n != 0 && n != ""))
}

/// The fields of `file` that this version doesn't know.
fn add_unknown(file: &Value, was: &Value, now: &mut Value) {
    match (file, now) {
        (Value::Object(file), Value::Object(now)) => add_fields(file, was, now),
        (Value::Array(file), Value::Array(now)) if file.len() == now.len() => {
            for (i, now) in now.iter_mut().enumerate() {
                add_unknown(&file[i], &was[i], now);
            }
        }
        _ => {}
    }
}

fn add_fields(file: &Map<String, Value>, was: &Value, now: &mut Map<String, Value>) {
    for (name, value) in file {
        if was.get(name).is_none() && !now.contains_key(name) {
            now.insert(name.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Serialize, serde::Deserialize, Default)]
    #[serde(default)]
    struct Row {
        name: String,
        key: u32,
    }

    fn kept(file: &Value, now: Value) -> Value {
        let mut now = now.as_array().unwrap().clone();
        keep_entries(file.as_array().unwrap(), &mut now, reads::<Row>);
        now.into()
    }

    #[test]
    fn lists_keep_what_is_not_known() {
        let row = |name: &str, key: u32| json!({ "name": name, "key": key });
        let new = |name: &str, key: u32, new: u32| json!({ "name": name, "key": key, "new": new });
        let later = json!({ "name": "c", "key": "later" });
        let file = json!([new("a", 1, 1), later, new("b", 2, 2)]);
        assert_eq!(kept(&file, json!([row("a", 1), row("b", 2)])), file);
        assert_eq!(kept(&file, json!([row("b", 2), row("a", 1)])), json!([new("b", 2, 2), later, new("a", 1, 1)]), "sorted");
        assert_eq!(kept(&file, json!([row("a", 1), row("b", 5)])), json!([new("a", 1, 1), later, new("b", 5, 2)]), "changed");
        assert_eq!(kept(&file, json!([row("b", 2)])), json!([new("b", 2, 2), later]), "taken out");
        assert_eq!(kept(&file, json!([row("a", 1), row("d", 4)])), json!([new("a", 1, 1), later, row("d", 4)]), "another one in its place");
        assert_eq!(kept(&file, json!([])), json!([later]));
    }

    /// An uploader never gets the fields of another one.
    #[test]
    fn what_belongs_to_an_uploader_stays_with_it() {
        let up = |url: &str| json!({ "name": "My uploader", "request_url": url });
        let secret = |url: &str| json!({ "name": "My uploader", "request_url": url, "token": url });
        let file = json!({ "uploader": secret("a"), "saved": [secret("a"), secret("b")] });
        let was = json!({ "uploader": up("a"), "saved": [up("a"), up("b")] });
        let known: Reads = |e| Some(json!({ "name": e["name"], "request_url": e["request_url"] }));
        let with = |now: Value| keep(file.as_object().unwrap(), &was, json!({ "uploader": now, "saved": was["saved"] }), &[("saved", known)])["uploader"].clone();
        assert_eq!(with(up("b")), secret("b"));
        assert_eq!(with(up("c")), up("c"));
        assert_eq!(with(json!({ "name": "new", "request_url": "a" })), json!({ "name": "new", "request_url": "a", "token": "a" }));
    }
}

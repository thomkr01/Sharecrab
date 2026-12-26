//! What Sway tells through its socket: its windows and where they are.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::front;
use crate::{FILLS_SCREEN, Place, Seen};

const NAME: &[u8] = b"i3-ipc";
const RUN: u32 = 0;
const WORKSPACES: u32 = 1;
const OUTPUTS: u32 = 3;
pub const TREE: u32 = 4;
/// Sway answers at once.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

pub fn is_here() -> bool {
    std::env::var_os("SWAYSOCK").is_some_and(|socket| UnixStream::connect(socket).is_ok())
}

pub fn socket() -> Result<UnixStream> {
    let socket = std::env::var_os("SWAYSOCK").context("Sway has no socket")?;
    let sway = UnixStream::connect(socket)?;
    sway.set_read_timeout(Some(LONGEST_WAIT))?;
    Ok(sway)
}

pub fn say(sway: &mut UnixStream, what: u32, with: &str) -> Result<()> {
    let mut question = NAME.to_vec();
    question.extend(u32::try_from(with.len())?.to_ne_bytes());
    question.extend(what.to_ne_bytes());
    question.extend(with.as_bytes());
    Ok(sway.write_all(&question)?)
}

/// The next message, and which kind it is.
pub fn hear(sway: &mut UnixStream) -> Result<(u32, Value)> {
    let mut head = [0; NAME.len() + 8];
    sway.read_exact(&mut head)?;
    ensure!(head.starts_with(NAME), "Sway's answer is not understood");
    let (length, kind) = head[NAME.len()..].split_at(4);
    let mut answer = vec![0; u32::from_ne_bytes(length.try_into()?) as usize];
    sway.read_exact(&mut answer)?;
    let kind = u32::from_ne_bytes(kind.try_into()?);
    Ok((kind, serde_json::from_slice(&answer)?))
}

fn ask(what: u32, with: &str) -> Result<Value> {
    let mut sway = socket()?;
    say(&mut sway, what, with)?;
    Ok(hear(&mut sway)?.1)
}

/// The screen that the person works on.
pub fn screen() -> Result<String> {
    let outputs = ask(OUTPUTS, "")?;
    let focused = list(&outputs).iter().find(|output| is(output, "focused"));
    let name = focused.and_then(|output| output["name"].as_str());
    Ok(name.context("Sway works on no screen")?.to_owned())
}

/// What the bars leave free of that screen.
pub fn free() -> Result<Place> {
    let workspaces = ask(WORKSPACES, "")?;
    let focused = list(&workspaces).iter().find(|one| is(one, "focused"));
    Ok(place(&focused.context("Sway has no workspace")?["rect"]))
}

/// The windows that are shown, the front one first.
pub fn windows() -> Result<Vec<Seen>> {
    Ok(seen(&ask(TREE, "")?))
}

/// Also those on other workspaces and behind other tabs.
pub fn all() -> Result<Vec<Seen>> {
    let mut found = Vec::new();
    look_in(&ask(TREE, "")?, false, true, &mut found);
    found.reverse();
    found.sort_by_key(|(_, window)| !window.front);
    Ok(found.into_iter().map(|(_, window)| window).collect())
}

pub fn raise(id: &str) -> Result<()> {
    // The number goes into a command, so nothing else may.
    let id: u64 = id.parse().context("no window has this number")?;
    let done = ask(RUN, &format!("[con_id={id}] focus"))?;
    ensure!(
        list(&done).iter().all(|done| is(done, "success")),
        "that window is gone"
    );
    Ok(())
}

/// Moves the pointer by nothing.
pub fn nudge() -> Result<()> {
    let done = ask(RUN, "seat - cursor move 0 0")?;
    ensure!(
        list(&done).iter().all(|done| is(done, "success")),
        "Sway moves no pointer"
    );
    Ok(())
}

/// What the compositor's film calls the window with this number, and the place of its inside, which is
/// what the film shows. `None`: this Sway doesn't tell.
pub fn filmed(id: &str) -> Result<Option<(String, Place)>> {
    let tree = ask(TREE, "")?;
    let window = find(&tree, id).context(GONE)?;
    let name = window["foreign_toplevel_identifier"].as_str();
    Ok(name.map(|name| (name.to_owned(), inner_place(window))))
}

/// The place of the inside of the window with this number.
pub fn inner(id: &str) -> Result<Place> {
    let tree = ask(TREE, "")?;
    Ok(inner_place(find(&tree, id).context(GONE)?))
}

const GONE: &str = "this window is gone";

fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
    if node["id"].to_string() == id {
        return Some(node);
    }
    let parts = ["nodes", "floating_nodes"];
    parts
        .iter()
        .flat_map(|part| list(&node[*part]))
        .find_map(|node| find(node, id))
}

/// The place of a window without what Sway draws around it.
pub fn inner_place(window: &Value) -> Place {
    // It counts from the corner of the outer one.
    let (outside, inside) = (place(&window["rect"]), place(&window["window_rect"]));
    Place {
        x: outside.x + inside.x,
        y: outside.y + inside.y,
        ..inside
    }
}

fn seen(tree: &Value) -> Vec<Seen> {
    let mut found = Vec::new();
    look_in(tree, false, false, &mut found);
    // The tree has them from the back to the front.
    found.reverse();
    // A window that fills its screen lies over all others there.
    found.sort_by_key(|(over, _)| std::cmp::Reverse(*over));
    found.into_iter().map(|(_, window)| window).collect()
}

/// Goes through a part of the tree. `over`: it lies in a part that fills its screen. `hidden`: windows
/// that are not shown count too.
fn look_in(node: &Value, over: bool, hidden: bool, found: &mut Vec<(bool, Seen)>) {
    let over = over || node["type"] != "workspace" && node["fullscreen_mode"].as_u64() > Some(0);
    if node["pid"].is_u64() && (hidden || is(node, "visible")) {
        found.push((over, window(node)));
    }
    // What floats lies over what doesn't.
    for part in ["nodes", "floating_nodes"] {
        list(&node[part])
            .iter()
            .for_each(|node| look_in(node, over, hidden, found));
    }
}

fn window(node: &Value) -> Seen {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let process = node["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
    // Programs for X11 have a class instead.
    let kind = match node["app_id"].as_str() {
        Some(kind) => kind.to_owned(),
        None => text(&node["window_properties"]["class"]),
    };
    let inside = self::place(&node["window_rect"]);
    let states = [
        (node["type"] == "floating_con", "floating"),
        (node["fullscreen_mode"].as_u64() > Some(0), FILLS_SCREEN),
        (is(node, "sticky"), "on every workspace"),
        (is(node, "urgent"), "asks for attention"),
        (node["shell"] == "xwayland", "made for X11"),
    ];
    Seen {
        id: node["id"].to_string(),
        program: process
            .and_then(front::program_of)
            .unwrap_or_else(|| front::short(&kind).to_owned()),
        title: text(&node["name"]),
        kind,
        process,
        place: outer_place(node),
        inside: Some((inside.width, inside.height)),
        front: is(node, "focused"),
        states: Seen::those(&states),
        owner: None,
        parts: None,
    }
}

/// Where a window is, with its title bar.
pub fn outer_place(node: &Value) -> Place {
    let place = place(&node["rect"]);
    // The title bar isn't in it. A row of tabs belongs to several windows, and it is left out.
    let bar = node["deco_rect"]["height"].as_i64().unwrap_or_default();
    let bar = if node["border"] == "normal" {
        bar as i32
    } else {
        0
    };
    Place {
        y: place.y - bar,
        height: place.height + bar as u32,
        ..place
    }
}

pub fn place(rect: &Value) -> Place {
    let number = |name: &str| rect[name].as_i64().unwrap_or_default() as i32;
    Place {
        x: number("x"),
        y: number("y"),
        width: number("width").max(0) as u32,
        height: number("height").max(0) as u32,
    }
}

pub fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn is(node: &Value, what: &str) -> bool {
    node[what] == true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn leaf(id: u32, more: Value) -> Value {
        let rect = json!({"x": 10, "y": 30, "width": 200, "height": 100});
        let mut node = json!({"id": id, "pid": u32::MAX, "app_id": "org.a.Pad", "name": "text", "visible": true, "focused": false, "type": "con", "border": "pixel", "rect": rect, "nodes": [], "floating_nodes": []});
        node.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        node
    }

    #[test]
    fn the_windows_come_front_first() {
        let tree = json!({"type": "root", "nodes": [{"type": "output", "nodes": [{
            "type": "workspace",
            "fullscreen_mode": 1,
            "nodes": [
                leaf(1, json!({"fullscreen_mode": 1})),
                leaf(2, json!({"visible": false})),
                leaf(3, json!({"border": "normal", "deco_rect": {"height": 20}})),
            ],
            "floating_nodes": [leaf(4, json!({"focused": true}))],
        }]}]});
        let seen = seen(&tree);
        let ids: Vec<_> = seen.iter().map(|window| window.id.as_str()).collect();
        assert_eq!(ids, ["1", "4", "3"]);
        assert!(seen[1].front && !seen[2].front);
        assert_eq!(seen[1].program, "Pad");
        // With its title bar.
        let place = Place {
            x: 10,
            y: 10,
            width: 200,
            height: 120,
        };
        assert_eq!(seen[2].place, place);
    }
}

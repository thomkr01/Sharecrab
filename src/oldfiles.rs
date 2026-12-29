//! What older versions saved is read as they saved it. `tests/old/<version>/` holds files as that
//! version wrote them, with made-up content. A value that isn't read as it was fails a test here.
//!
//! A new version adds its own files: see `write_a_sample`.

use crate::history::{self, Item};
use crate::settings::{self, Settings};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Settings that today's version no longer has. A name goes in here only when the version has
/// dropped what it was for: a renamed one has to be read under its old name.
const GONE: &[&str] = &[
    // How ffmpeg recorded, until 0.4.7.
    "gif_stats_mode",
    "gif_bayer_scale",
    "record_crf",
    "record_preset",
    "record_use_bitrate",
    "record_bitrate_kbps",
    "recorder_native",
    // The size of the pictures on the captures page, until 0.3.0.
    "captures_size",
    // Whether an uploader was in use, until 0.4.6: `service` says it.
    "uploader.enabled",
    "custom_uploaders.enabled",
];

fn old_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("old")
}

/// The versions there are files of, oldest first.
fn versions() -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(old_folder()).expect("tests/old").map(Result::unwrap).filter(|e| e.path().is_dir()).map(|e| e.file_name().into_string().unwrap()).collect();
    all.sort_by_key(|v| v.split(['.', '-']).map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>());
    for needed in ["0.1-beta1", "0.2.4", "0.3.4", "0.4.0", "0.4.4", "0.4.8", "0.5.0"] {
        assert!(all.iter().any(|v| v == needed), "the files of {needed} are gone");
    }
    all
}

fn file(version: &str, name: &str) -> Option<String> {
    match std::fs::read_to_string(old_folder().join(version).join(name)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{version}/{name}: {e}"),
    }
}

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// As today's version would write it.
fn written(of: &impl serde::Serialize) -> Value {
    crate::newer::value(of).unwrap()
}

/// Where `new` doesn't hold what `old` holds. What `new` has besides doesn't count.
fn lost(old: &Value, new: &Value, at: &str, gone: &[&str], out: &mut Vec<String>) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for (name, old) in old {
                let at = if at.is_empty() { name.clone() } else { format!("{at}.{name}") };
                match new.get(name) {
                    Some(new) => lost(old, new, &at, gone, out),
                    None if gone.contains(&at.as_str()) => {}
                    None => out.push(format!("{at}: {old} is gone")),
                }
            }
        }
        (Value::Array(old), Value::Array(new)) if old.len() == new.len() => old.iter().zip(new).for_each(|(old, new)| lost(old, new, at, gone, out)),
        _ if old == new => {}
        _ => out.push(format!("{at}: {old} became {new}")),
    }
}

fn assert_kept(old: &Value, new: &Value, gone: &[&str], what: &str) {
    let mut out = Vec::new();
    lost(old, new, "", gone, &mut out);
    assert!(out.is_empty(), "{what}:\n{}", out.join("\n"));
}

/// A settings file with replay's action back in its lists, as it is in the program. (In the file it
/// stands apart, so that a version from before replay can read the rest.)
fn as_in_the_program(mut file: Value) -> Value {
    for (apart, list) in [("replay_rows", "hotkeys"), ("replay_buttons", "toolbar_actions")] {
        let Some(rows) = file.get_mut(apart).map(Value::take) else { continue };
        file[apart] = json!([]);
        for row in rows.as_array().unwrap() {
            let (at, entry) = match row.as_u64() {
                Some(at) => (at, json!("SaveReplay")),
                None => (row[0].as_u64().unwrap(), row[1].clone()),
            };
            file[list].as_array_mut().unwrap().insert(at as usize, entry);
        }
    }
    file
}

/// Each value of a settings file is the one that was read from it.
fn assert_read(file: Value, read: &Value, what: &str) {
    let mut gone = GONE.to_vec();
    gone.extend(["from_tomorrow", "uploader.from_tomorrow", "hotkeys.from_tomorrow", "actions.from_tomorrow", "custom_uploaders.from_tomorrow"]);
    assert_kept(&as_in_the_program(file), read, &gone, what);
}

/// The lines of a history file as they count: the last one of an item, in the place of its first.
fn lines(text: &str) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    for line in text.lines().map(value) {
        match all.iter_mut().find(|l| l["id"] == line["id"]) {
            Some(there) => *there = line,
            None => all.push(line),
        }
    }
    all
}

fn assert_history(old: &str, items: &[Item], what: &str) {
    let lines = lines(old);
    assert_eq!(items.len(), lines.len(), "{what}: the number of items");
    for (line, item) in lines.iter().zip(items) {
        assert_kept(line, &written(item), &[], what);
    }
}

#[test]
fn settings_of_older_versions_are_read() {
    for version in versions() {
        let text = file(&version, "settings.json").expect("settings.json");
        let read = Settings::parse(&text).unwrap_or_else(|e| panic!("{version}: {e}"));
        assert_read(value(&text), &written(&read), &version);
        let again = Settings::parse(&serde_json::to_string_pretty(&read).unwrap()).unwrap();
        assert_eq!(again, read, "{version}: saved and read again");
    }
}

#[test]
fn history_of_older_versions_is_read() {
    for version in versions() {
        let text = file(&version, "history.jsonl").expect("history.jsonl");
        let items = history::parse(&text);
        assert_history(&text, &items, &version);
        assert!(items.iter().all(|i| i.more.is_empty()), "{version}: a field that isn't read any more");
        let again: String = items.iter().map(|i| serde_json::to_string(i).unwrap() + "\n").collect();
        assert_history(&text, &history::parse(&again), &format!("{version}, saved and read again"));
    }
}

#[test]
fn backups_of_older_versions_are_read() {
    use std::io::Write;
    for version in versions() {
        // Every version so far puts the two files into the zip as they are.
        let (settings, history) = (file(&version, "settings.json").unwrap(), file(&version, "history.jsonl").unwrap());
        let zipped = std::env::temp_dir().join(format!("sharecrab-old-backup-{:x}.zip", crate::naming::random_u64()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zipped).unwrap());
        for (name, text) in [("settings.json", &settings), ("history.jsonl", &history)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let restored = crate::backup::read(&zipped);
        let _ = std::fs::remove_file(&zipped);
        let restored = restored.unwrap().expect("a Sharecrab backup");
        assert_read(value(&settings), &written(&Settings::parse(&restored.settings.unwrap()).unwrap()), &version);
        assert_history(&history, &restored.history, &version);
    }
}

#[test]
fn themes_and_glasses_of_older_versions_are_read() {
    let theme = |file: &Value, what: &str| {
        let mut more = file.clone();
        more["from_tomorrow"] = json!(1);
        more["dark"]["from_tomorrow"] = json!(1);
        for read in [file, &more] {
            let theme = crate::icons::Theme::parse(read, true).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_kept(file, &theme.to_file(&theme.name), &[], what);
        }
    };
    let glass = |file: &Value, what: &str| {
        let mut more = file.clone();
        more["from_tomorrow"] = json!(1);
        more["glass"]["from_tomorrow"] = json!(1);
        for read in [file, &more] {
            let glass = crate::glass::Glass::of_file(read).unwrap_or_else(|| panic!("{what}: no glass"));
            assert_kept(file, &glass.to_file(file["name"].as_str().unwrap()), &[], what);
        }
    };
    let (mut themes, mut glasses) = (0, 0);
    for version in versions() {
        let settings = Settings::parse(&file(&version, "settings.json").unwrap()).unwrap();
        // The files that were saved on their own, and those that the settings hold.
        for text in file(&version, "theme.json").iter().chain([&settings.custom_theme]).chain(&settings.saved_themes).filter(|t| !t.is_empty()) {
            theme(&value(text), &format!("a theme of {version}"));
            themes += 1;
        }
        for text in file(&version, "glass.json").iter().chain([&settings.own_glass]).chain(&settings.saved_glasses).filter(|t| !t.is_empty()) {
            glass(&value(text), &format!("a glass of {version}"));
            glasses += 1;
        }
    }
    assert!(themes >= 10 && glasses >= 3, "{themes} themes, {glasses} glasses");
}

/// A field that this version doesn't know, in each kind of place.
fn with_unknown(settings: &str, history: &str) -> (Value, String) {
    let mut settings = value(settings);
    let new = json!({ "many": [1, 2] });
    settings["from_tomorrow"] = new.clone();
    settings["uploader"]["from_tomorrow"] = new.clone();
    for list in ["hotkeys", "actions", "custom_uploaders"] {
        settings[list][0]["from_tomorrow"] = new.clone();
    }
    let history = history.lines().map(|line| {
        let mut line = value(line);
        line["from_tomorrow"] = new.clone();
        line.to_string() + "\n"
    });
    (settings, history.collect())
}

#[test]
fn unknown_fields_change_nothing_else() {
    for version in versions() {
        let (settings, history) = (file(&version, "settings.json").unwrap(), file(&version, "history.jsonl").unwrap());
        let (more_settings, more_history) = with_unknown(&settings, &history);
        assert_eq!(Settings::parse(&more_settings.to_string()).unwrap(), Settings::parse(&settings).unwrap(), "{version}");
        assert_history(&more_history, &history::parse(&more_history), &version);
    }
}

/// The folder that stands for the person's own, in a test run that has one.
const OWN: &str = "SHARECRAB_OLD_FILES";

/// Run `test` (its whole name, with its modules) again, as a program of its own whose settings and history are in a
/// folder of the test.
/// Some(that folder) in that program; None here, after it has passed.
pub fn in_a_folder_of_its_own(test: &str) -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os(OWN) {
        return Some(folder.into());
    }
    let folder = std::env::temp_dir().join(format!("sharecrab-old-files-{:x}", crate::naming::random_u64()));
    std::fs::create_dir_all(folder.join("Documents")).unwrap();
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    crate::convert::hidden(&mut again).args([test, "--exact", "--include-ignored", "--nocapture"]);
    // (The temporary folder too: an older Sharecrab's settings in it would be taken over.)
    again.env(OWN, &folder);
    for name in ["HOME", "USERPROFILE", "TEMP", "TMP", "TMPDIR"] {
        again.env(name, &folder);
    }
    for name in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
        again.env_remove(name);
    }
    let done = again.output().unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let said = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success() && said.contains("1 passed"), "{said}");
    print!("{said}");
    None
}

/// The data folder of this run, which has to be the test's: what is written there is written over.
fn own_data(folder: &Path) -> PathBuf {
    let data = settings::data_dir();
    assert!(data.starts_with(folder), "{} isn't the test's folder", data.display());
    std::fs::create_dir_all(&data).unwrap();
    data
}

/// An update: the files of an older version are in place, and this one starts, saves and starts again.
#[test]
fn an_update_keeps_what_older_versions_saved() {
    let Some(folder) = in_a_folder_of_its_own("oldfiles::an_update_keeps_what_older_versions_saved") else { return };
    let data = own_data(&folder);
    for version in versions() {
        let (settings, history) = (file(&version, "settings.json").unwrap(), file(&version, "history.jsonl").unwrap());
        let (mut old, history) = with_unknown(&settings, &history);
        std::fs::write(Settings::path(), serde_json::to_string_pretty(&old).unwrap()).unwrap();
        std::fs::write(history::path(), &history).unwrap();

        let mut s = Settings::load();
        assert_history(&history, &history::load(), &version);
        s.jpeg_quality = 61;
        s.save();
        // (A change, so that the whole file is written anew.)
        history::change(|all| all[0].source = "Made-up change".into());

        // Changes that are made once, to files from before them.
        old["jpeg_quality"] = 61.into();
        let before = |mark: &str| old.get(mark).is_none();
        let (gradients, exact_copy, text_hotkey) = (before("gradients_off_applied"), before("exact_copy_default_off"), before("text_hotkey_added"));
        let no_silent_install_yet = before("auto_install_update");
        if gradients {
            old["gradients"] = false.into();
        }
        if exact_copy {
            old["exact_copy"] = false.into();
        }
        // A version from before "Install silently" could have the download off: silent install
        // came on by default, and it downloads.
        if no_silent_install_yet && old["auto_download_update"] == false && s.auto_download_update {
            old["auto_download_update"] = true.into();
        }
        // The hotkey for reading text is added when no other program has its keys.
        let rows_before = old["hotkeys"].as_array().unwrap().len();
        let added = |new: &mut Value| {
            let rows = new["hotkeys"].as_array_mut().unwrap();
            if text_hotkey && rows.len() > rows_before && rows.last().unwrap()["action"] == "Ocr" {
                rows.pop();
            }
        };
        // What the program holds, and what it wrote.
        let mut held = written(&s);
        added(&mut held);
        assert_read(old.clone(), &held, &format!("{version}, after the update"));
        let mut new = value(&std::fs::read_to_string(Settings::path()).unwrap());
        added(&mut new);
        assert_kept(&old, &new, &[], &format!("{version}, saved by this version"));
        let again = Settings::load();
        assert_eq!(again, s, "{version}: the next start");

        let saved = std::fs::read_to_string(history::path()).unwrap();
        let mut changed = lines(&history);
        changed[0]["source"] = "Made-up change".into();
        let changed: String = changed.iter().map(|l| l.to_string() + "\n").collect();
        assert_history(&changed, &history::parse(&saved), &format!("{version}, saved by this version"));
        std::fs::remove_dir_all(data.join("Backup")).unwrap_or_default();
    }
}

/// Writes the files of this version: run it when a version is released, and commit them.
/// `SHARECRAB_SAMPLE=0.6.0 cargo test write_a_sample -- --ignored --nocapture`
#[test]
#[ignore = "writes tests/old/<SHARECRAB_SAMPLE>"]
fn write_a_sample() {
    let Ok(version) = std::env::var("SHARECRAB_SAMPLE") else { return };
    let Some(folder) = in_a_folder_of_its_own("oldfiles::write_a_sample") else { return };
    own_data(&folder);
    let newest = versions().pop().unwrap();

    // The newest files, with a value of its own for each setting that is new since then.
    let mut settings = value(&file(&newest, "settings.json").unwrap());
    let defaults = written(&Settings::default());
    let map: &mut Map<String, Value> = settings.as_object_mut().unwrap();
    map.retain(|name, _| defaults.get(name).is_some());
    for (name, default) in defaults.as_object().unwrap() {
        if !map.contains_key(name) {
            let new = match default {
                Value::Bool(b) => json!(!b),
                Value::Number(n) if n.is_u64() => json!(n.as_u64().unwrap() + 1),
                Value::String(_) => json!(format!("made-up {name}")),
                other => {
                    println!("{name} is new and kept its default, {other}: give it another value in the file");
                    other.clone()
                }
            };
            map.insert(name.clone(), new);
        }
    }
    std::fs::write(Settings::path(), settings.to_string()).unwrap();
    let s = Settings::load();
    assert_ne!(s, Settings::default(), "the newest settings couldn't be read");
    s.save();
    for item in history::parse(&file(&newest, "history.jsonl").unwrap()) {
        assert!(history::append(&item));
    }

    let to = old_folder().join(&version);
    std::fs::create_dir_all(&to).unwrap();
    for path in [Settings::path(), history::path()] {
        std::fs::copy(&path, to.join(path.file_name().unwrap())).unwrap();
    }
    if let Some(text) = file(&newest, "theme.json") {
        let theme = crate::icons::Theme::parse(&value(&text), true).unwrap();
        std::fs::write(to.join("theme.json"), serde_json::to_string_pretty(&theme.to_file(&theme.name)).unwrap()).unwrap();
    }
    if let Some(text) = file(&newest, "glass.json") {
        let file = value(&text);
        let glass = crate::glass::Glass::of_file(&file).unwrap();
        std::fs::write(to.join("glass.json"), serde_json::to_string_pretty(&glass.to_file(file["name"].as_str().unwrap())).unwrap()).unwrap();
    }
}

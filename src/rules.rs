//! Rules for the code itself, as tests. Each counts something that makes a change harder. A number
//! here only goes down: more of it fails, and so does a number that is far above what is there now.

mod calls;
pub(crate) mod source;

use crate::sys::parity::{every_source, every_source_and_crate};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most lines of a file, without its tests and comments.
const LONG: usize = 800;

/// The files that are longer, and the most each can have. Move a part into a file of its own first.
const LONGER: &[(&str, usize)] = &[
    ("compare.rs", 1750),
    ("crates/system/src/linux/film/cast.rs", 850),
    ("editor.rs", 1990),
    ("icons.rs", 3410),
    ("mf/windows.rs", 2115),
    ("oddvideos.rs", 1100),
    ("rec_native.rs", 1745),
    ("settings.rs", 900),
    ("sharex_import.rs", 1150),
    ("stats.rs", 1100),
    ("sys/linux/native.rs", 950),
    ("sys/windows/install.rs", 1600),
    ("sys/windows/native.rs", 2865),
    ("tasks.rs", 1000),
];

/// How many modules can each reach all others of them: none of these can be used or changed by itself.
/// Let a module ask for what it needs as a value, or move what two of them share into a third.
const IN_THE_RING: usize = 23;

/// Numbers and colours typed where style.rs has a name, or should get one. `PLACES`: how far a part is from
/// an edge, which is wrong as soon as another part grows. Take equal gaps from one value, and work the rest out.
const TYPED_SPACES: usize = 120;
const TYPED_PLACES: usize = 17;
const TYPED_COLOURS: usize = 63;

/// Fixed waits in tests (`sleep`).
const WAITS_IN_TESTS: usize = 102;

/// `now` against the number in this file. `slack`: how far below it can be, as several changes meet.
fn only_down(what: &str, now: usize, most: usize, slack: usize) -> Option<String> {
    if now > most {
        return Some(format!("{what}: {now} now, and {most} is the most"));
    }
    (now + slack < most).then(|| format!("{what}: only {now} now. Lower the number in rules.rs from {most}, so that it stays"))
}

#[test]
fn files_stay_short() {
    let mut wrong = Vec::new();
    let sizes: BTreeMap<String, usize> = every_source_and_crate().into_iter().map(|(name, text)| (name, text.lines().filter(|l| !l.trim().is_empty()).count())).collect();
    for (name, now) in &sizes {
        match LONGER.iter().find(|(known, _)| known == name) {
            Some((_, most)) => wrong.extend(only_down(name, *now, *most, 100)),
            None if *now > LONG => wrong.push(format!("{name}: {now} lines, and {LONG} is the most")),
            None => {}
        }
    }
    wrong.extend(LONGER.iter().filter(|(known, _)| !sizes.contains_key(*known)).map(|(known, _)| format!("{known} is gone: take it off the list")));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn looks_have_names() {
    let (mut corners, mut spaces, mut places, mut colours) = (Vec::new(), 0, 0, 0);
    // (style.rs has the names, a theme is colours, and pictures for tests are drawn by hand.)
    for (name, text) in every_source_and_crate().into_iter().filter(|(name, _)| !["style.rs", "testimage.rs", "compare.rs"].contains(&name.as_str())) {
        corners.extend(typed(&text, CORNERS).into_iter().map(|n| format!("{name}: {n}")));
        spaces += typed(&text, SPACES).len();
        places += typed(&text, PLACES).len();
        colours += typed_colours(&text);
    }
    assert!(corners.is_empty(), "corners without a name from style.rs: {corners:#?}");
    let wrong: Vec<_> = [only_down("spaces", spaces, TYPED_SPACES, 10), only_down("places", places, TYPED_PLACES, 5), only_down("colours", colours, TYPED_COLOURS, 10)].into_iter().flatten().collect();
    assert!(wrong.is_empty(), "use a name from style.rs, or work it out: {wrong:#?}");
}

const CORNERS: &[&str] = &["rounded", "rounded_t", "rounded_b", "rounded_l", "rounded_r", "rounded_tl", "rounded_tr", "rounded_bl", "rounded_br"];
const SPACES: &[&str] = &["gap", "gap_x", "gap_y", "p", "px", "py", "pt", "pb", "pl", "pr", "m", "mt", "mb", "ml", "mr", "mx", "my"];
const PLACES: &[&str] = &["top", "bottom", "left", "right", "inset"];

/// The numbers in `.name(px(8.0))`, for these names.
fn typed(text: &str, names: &[&str]) -> Vec<String> {
    let text: String = text.split_whitespace().collect();
    let number = |call: &str| {
        let (name, size) = call.split_once("(px(").or_else(|| call.split_once("(gpui::px("))?;
        let first = size.trim_start_matches('-').chars().next()?;
        // (Nothing at all is no size.)
        (names.contains(&name) && first.is_ascii_digit() && !size.starts_with("0.0)")).then(|| call.chars().take(30).collect())
    };
    text.match_indices('.').filter_map(|(at, _)| number(&text[at + 1..])).collect()
}

/// `rgb(0x..)`, `rgba(0x..)`, `from_rgb(255, ..)`, `from_gray(30)` and `from_black_alpha(90)`.
fn typed_colours(text: &str) -> usize {
    let text: String = text.split_whitespace().collect();
    ["rgb(", "rgba(", "from_gray(", "from_black_alpha(", "from_white_alpha("].iter().flat_map(|made| text.split(made).skip(1)).filter(|after| after.starts_with(|c: char| c.is_ascii_digit())).count()
}

#[test]
fn a_typed_look_is_found_however_it_is_written() {
    for code in [".mt(px(8.0))", ".mt(\n    px(8.0),\n)", ".mt(px(8.))", ".mt(px(8.0 * u))", ".mt(gpui::px(8.0))", ".mt(px(-8.0))", ".mt(px(0.5))", "a.b(c).mt( px( 8.0 ) )"] {
        assert_eq!(typed(code, SPACES).len(), 1, "not found: {code}");
        assert_eq!(typed(&code.replace("mt", "top"), PLACES).len(), 1, "not found as a place: {code}");
    }
    assert!(typed(".mt(px(SPACE_M)).pt(px(0.0)).left(px(x - side / 2.0)).w(px(8.0))", &[SPACES, PLACES].concat()).is_empty());
    for code in [" rgb(0x112233)", "gpui::rgba(0x11223344)", "Color32::from_rgb(0x11, 0, 0)", "from_rgb(\n    17, 0, 0)", "Color32::from_gray(30)", "from_black_alpha(\n    90)"] {
        assert_eq!(typed_colours(code), 1, "not found: {code}");
    }
    assert_eq!(typed_colours("from_rgb(c.r(), c.g(), c.b())"), 0);
}

/// `every!` makes the list of all with the enum. One that is typed can lack the newest.
#[test]
fn lists_of_all_are_made() {
    // (The kinds of file: some are only on one system.)
    let made = ["every.rs", "toolpage/table.rs", "convert.rs", "rules.rs"];
    let is_typed = |text: &str| text.split_whitespace().collect::<String>().split("constALL:").skip(1).any(|list| list.starts_with(['[', '&']) && !list.starts_with("&str"));
    let typed: Vec<_> = every_source_and_crate().into_iter().filter(|(name, text)| !made.contains(&name.as_str()) && is_typed(text)).map(|(name, _)| name).collect();
    assert!(typed.is_empty(), "use every::every! for the list of all: {typed:?}");
    for code in ["pub const ALL: [Kind; 2] = [Kind::A, Kind::B];", "const ALL: &[Kind] = &[Kind::A];", "const ALL : &'static [Kind] =", "const\n    ALL: [Kind; 1]"] {
        assert!(is_typed(code), "not found: {code}");
    }
    assert!(!is_typed("const ALL: &str = \"all\";"));
}

#[test]
fn the_ring_gets_smaller() {
    let uses = uses();
    let reach = |from: &str| {
        let (mut seen, mut next) = (BTreeSet::new(), vec![from.to_string()]);
        while let Some(m) = next.pop() {
            next.extend(uses[&m].iter().filter(|other| seen.insert(other.to_string())).cloned());
        }
        seen
    };
    let reached: BTreeMap<_, _> = uses.keys().map(|m| (m, reach(m))).collect();
    let ring = |m: &str| reached[&m.to_string()].iter().filter(|o| reached[*o].contains(m)).cloned().collect::<BTreeSet<_>>();
    let largest = uses.keys().map(|m| ring(m)).max_by_key(BTreeSet::len).unwrap_or_default();
    let wrong = only_down("modules that depend on each other in a ring", largest.len(), IN_THE_RING, 0);
    assert!(wrong.is_none(), "{wrong:?}\nof {} modules: {largest:?}", uses.len());
}

/// What the system gives stays below all others: it can be used from everywhere.
#[test]
fn the_low_part_knows_no_other() {
    assert!(uses()["os"].is_empty(), "src/os uses these: {:?}. Give it a value, or move the function to src/sys.", uses()["os"]);
}

/// The modules right under src, each with those it names. What main.rs takes out of `sys` counts as `sys`, and
/// what it has only for tests doesn't count.
fn uses() -> BTreeMap<String, BTreeSet<String>> {
    let module = |file: &str| file.split('/').next().unwrap_or(file).trim_end_matches(".rs").to_string();
    let all = every_source();
    let of_tests: BTreeSet<String> = all.iter().flat_map(|(file, text)| {
        let folder = file.trim_end_matches("main.rs").trim_end_matches("/mod.rs").trim_end_matches(".rs");
        // (Another attribute can stand between the two.)
        let names = text.split("#[cfg(test)]").skip(1).filter_map(|m| m.lines().take(3).find_map(|l| l.trim_start_matches("pub(crate) ").strip_prefix("mod "))?.strip_suffix(';'));
        names.map(|name| format!("{folder}/{name}.rs").trim_start_matches('/').to_string()).collect::<Vec<_>>()
    }).collect();
    let sources: Vec<_> = all.into_iter().filter(|(name, _)| name != "main.rs" && !of_tests.contains(name)).collect();
    let known: BTreeSet<String> = sources.iter().map(|(name, _)| module(name)).collect();
    let of_sys: BTreeSet<String> = sources.iter().filter_map(|(name, _)| name.strip_prefix("sys/")?.split_once('/').map(|(_, file)| module(file))).collect();
    // The other short names that main.rs gives: `use editor::photo_edit;` makes `crate::photo_edit`.
    let short: BTreeMap<&str, &str> = include_str!("main.rs").lines().filter_map(|l| l.strip_prefix("use ")?.strip_suffix(';')?.split_once("::")).map(|(from, name)| (name, from)).collect();
    let mut uses: BTreeMap<String, BTreeSet<String>> = known.iter().map(|m| (m.clone(), BTreeSet::new())).collect();
    for (name, text) in &sources {
        let own = module(name);
        for word in after_crate(text) {
            let word = short.get(word.as_str()).filter(|from| known.contains(**from) || of_sys.contains(**from)).map_or(word, |from| from.to_string());
            let to = if known.contains(&word) { word } else if of_sys.contains(&word) { "sys".into() } else { continue };
            if to != own {
                uses.get_mut(&own).unwrap().insert(to);
            }
        }
    }
    uses
}

/// The first names after `crate::`, as in `crate::one::..` or `crate::{one::.., two}`.
fn after_crate(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for after in text.split("crate").skip(1).filter_map(|after| after.trim_start().strip_prefix("::")) {
        let after = after.trim_start();
        let inside = after.strip_prefix('{').map_or(after, |list| list.split(';').next().unwrap_or(list));
        let parts: Vec<&str> = if inside.len() < after.len() { inside.split([',', '{', '}']).collect() } else { vec![inside] };
        words.extend(parts.iter().map(|part| part.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>()));
    }
    words
}

#[test]
fn what_a_module_uses_is_found_however_it_is_written() {
    for code in ["crate::one::a();", "use crate::one;", "use crate::{one::a, two};", "use crate::{\n    two,\n    one::{a, b},\n};", "crate::\n    one::a();", "crate\n    ::one::a();", "use crate::one as other;", "use crate::{two::{self, b}, one};"] {
        assert!(after_crate(code).contains(&"one".to_string()), "not found: {code}");
    }
}

/// Text files are read as UTF-8. Read as something else and saved again, "…" becomes three wrong letters.
#[test]
fn text_files_are_whole() {
    let broken = |text: &str| -> Option<String> {
        let letters: Vec<char> = text.chars().collect();
        // What the first bytes of a letter in UTF-8 look like in the old encoding of Windows, with a second one after it.
        let second = |c: char| matches!(c, '\u{80}'..='\u{BF}') || "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".contains(c);
        let at = letters.windows(2).position(|w| w[0] == '\u{FFFD}' || (matches!(w[0], '\u{C2}' | '\u{C3}' | '\u{E2}' | '\u{F0}') && second(w[1])))?;
        Some(letters[at.saturating_sub(20)..(at + 20).min(letters.len())].iter().collect())
    };
    let mut wrong = Vec::new();
    for (name, bytes) in every_file() {
        match String::from_utf8(bytes) {
            Err(_) => wrong.extend(is_text(&name).then(|| format!("{name} is not UTF-8"))),
            Ok(text) if text.starts_with('\u{FEFF}') => wrong.push(format!("{name} begins with a mark for the encoding: some programs read it as text")),
            Ok(text) => wrong.extend(broken(&text).map(|part| format!("{name}: {part:?}"))),
        }
    }
    assert!(wrong.is_empty(), "read and written with another encoding than UTF-8 (a script has to name it): {wrong:#?}");
    for text in ["wait \u{2026}", "a \u{B7} b", "caf\u{E9}", "\u{1F600}"] {
        // (As an old program reads the bytes. `€` and `Ÿ` stand where Latin 1 has none.)
        let seen: String = text.bytes().map(|b| match b { 0x80 => '€', 0x9F => 'Ÿ', b => char::from(b) }).collect();
        assert!(broken(&seen).is_some() && broken(text).is_none(), "{seen:?}");
    }
}

/// With the line ends of Windows, bash and Docker stop at these.
#[test]
fn files_of_linux_keep_their_line_ends() {
    let rules = std::fs::read_to_string(repo().join(".gitattributes")).unwrap();
    let rules: Vec<&str> = rules.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.strip_suffix(" text eol=lf")).collect();
    let kept = |file: &str| rules.iter().any(|rule| rule.strip_prefix('*').map_or(file == *rule, |end| file.ends_with(end)));
    let (mut looked, mut wrong) = (0, Vec::new());
    for (name, bytes) in every_file().into_iter().filter(|(name, _)| name.starts_with("tools/linux/") || name.ends_with(".sh")) {
        looked += 1;
        if !kept(&name) || bytes.contains(&b'\r') {
            wrong.push(name);
        }
    }
    assert!(looked > 5, "only {looked} files were found");
    assert!(wrong.is_empty(), "each needs a line in .gitattributes, `<file> text eol=lf`. Is it there? Then delete the file and take it again with `git checkout -- <file>`: {wrong:?}");
}

/// A picture can say with which program, where and when it was made.
#[test]
fn pictures_carry_only_the_picture() {
    // The parts of a file that are the picture itself, and its colours.
    const PNG: [&str; 15] = ["IHDR", "PLTE", "tRNS", "IDAT", "IEND", "sRGB", "gAMA", "cHRM", "iCCP", "pHYs", "bKGD", "sBIT", "acTL", "fcTL", "fdAT"];
    const WEBP: [&str; 7] = ["VP8 ", "VP8L", "VP8X", "ALPH", "ANIM", "ANMF", "ICCP"];
    let extra = |bytes: &[u8]| -> Vec<String> {
        let (png, webp) = (bytes.starts_with(b"\x89PNG"), bytes.starts_with(b"RIFF"));
        let mut rest = bytes.get(if png { 8 } else { 12 }..).unwrap_or_default();
        let mut found = Vec::new();
        while let (true, Some((head, after))) = (png || webp, rest.split_at_checked(8)) {
            let (size, name) = if png { (&head[..4], &head[4..]) } else { (&head[4..], &head[..4]) };
            let size = size.try_into().map(if png { u32::from_be_bytes } else { u32::from_le_bytes }).unwrap() as usize;
            let name = String::from_utf8_lossy(name).to_string();
            if !(if png { &PNG[..] } else { &WEBP[..] }).contains(&name.as_str()) {
                found.push(name);
            }
            rest = after.get(if png { size + 4 } else { size + size % 2 }..).unwrap_or_default();
        }
        found
    };
    let (mut looked, mut wrong) = (0, Vec::new());
    for (name, bytes) in every_file() {
        match name.rsplit('.').next().unwrap_or_default() {
            "png" | "webp" => {
                looked += 1;
                wrong.extend(extra(&bytes).into_iter().map(|part| format!("{name}: {part}")));
            }
            "svg" => {
                looked += 1;
                let text = String::from_utf8_lossy(&bytes);
                wrong.extend(["<metadata", "inkscape:", "sodipodi:", "generator", "Generator"].iter().filter(|of| text.contains(**of)).map(|of| format!("{name}: {of}")));
            }
            "jpg" | "jpeg" | "gif" => wrong.push(format!("{name}: save it as PNG, WebP or SVG, which this test can read")),
            _ => {}
        }
    }
    assert!(looked > 9, "only {looked} pictures were found");
    assert!(wrong.is_empty(), "save these pictures again without what says how they were made: {wrong:#?}");
    let png = |name: &[u8]| [&b"\x89PNG\r\n\x1a\n\0\0\0\x02"[..], name, b"ab\0\0\0\0"].concat();
    for name in ["tEXt", "iTXt", "zTXt", "eXIf", "tIME", "caBX"] {
        assert_eq!(extra(&png(name.as_bytes())), [name]);
    }
    assert!(extra(&png(b"IDAT")).is_empty());
    assert_eq!(extra(b"RIFF\0\0\0\0WEBPICCP\x01\0\0\0a\0EXIF\x02\0\0\0ab"), ["EXIF"]);
}

/// A test that waits a fixed time fails on a slow computer, or proves nothing. Wait for what has to happen instead.
#[test]
fn tests_wait_for_what_happens() {
    let waits = |text: &str| -> usize {
        let text: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(str::split_whitespace).collect();
        text.matches("sleep(").count()
    };
    let all: usize = every_file().into_iter().filter(|(name, _)| name.ends_with(".rs") && !name.starts_with("src/rules")).map(|(_, bytes)| waits(&String::from_utf8_lossy(&bytes))).sum();
    let of_the_program = source::program().iter().flat_map(|s| &s.uses).filter(|u| u.is(".sleep") || u.ways.iter().any(|way| way.rsplit("::").next() == Some("sleep"))).count();
    let wrong = only_down("fixed waits in tests", all - of_the_program, WAITS_IN_TESTS, 5);
    assert!(wrong.is_none(), "{wrong:?}: wait until the file, the answer or the window is there, with an end to it");
    assert_eq!(waits("std::thread::sleep(d); use std::thread::sleep; sleep(d); thread::\n    sleep(d); // sleep(d)\n"), 4);
}

/// The system repeats a key that is held. So it answered its own question, and a drawing was gone.
#[test]
fn keys_that_are_held_count_once() {
    let known: BTreeMap<&str, (usize, &str)> = KEYS_REPEAT.iter().map(|(file, number, why)| (*file, (*number, *why))).collect();
    let mut found = BTreeMap::new();
    for (name, bytes) in every_file().into_iter().filter(|(name, _)| name.ends_with(".rs") && name != "src/rules.rs") {
        let text = String::from_utf8_lossy(&bytes);
        let mut taken = takes_held_keys(&text);
        taken.extend((0..takes_held_messages(&text)).map(|_| "WM_KEYDOWN".to_string()));
        if !taken.is_empty() {
            found.insert(name, taken);
        }
    }
    let wrong: Vec<_> = found.iter().filter(|(name, taken)| known.get(name.as_str()).is_none_or(|k| k.0 != taken.len())).collect();
    assert!(wrong.is_empty(), "look at `is_held` (`REPEATED` in a window of Windows), or say in KEYS_REPEAT why the key can do it again and again: {wrong:#?}");
    let gone: Vec<_> = known.keys().filter(|name| !found.contains_key(**name)).collect();
    assert!(gone.is_empty(), "take these off KEYS_REPEAT: {gone:?}");
    for code in [
        "fn key(&mut self, e: &KeyDownEvent) { if e.keystroke.key == \"enter\" { save(); } }",
        "fn key(&mut self, e: &gpui::KeyDownEvent) -> bool { let k = &e.keystroke; k.key == \"enter\" }",
        "div().on_key_down(|e, _, _| { if e.keystroke.key == \"escape\" { close(); } })",
        "div().capture_key_down(cx.listener(|a, e: &KeyDownEvent, _, cx| {\n    a.typed(&e\n        .keystroke);\n}))",
        "fn key(KeyDownEvent { keystroke, .. }: &KeyDownEvent) { save(keystroke); }",
        "fn key(e: &KeyDownEvent) { match e.keystroke.key.as_str() { \"escape\" => back(), \"enter\" if e.is_held => return, _ => {} } }",
        "fn key(e: &KeyDownEvent) { match e.keystroke.key.as_str() { \"enter\" if e.is_held => return, \"escape\" => back(), _ => {} } }",
    ] {
        assert_eq!(takes_held_keys(code).len(), 1, "not found: {code}");
    }
    for code in ["fn key(&mut self, e: &KeyDownEvent) { if !e.is_held { self.typed(&e.keystroke); } }", "div().on_key_down(cx.listener(|a, e, _, cx| a.key(e, cx)))", "use gpui::KeyDownEvent;\nfn a() { b.keystroke; }",
        "fn key(e: &KeyDownEvent) { match e.keystroke.key.as_str() { \"escape\" if e.is_held => return, \"escape\" => back(), _ => {} } }",
        "fn key(e: &KeyDownEvent) { if e.is_held { return; } match e.keystroke.key.as_str() { \"escape\" => back(), _ => {} } }",
    ] {
        assert!(takes_held_keys(code).is_empty(), "found, but it is right: {code}");
    }
    assert_eq!(takes_held_messages("match m { WM_KEYDOWN => { back(); } WM_KEYDOWN | WM_CLOSE => {} WM_KEYDOWN => { if lp & REPEATED == 0 { back(); } } _ => {} }"), 2);
    let one = "WM_KEYDOWN => { if k == VK_ESCAPE { back(); } else if k == VK_RETURN { if lp & REPEATED != 0 { return 0; } take(); } }";
    assert_eq!((takes_held_messages(one), takes_held_messages(&one.replace("{ back", "{ if lp & REPEATED == 0 { back"))), (1, 0));
}

/// Where a key can do it again and again while it is held: the file, how many functions, and why.
const KEYS_REPEAT: &[(&str, usize, &str)] = &[
    ("src/editor.rs", 1, "ends the text that is typed, once; `take_key` asks for the others"),
    ("src/icons.rs", 4, "the keys of a text box, Tab, and what keeps Enter for a button, which acts when it comes up"),
    ("src/sys/linux/rulerbar.rs", 1, "moves, turns and makes the ruler longer"),
    ("src/sys/linux/screentest.rs", 1, "goes on to the next picture of the monitor test"),
    ("src/sys/linux/menu.rs", 1, "Esc closes the menu, once"),
    ("src/sys/windows/rulerbar.rs", 1, "moves, turns and makes the ruler longer; Esc closes it, once"),
    ("src/sys/windows/screens.rs", 1, "goes on to the next picture of the monitor test; Esc closes it, once"),
    ("src/sys/windows/shutter.rs", 1, "ends the opening picture, once"),
    ("src/testimage.rs", 1, "ends a test, once"),
    ("src/ui/dialogs/capture_asks.rs", 1, "keeps keys away from a text that is only read"),
];

/// The functions that read which key went down, and don't ask whether it is held. Each by its first words.
fn takes_held_keys(text: &str) -> Vec<String> {
    let text: String = text.lines().filter(|l| !l.trim_start().starts_with("//") && !l.trim_start().starts_with("use ")).flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ");
    // From an opening bracket to the one that belongs to it.
    let whole = |from: usize, open: char, close: char| {
        let mut deep = 0;
        let end = text[from..].char_indices().find(|(_, c)| {
            deep += i32::from(*c == open) - i32::from(*c == close);
            deep == 0 && *c == close
        });
        end.map_or(text.len(), |(at, _)| from + at)
    };
    let mut parts = Vec::new();
    for (at, _) in text.match_indices("fn ") {
        let Some(body) = text[at..].find(" {").map(|n| at + n + 1) else { continue };
        // (`{` of a pattern in the head: the body is the next one.)
        let body = if text[at..body].contains(')') { body } else { text[whole(body, '{', '}')..].find(" {").map_or(body, |n| whole(body, '{', '}') + n + 1) };
        if text[at..body].contains("KeyDownEvent") {
            parts.push((at, whole(body, '{', '}')));
        }
    }
    for (at, call) in text.match_indices("_key_down(") {
        let open = at + call.len() - 1;
        parts.push((at, whole(open, '(', ')')));
    }
    let takes = |part: &str| part.contains("keystroke") && (!part.contains("is_held") || KEYS_THAT_ACT.iter().any(|key| part.match_indices(key).any(|(at, _)| !asked_for(part, at, key))));
    // (Not a second time for a part that stands in another.)
    let found: Vec<(usize, usize)> = parts.iter().filter(|(from, to)| takes(&text[*from..*to])).copied().collect();
    found.iter().filter(|(from, to)| !found.iter().any(|(f, t)| (f, t) != (from, to) && f <= from && to <= t)).map(|(from, to)| text[*from..*to].chars().take(70).collect()).collect()
}

const KEYS_THAT_ACT: [&str; 5] = ["\"escape\"", "\"enter\"", "\"space\"", "\"delete\"", "\"backspace\""];

/// Whether `is_held` in this function counts for the key that is named at `at`: in the same condition, before all
/// branches, or in a branch for this key.
fn asked_for(part: &str, at: usize, key: &str) -> bool {
    part.match_indices("is_held").any(|(held, word)| {
        let after = &part[held + word.len()..];
        let end = after.find(['{', ';', '}']).unwrap_or(after.len());
        // `"enter" if e.is_held => ..`: a branch, which counts for its own keys only.
        if after[..end].contains("=>") {
            return part[..held].rfind(['{', '}', ',', ';']).is_some_and(|from| part[from..held].contains(key));
        }
        held < at || !part[at..held].contains(['{', ';']) && !part[at..held].contains("=>")
    })
}

/// How often a window of Windows takes a key that goes down (`WM_KEYDOWN =>`), and doesn't ask for `REPEATED`.
fn takes_held_messages(text: &str) -> usize {
    let text: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ");
    text.split("WM_KEYDOWN").skip(1).filter(|after| {
        let Some((others, body)) = after.split_once("=>") else { return false };
        // (Only a branch, with other messages in it or not.)
        let mut deep = 0;
        let end = body.char_indices().find(|(_, c)| {
            deep += i32::from(*c == '{') - i32::from(*c == '}');
            deep == 0 && *c == '}'
        });
        let body = end.map_or(body, |(end, _)| &body[..end]);
        // Asked for before all keys, or in the block of each key that acts.
        let first = body.find("VK_").unwrap_or(body.len());
        let acts = |key: &str| body.split(key).skip(1).any(|block| !block.split("} else").next().unwrap_or(block).contains("REPEATED"));
        let asked = body.contains("REPEATED") && (body[..first].contains("REPEATED") || !["VK_ESCAPE", "VK_RETURN", "VK_SPACE", "VK_DELETE"].iter().any(|key| acts(key)));
        others.trim().split('|').all(|other| other.trim().is_empty() || other.trim().starts_with("WM_")) && !asked
    }).count()
}

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn is_text(name: &str) -> bool {
    [".rs", ".py", ".sh", ".md", ".txt", ".toml", ".yml", ".json", ".jsonl", ".svg", ".js", ".hlsl", ".wgsl", ".lock", ".desktop", "Dockerfile", "LICENSE"].iter().any(|end| name.ends_with(end))
}

/// The files of the repository, by their path in it. (`target` and hidden folders of other programs aren't.)
fn every_file() -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut folders = vec![repo().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            let name = path.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                if [".github", "assets", "build", "crates", "docs", "src", "tests", "tools"].iter().any(|of| name == *of || name.starts_with(&format!("{of}/"))) && !name.ends_with("/target") {
                    folders.push(path);
                }
            } else if name != "mechanics.json" {
                // (.gitignore says what that one is.)
                // (A link of an editor can lead nowhere.)
                found.extend(std::fs::read(&path).ok().map(|bytes| (name, bytes)));
            }
        }
    }
    found
}

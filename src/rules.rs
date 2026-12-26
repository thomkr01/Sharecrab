//! Rules for the code itself, as tests. Each counts something that makes a change harder. A number
//! here only goes down: more of it fails, and so does a number that is far above what is there now.

use crate::sys::parity::every_source;
use std::collections::{BTreeMap, BTreeSet};

/// The most lines of a file, without its tests and comments.
const LONG: usize = 800;

/// The files that are longer, and the most each can have. Move a part into a file of its own first.
const LONGER: &[(&str, usize)] = &[
    ("compare.rs", 1750),
    ("editor.rs", 1950),
    ("icons.rs", 3550),
    ("mf/windows.rs", 2115),
    ("oddvideos.rs", 1100),
    ("rec_native.rs", 1650),
    ("settings.rs", 950),
    ("sharex_import.rs", 1150),
    ("stats.rs", 1100),
    ("sys/linux/native.rs", 950),
    ("sys/windows/install.rs", 1600),
    ("sys/windows/native.rs", 3000),
    ("tasks.rs", 1000),
    ("vidtools.rs", 850),
];

/// How many modules can each reach all others of them: none of these can be used or changed by itself.
/// Let a module ask for what it needs as a value, or move what two of them share into a third.
const IN_THE_RING: usize = 31;

/// Numbers and colours typed where style.rs has a name, or should get one.
const TYPED_SPACES: usize = 115;
const TYPED_COLOURS: usize = 40;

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
    let sizes: BTreeMap<String, usize> = every_source().into_iter().map(|(name, text)| (name, text.lines().filter(|l| !l.trim().is_empty()).count())).collect();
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
    let (mut corners, mut spaces, mut colours) = (Vec::new(), 0, 0);
    // (style.rs has the names, a theme is colours, and pictures for tests are drawn by hand.)
    for (name, text) in every_source().into_iter().filter(|(name, _)| !["style.rs", "testimage.rs", "compare.rs"].contains(&name.as_str())) {
        for line in text.lines() {
            corners.extend(typed(line, &["rounded("]).map(|n| format!("{name}: {n}")));
            spaces += typed(line, &["gap(", "gap_x(", "gap_y(", "p(", "px(", "py(", "pt(", "pb(", "pl(", "pr(", "mt(", "mb(", "ml(", "mr(", "mx(", "my("]).count();
            colours += line.matches("from_rgb(0x").count() + line.matches(" rgb(0x").count() + line.matches("(rgb(0x").count();
        }
    }
    assert!(corners.is_empty(), "corners without a name from style.rs: {corners:#?}");
    let wrong: Vec<_> = [only_down("spaces", spaces, TYPED_SPACES, 10), only_down("colours", colours, TYPED_COLOURS, 10)].into_iter().flatten().collect();
    assert!(wrong.is_empty(), "use a name from style.rs: {wrong:#?}");
}

/// The numbers in `.name(px(8.0))`, for these names.
fn typed<'a>(line: &'a str, names: &'a [&str]) -> impl Iterator<Item = &'a str> {
    line.split('.').zip(line.split('.').skip(1)).filter_map(move |(call, _)| {
        let size = names.iter().find_map(|name| call.strip_prefix(name))?.strip_prefix("px(")?;
        size.starts_with(|c: char| c.is_ascii_digit() && c != '0').then_some(call)
    })
}

/// `every!` makes the list of all with the enum. One that is typed can lack the newest.
#[test]
fn lists_of_all_are_made() {
    // (The kinds of file: some are only on one system.)
    let made = ["every.rs", "toolpage/table.rs", "convert.rs", "rules.rs"];
    let typed: Vec<_> = every_source().into_iter().filter(|(name, text)| !made.contains(&name.as_str()) && text.contains(" const ALL:")).map(|(name, _)| name).collect();
    assert!(typed.is_empty(), "use every::every! for the list of all: {typed:?}");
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
    // The other short names that main.rs gives: `use vidtools::playback;` makes `crate::playback`.
    let short: BTreeMap<&str, &str> = include_str!("main.rs").lines().filter_map(|l| l.strip_prefix("use ")?.strip_suffix(';')?.split_once("::")).map(|(from, name)| (name, from)).collect();
    let mut uses: BTreeMap<String, BTreeSet<String>> = known.iter().map(|m| (m.clone(), BTreeSet::new())).collect();
    for (name, text) in &sources {
        let own = module(name);
        for after in text.split("crate::").skip(1) {
            // (`crate::one::..` or `crate::{one::.., two}`)
            let inside = after.strip_prefix('{').map_or(after, |list| list.split(';').next().unwrap_or(list));
            let parts: Vec<&str> = if inside.len() < after.len() { inside.split([',', '{', '}']).collect() } else { vec![inside] };
            for part in parts {
                let word: String = part.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let word = short.get(word.as_str()).filter(|from| known.contains(**from) || of_sys.contains(**from)).map_or(word, |from| from.to_string());
                let to = if known.contains(&word) { word } else if of_sys.contains(&word) { "sys".into() } else { continue };
                if to != own {
                    uses.get_mut(&own).unwrap().insert(to);
                }
            }
        }
    }
    uses
}

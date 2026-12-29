//! The program's code as these rules read it: without comments, texts and tests, and with every name written
//! out. `temp_dir()` after `use std::env::temp_dir;`, `env::temp_dir()` and a call split over lines are the same.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A name, a number, a sign, or a text (as `"` and what it says), and its line.
#[derive(Clone, Debug)]
struct Token {
    text: String,
    line: usize,
}

/// A name that the code uses: a function, a type, or a method (`.name(`).
pub struct Use {
    /// All ways to write it out, as `std::env::temp_dir`. A method is only its name.
    pub ways: Vec<String>,
    pub method: bool,
    /// What the method is called on: `settings` in `shared.settings.lock()`, `executor` in `cx.executor().spawn(..)`.
    on: String,
    /// Nothing is handed in: `.recv()`.
    empty: bool,
    pub line: usize,
    /// In a job that has a thread of its own (`APART`), so a window doesn't wait for it.
    pub apart: bool,
    /// `.recv().await`: no thread is held up.
    pub awaited: bool,
    /// Its result goes away: `let _ = copy(..);`, `copy(..).ok();`, `drop(copy(..))`.
    pub thrown_away: bool,
    /// The function that it stands in.
    pub inside: String,
}

impl Use {
    /// Whether it is this: the end of a path (`env::temp_dir`), a method (`.recv`, also as `Receiver::recv`), or a
    /// method of something with this name (`settings.lock`). With `()` at the end: only without a value handed in.
    pub fn is(&self, name: &str) -> bool {
        let (name, any) = name.strip_suffix("()").map_or((name, true), |name| (name, self.empty || !self.method));
        any && match name.split_once('.') {
            Some((on, name)) if self.method => self.ways[0] == name && (on.is_empty() || on == self.on),
            Some(("", name)) => self.ways.iter().any(|way| way.strip_suffix(name).and_then(|of| of.strip_suffix("::")).is_some_and(|of| of.rsplit("::").next().unwrap_or(of).starts_with(char::is_uppercase))),
            Some(_) => false,
            None => !self.method && self.ways.iter().any(|way| way.strip_suffix(name).is_some_and(|before| before.is_empty() || before.ends_with("::"))),
        }
    }
}

/// What starts a job on a thread of its own, and which of the values handed in is the job.
const APART: &[(&str, usize)] = &[
    ("thread::spawn", 0),
    ("faults::spawn", 1),
    ("faults::background", 2),
    ("working::spawn", 0),
    ("working::spawn_as", 1),
    ("tasks::save_later", 0),
    ("tasks::from_clipboard", 0),
    ("tasks::copy_in_turn", 0),
    ("in_background", 1),
    ("in_background_as", 2),
];

pub struct Source {
    /// From the repository, without the `src/` of the program itself: `tasks.rs`, `crates/system/src/lib.rs`.
    pub name: String,
    pub uses: Vec<Use>,
    /// The full names that it takes from elsewhere with `use`.
    pub brought: Vec<String>,
    /// How often it has code for one system only.
    pub for_one_system: usize,
}

/// The code of the program and of the crates it is made of, without tests.
pub fn program() -> &'static [Source] {
    static ALL: OnceLock<Vec<Source>> = OnceLock::new();
    ALL.get_or_init(|| {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        look(&repo.join("src"), &mut files);
        look(&repo.join("crates"), &mut files);
        let mut tests = BTreeSet::new();
        let mut all = Vec::new();
        for file in files {
            let name = file.strip_prefix(repo).unwrap().to_string_lossy().replace('\\', "/");
            // (A program that edits a file can keep a link here that leads nowhere.)
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let (tokens, only_tests) = without_tests(tokens(&text));
            let folder = ["/main.rs", "/lib.rs", "/mod.rs"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name.trim_end_matches(".rs"));
            tests.extend(only_tests.iter().map(|module| format!("{folder}/{module}")));
            all.push((name, tokens));
        }
        let of_a_test = |name: &str| tests.iter().any(|test| name.strip_prefix(test.as_str()).is_some_and(|rest| rest.starts_with(['/', '.'])));
        all.retain(|(name, _)| !of_a_test(name));
        all.iter().map(|(name, t)| read(name, t)).collect()
    })
}

/// A piece of code, for the samples of the rules.
pub fn source_of(code: &str) -> Source {
    read("sample.rs", &without_tests(tokens(code)).0)
}

pub fn uses_in(code: &str) -> Vec<Use> {
    source_of(code).uses
}

/// The texts in a piece of code, each with the line that it begins in.
pub fn texts_in(code: &str) -> Vec<(usize, String)> {
    tokens(code).into_iter().filter_map(|t| Some((t.line, t.text.strip_prefix('"')?.to_string()))).collect()
}

fn read(name: &str, t: &[Token]) -> Source {
    let (uses, brought) = uses(t, &module_of(name));
    Source { name: name.strip_prefix("src/").unwrap_or(name).into(), uses, brought, for_one_system: for_one_system(t) }
}

fn for_one_system(t: &[Token]) -> usize {
    let asks = |i: usize| ["cfg", "cfg_attr"].contains(&t[i].text.as_str()) && t.get(i + 1).is_some_and(|w| ["(", "!"].contains(&w.text.as_str()));
    let names = |w: &Token| ["windows", "unix", "target_os", "target_family", "target_env"].contains(&w.text.as_str());
    (0..t.len()).filter(|&i| asks(i)).filter(|&i| t[i..closed(t, i + 1 + usize::from(t[i + 1].text == "!"))].iter().any(names)).count()
}

/// `crate::ui::home` for `src/ui/home/mod.rs` and `src/ui/home.rs`.
fn module_of(file: &str) -> String {
    let inside = file.split_once("src/").map_or(file, |(_, inside)| inside).trim_end_matches(".rs");
    ["crate"].into_iter().chain(inside.split('/').filter(|part| !["main", "lib", "mod"].contains(part))).collect::<Vec<_>>().join("::")
}

fn look(folder: &Path, found: &mut Vec<PathBuf>) {
    let mut here: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).collect();
    here.sort();
    for path in here {
        if path.is_dir() && !path.ends_with("target") {
            look(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

fn tokens(text: &str) -> Vec<Token> {
    let c: Vec<char> = text.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let (mut i, mut line, mut found) = (0, 1, Vec::new());
    while i < c.len() {
        let from = i;
        let mut kept = None;
        if c[i].is_whitespace() {
            i += 1;
        } else if (at(i), at(i + 1)) == ('/', '/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if (at(i), at(i + 1)) == ('/', '*') {
            let mut deep = 0;
            loop {
                match (at(i), at(i + 1)) {
                    ('/', '*') => (deep, i) = (deep + 1, i + 2),
                    ('*', '/') => (deep, i) = (deep - 1, i + 2),
                    _ => i += 1,
                }
                if deep == 0 || i >= c.len() {
                    break;
                }
            }
        } else if let Some(open) = raw_text(&c, i) {
            // r"..", r#".."#, and with b or c before it
            let signs = c[i..open].iter().filter(|c| **c == '#').count();
            i = open + 1;
            let said = i;
            while i < c.len() && !(c[i] == '"' && (1..=signs).all(|n| at(i + n) == '#')) {
                i += 1;
            }
            kept = Some(format!("\"{}", c[said..i].iter().collect::<String>()));
            i += 1 + signs;
        } else if c[i] == '"' || (matches!(c[i], 'b' | 'c') && at(i + 1) == '"') {
            i += 1 + usize::from(c[i] != '"');
            let mut said = String::from('"');
            while i < c.len() && c[i] != '"' {
                if c[i] != '\\' {
                    said.push(c[i]);
                    i += 1;
                    continue;
                }
                match at(i + 1) {
                    // (It parts two words, as the end of a line does.)
                    'n' | 'r' | 't' => said.push(' '),
                    // The text goes on in the next line, without what stands before it there.
                    gap if gap.is_whitespace() => i += c[i + 2..].iter().take_while(|c| c.is_whitespace()).count(),
                    // A sign by its number: "\u{203A}".
                    'u' if at(i + 2) == '{' => {
                        let number: String = c[i + 3..].iter().take_while(|c| **c != '}').collect();
                        said.extend(u32::from_str_radix(&number.replace('_', ""), 16).ok().and_then(char::from_u32));
                        i += number.chars().count() + 2;
                    }
                    letter => said.push(letter),
                }
                i += 2;
            }
            i += 1;
            kept = Some(said);
        } else if c[i] == '\'' && (at(i + 1) == '\\' || at(i + 2) == '\'') {
            // A letter; a lifetime has no second one.
            i += if at(i + 1) == '\\' { 3 } else { 2 };
            while i < c.len() && c[i] != '\'' {
                i += 1;
            }
            i += 1;
            kept = Some("\"".to_string());
        } else if word(c[i]) {
            while i < c.len() && word(c[i]) {
                i += 1;
            }
            kept = Some(c[from..i].iter().collect());
        } else if (at(i), at(i + 1)) == (':', ':') {
            i += 2;
            kept = Some("::".to_string());
        } else {
            i += 1;
            kept = Some(c[from].to_string());
        }
        found.extend(kept.map(|text| Token { text, line }));
        line += c[from..i.min(c.len())].iter().filter(|c| **c == '\n').count();
    }
    found
}

/// Where the first `"` of a raw text is that begins here.
fn raw_text(c: &[char], from: usize) -> Option<usize> {
    let r = from + usize::from(matches!(c[from], 'b' | 'c'));
    let open = r + 1 + c.get(r + 1..)?.iter().take_while(|c| **c == '#').count();
    (c.get(r) == Some(&'r') && c.get(open) == Some(&'"')).then_some(open)
}

/// The place after the bracket that belongs to the one at `open`.
fn closed(t: &[Token], open: usize) -> usize {
    let mut deep = 0;
    for (i, token) in t.iter().enumerate().skip(open) {
        match token.text.as_str() {
            "(" | "[" | "{" => deep += 1,
            ")" | "]" | "}" => deep -= 1,
            _ => {}
        }
        if deep == 0 {
            return i + 1;
        }
    }
    t.len()
}

/// The code without what is only for tests, and the modules in files of their own that are.
fn without_tests(t: Vec<Token>) -> (Vec<Token>, Vec<String>) {
    let (mut kept, mut modules, mut i) = (Vec::new(), Vec::new(), 0);
    while i < t.len() {
        if !(t[i].text == "#" && t.get(i + 1).is_some_and(|n| n.text == "[")) {
            kept.push(t[i].clone());
            i += 1;
            continue;
        }
        let end = closed(&t, i + 1);
        let of_tests = |from: usize, end: usize| (end - from == 1 && t[from].text == "test") || (t[from].text == "cfg" && needs_test(&t[from + 2..end - 1]));
        if !of_tests(i + 2, end - 1) {
            kept.extend_from_slice(&t[i..end]);
            i = end;
            continue;
        }
        let mut item = end;
        while item + 1 < t.len() && t[item].text == "#" {
            item = closed(&t, item + 1);
        }
        let start = item;
        // What stands before the kind of item: `pub(crate) unsafe extern "C" fn`.
        while t.get(item).is_some_and(|w| ["pub", "unsafe", "async", "extern"].contains(&w.text.as_str()) || w.text.starts_with('"') || (w.text == "const" && t.get(item + 1).is_some_and(|n| ["fn", "unsafe"].contains(&n.text.as_str())))) {
            item += 1;
            if t.get(item).is_some_and(|w| w.text == "(") {
                item = closed(&t, item);
            }
        }
        let kind = t.get(item).map_or("", |w| w.text.as_str());
        let has_body = ["fn", "mod", "impl", "struct", "enum", "trait", "union", "macro_rules"].contains(&kind);
        let to_the_end = ["const", "static", "use", "type", "let"].contains(&kind);
        if kind == "mod" && t.get(item + 2).is_some_and(|w| w.text == ";") {
            modules.push(t[item + 1].text.clone());
        }
        i = start;
        while i < t.len() {
            match t[i].text.as_str() {
                ";" => {
                    i += 1;
                    break;
                }
                "," if !has_body && !to_the_end => {
                    i += 1;
                    break;
                }
                ")" | "]" | "}" => break,
                open @ ("(" | "[" | "{") => {
                    i = closed(&t, i);
                    if open == "{" && !to_the_end {
                        break;
                    }
                }
                _ => i += 1,
            }
        }
    }
    (kept, modules)
}

/// Whether a `cfg(..)` with this inside is only there in a test.
fn needs_test(t: &[Token]) -> bool {
    match t.first().map(|w| w.text.as_str()) {
        Some("test") => t.len() == 1,
        Some(all @ ("all" | "any")) if t.len() > 2 => {
            let (mut parts, mut from, mut i) = (Vec::new(), 2, 2);
            while i < t.len() - 1 {
                if t[i].text == "," {
                    parts.push(&t[from..i]);
                    from = i + 1;
                }
                i = if t[i].text == "(" { closed(t, i) } else { i + 1 };
            }
            parts.push(&t[from..t.len() - 1]);
            parts.retain(|part| !part.is_empty());
            if all == "all" { parts.iter().any(|part| needs_test(part)) } else { parts.iter().all(|part| needs_test(part)) }
        }
        _ => false,
    }
}

/// What `use` brings in: short names with what they stand for, and what is taken whole (`::*`).
#[derive(Default)]
struct Brought {
    /// The module that all this stands in.
    module: String,
    /// Functions made here: what is taken whole doesn't change them.
    made: BTreeSet<String>,
    names: BTreeMap<String, Vec<String>>,
    whole: Vec<String>,
}

impl Brought {
    fn read(&mut self, t: &[Token], before: &str) {
        let mut path = before.to_string();
        let mut i = 0;
        while i < t.len() {
            match t[i].text.as_str() {
                "{" => {
                    let end = closed(t, i) - 1;
                    let (mut from, mut at) = (i + 1, i + 1);
                    while at < end {
                        if t[at].text == "," {
                            self.read(&t[from..at], &path);
                            from = at + 1;
                        }
                        at = if t[at].text == "{" { closed(t, at) } else { at + 1 };
                    }
                    return self.read(&t[from..end], &path);
                }
                "*" => return self.whole.push(path),
                "as" => return self.add(t[i + 1].text.clone(), path),
                "::" => {}
                "self" if !path.is_empty() => {}
                name => path = if path.is_empty() { name.into() } else { format!("{path}::{name}") },
            }
            i += 1;
        }
        if !path.is_empty() {
            self.add(path.rsplit("::").next().unwrap().to_string(), path);
        }
    }

    fn add(&mut self, name: String, path: String) {
        self.names.entry(name).or_default().push(path);
    }

    fn ways(&self, path: &str) -> Vec<String> {
        let (first, rest) = path.split_once("::").map_or((path, None), |(first, rest)| (first, Some(rest)));
        let on = |from: &str| rest.map_or(from.to_string(), |rest| format!("{from}::{rest}"));
        let named = self.names.get(first).into_iter().flatten().map(|from| on(from));
        let known = self.made.contains(first) || self.names.contains_key(first);
        let found: Vec<_> = named.chain(self.whole.iter().filter(|_| !known).map(|from| format!("{from}::{path}"))).chain([path.to_string(), format!("{}::{path}", self.module)]).collect();
        found.into_iter().flat_map(|way| self.from_the_top(way)).collect()
    }

    /// `super::` and `self::` written out. In a module inside of a file, `super` is the file itself.
    fn from_the_top(&self, way: String) -> Vec<String> {
        let (mut above, mut rest) = (self.module.as_str(), way.strip_prefix("self::").unwrap_or(&way));
        if !rest.starts_with("super::") {
            return if rest.len() < way.len() { vec![format!("{above}::{rest}")] } else { vec![way] };
        }
        let mut all = Vec::new();
        while let Some(more) = rest.strip_prefix("super::") {
            rest = more;
            all.push(format!("{above}::{}", rest.trim_start_matches("super::")));
            above = above.rsplit_once("::").map_or(above, |(above, _)| above);
        }
        all.push(format!("{above}::{rest}"));
        all
    }
}

fn uses(t: &[Token], module: &str) -> (Vec<Use>, Vec<String>) {
    let is = |i: usize, text: &str| t.get(i).is_some_and(|w| w.text == text);
    let name = |i: usize| t.get(i).is_some_and(|w| w.text.starts_with(|c: char| c.is_alphabetic() || c == '_'));
    let mut brought = Brought { module: module.into(), ..Default::default() };
    let made = (1..t.len()).filter(|&i| name(i) && is(i - 1, "fn"));
    brought.made = made.map(|i| t[i].text.clone()).collect();
    let mut i = 0;
    let mut passed_on = Vec::new();
    while i < t.len() {
        if is(i, "use") && !is(i + 1, "<") {
            let end = (i..t.len()).find(|&e| is(e, ";")).unwrap_or(t.len());
            let mut own = Brought::default();
            own.read(&t[i + 1..end], "");
            if i > 0 && (is(i - 1, "pub") || is(i - 1, ")")) {
                // `pub use` hands it on under a name of ours: it counts as used here.
                passed_on.extend(own.names.values().flatten().map(|path| (path.clone(), t[i].line)));
            }
            own.names.into_iter().for_each(|(name, paths)| brought.names.entry(name).or_default().extend(paths));
            brought.whole.extend(own.whole);
            i = end;
        }
        i += 1;
    }
    let mut found: Vec<Use> = passed_on.into_iter().map(|(path, line)| Use { ways: vec![path], method: false, on: String::new(), empty: false, line, apart: false, awaited: false, thrown_away: false, inside: String::new() }).collect();
    // Where the jobs on other threads begin and end.
    let mut jobs: Vec<(usize, usize)> = Vec::new();
    // The functions around this place, each with where it ends and begins.
    let mut around: Vec<(String, usize, usize)> = Vec::new();
    let mut i = 0;
    while i < t.len() {
        around.retain(|(_, end, _)| *end > i);
        if is(i, "use") && !is(i + 1, "<") {
            i = (i..t.len()).find(|&e| is(e, ";")).unwrap_or(t.len());
            continue;
        }
        if is(i, "fn") && name(i + 1) {
            let mut body = i + 2;
            while body < t.len() && !is(body, "{") && !is(body, ";") {
                body = if is(body, "(") || is(body, "[") { closed(t, body) } else { body + 1 };
            }
            if is(body, "{") {
                around.push((t[i + 1].text.clone(), closed(t, body), i));
            }
            i += 2;
            continue;
        }
        // (`mod gpu` makes a name, and uses none.)
        if !name(i) || is(i, "mod") {
            i += 1;
            continue;
        }
        let from = i;
        let method = from > 0 && is(from - 1, ".");
        let mut path = t[i].text.clone();
        i += 1;
        while is(i, "::") {
            if name(i + 1) {
                path = format!("{path}::{}", t[i + 1].text);
                i += 2;
            } else if is(i + 1, "<") {
                let mut deep = 0;
                i += 1;
                while i < t.len() {
                    deep += i32::from(is(i, "<")) - i32::from(is(i, ">") && !is(i - 1, "-"));
                    i += 1;
                    if deep == 0 {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        if method && !is(i, "(") {
            continue;
        }
        // A value of this function with a name of its own: `let still = ..`, `text: &str`.
        let own = around.last().is_some_and(|(_, _, begin)| !path.contains("::") && (*begin..=from).any(|i| t[i].text == path && (is(i - 1, "let") || is(i + 1, ":") || (is(i - 1, "mut") && is(i - 2, "let")))));
        let ways = if method || own { vec![path] } else { brought.ways(&path) };
        let end = if is(i, "(") { closed(t, i) } else { i };
        let of = Use {
            on: if method { called_on(t, from - 1) } else { String::new() },
            ways,
            method,
            empty: end == i + 2,
            line: t[from].line,
            apart: jobs.iter().any(|job| (job.0..job.1).contains(&from)),
            awaited: is(end, ".") && is(end + 1, "await"),
            thrown_away: end > i && thrown_away(t, from, end),
            inside: around.last().map(|(name, ..)| name.clone()).unwrap_or_default(),
        };
        if end > i {
            jobs.extend(APART.iter().filter(|(starts, _)| of.is(starts)).filter_map(|(_, n)| handed_in(t, i, end).get(*n).copied()));
        }
        found.push(of);
    }
    let all: Vec<String> = brought.names.values().flatten().chain(&brought.whole).cloned().collect();
    (found, all.into_iter().flat_map(|way| brought.from_the_top(way)).collect())
}

/// The name before the dot at `dot`, also when that is a call.
fn called_on(t: &[Token], dot: usize) -> String {
    let mut at = dot;
    if at > 0 && t[at - 1].text == ")" {
        let mut deep = 0;
        while at > 0 {
            at -= 1;
            deep += match t[at].text.as_str() {
                ")" | "]" | "}" => 1,
                "(" | "[" | "{" => -1,
                _ => 0,
            };
            if deep == 0 {
                break;
            }
        }
    }
    let name = if at > 0 { t[at - 1].text.as_str() } else { "" };
    if name.starts_with(|c: char| c.is_alphabetic() || c == '_') { name.into() } else { String::new() }
}

/// Where each value begins and ends that a call hands in, with its brackets at `open` and before `end`.
fn handed_in(t: &[Token], open: usize, end: usize) -> Vec<(usize, usize)> {
    let (mut all, mut from, mut i) = (Vec::new(), open + 1, open + 1);
    // (A comma between the names of a closure is no end: `|a, b| ..`.)
    let mut names = false;
    while i < end - 1 {
        match t[i].text.as_str() {
            "|" => names = !names,
            "," if !names => {
                all.push((from, i));
                from = i + 1;
            }
            "(" | "[" | "{" => {
                i = closed(t, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    all.push((from, end - 1));
    all
}

/// Whether nobody looks at the result of the call from `from` to before `end`.
fn thrown_away(t: &[Token], from: usize, end: usize) -> bool {
    let is = |i: usize, text: &str| t.get(i).is_some_and(|w| w.text == text);
    // Back to where the statement begins. An open bracket on the way: the result goes into another call.
    let (mut start, mut deep) = (from, 0);
    while start > 0 {
        match t[start - 1].text.as_str() {
            ")" | "]" => deep += 1,
            // (A block before it that belongs to the statement: the end of a closure's body or of `Foo { .. }`.)
            "}" if deep > 0 => deep += 1,
            "{" if deep > 0 => deep -= 1,
            "(" if deep == 0 && start > 1 && t[start - 2].text == "drop" => return is(end, ")"),
            "(" | "[" if deep == 0 => return false,
            "(" | "[" => deep -= 1,
            ";" | "{" | "}" if deep == 0 => break,
            _ => {}
        }
        start -= 1;
    }
    let let_go = is(start, "let") && t.get(start + 1).is_some_and(|w| w.text.starts_with('_')) && (is(start + 2, "=") || is(start + 2, ":"));
    let goes = let_go || (is(start, "_") && is(start + 1, "="));
    // What is called on the result: `.map_err(..).ok()`.
    let (mut last, mut after) = ("", end);
    while is(after, ".") && is(after + 2, "(") {
        last = t[after + 1].text.as_str();
        after = closed(t, after + 2);
    }
    // It ends with one that takes the failure away, and no name before it takes the result.
    let ok = ["ok", "is_ok", "is_err", "unwrap_or_default"].contains(&last) && is(after, ";") && !(start..from).any(|i| ["=", "return", "let"].contains(&t[i].text.as_str()));
    goes || ok
}

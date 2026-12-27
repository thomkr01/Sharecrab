//! The copies of the history in Backup: the last good one, and one a week. They protect against damage, so the newest
//! is only written anew from a history that is whole. What the person removed leaves all of them.

use super::*;
use std::collections::BTreeMap;

/// Stands in a history that something was lost from. (No version can read it as an entry.)
pub(super) const LOST: &str = r#"{"lost":true}"#;

/// The history has nothing in it, and its copy has: the file was lost.
pub(super) fn lost(p: &Path, old: &str) -> bool {
    old.is_empty() && std::fs::metadata(crate::safecopy::of(p)).is_ok_and(|m| m.len() > 0)
}

/// The damaged lines stay, without what they say of a removed item: as long as one is there, it's known that
/// something was lost.
pub(super) fn damaged<'a>(read: &Lines<'a>) -> Vec<&'a str> {
    let mut lines: Vec<&str> = read.damaged.iter().map(|l| if tells_of(l, &read.removed) { LOST } else { l }).collect();
    lines.sort_by_key(|l| *l == LOST);
    lines.dedup_by(|a, b| *a == LOST && *b == LOST);
    lines
}

/// Is this damaged line about one of these?
fn tells_of(line: &str, ids: &HashSet<u64>) -> bool {
    line.split("\"id\":").skip(1).any(|rest| {
        let rest = rest.trim_start();
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..end].parse().is_ok_and(|id| ids.contains(&id))
    })
}

/// Before the history is written anew: brings all copies up to date with `old`, its text now.
pub(super) fn renew(p: &Path, old: &str, read: &Lines) -> std::io::Result<()> {
    let before = crate::safecopy::dated(p)?;
    // (One that can't be written doesn't stop the others.)
    let newest = back_up(p, old, read);
    newest.and(change_dated(p, read, &before))
}

/// Keeps what the history says now as the last good copy, and once a week as a dated one. What was removed isn't
/// in it.
pub(super) fn back_up(p: &Path, old: &str, read: &Lines) -> std::io::Result<()> {
    let whole = read.damaged.is_empty() && !lost(p, old);
    let text = if whole {
        tidied(read, false)
    } else {
        // (What the damage took away can still be in the copy, so that is only brought up to date.)
        let both = super::read(&crate::safecopy::of(p))? + "\n" + old;
        let both = read_lines(&both);
        tidied(&Lines { damaged: Vec::new(), ..both }, false)
    };
    crate::safecopy::keep(p, text.as_bytes(), weeks(whole && !read.lines.is_empty()), crate::savefile::write_synced)
}

/// So many dated copies stay. All do as long as the history isn't whole, or is empty: they can have what it lost.
fn weeks(whole: bool) -> Option<usize> {
    crate::safecopy::weeks_kept().filter(|_| whole)
}

/// What was taken out of each dated copy, for Undo. (Also by the removals before the last one: something else can
/// leave the history before its Undo.)
static TAKEN: Mutex<BTreeMap<PathBuf, HashSet<u64>>> = Mutex::new(BTreeMap::new());

/// Takes what was removed out of the dated copies, and puts back in what came back. Nothing else of them changes,
/// whatever became of the history. `before`: those that weren't made just now.
fn change_dated(p: &Path, read: &Lines, before: &[PathBuf]) -> std::io::Result<()> {
    if read.removed.is_empty() && read.back.is_empty() {
        return Ok(());
    }
    // (One Sharecrab at a time.)
    let _turn = turn(&p.with_file_name("history-copies"))?;
    let mut taken = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut done = Ok(());
    for copy in crate::safecopy::dated(p)? {
        let of_this = taken.entry(copy.clone()).or_default();
        if !before.contains(&copy) {
            of_this.extend(&read.removed);
        }
        let comes: HashSet<u64> = read.back.intersection(of_this).copied().collect();
        match change_one(&copy, read, &comes) {
            Ok(out) => {
                of_this.retain(|id| !comes.contains(id));
                of_this.extend(out);
            }
            Err(e) => done = Err(e),
        }
    }
    done
}

/// Which items were taken out of this copy.
fn change_one(copy: &Path, read: &Lines, comes: &HashSet<u64>) -> std::io::Result<Vec<u64>> {
    #[derive(Deserialize)]
    struct Any {
        id: u64,
        #[serde(default)]
        unix: u64,
    }
    if read.removed.is_empty() && comes.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = match when_free(SHORT_WAIT, files::used, || std::fs::read(copy)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        bytes => bytes?,
    };
    let (mut out, mut there) = (Vec::new(), HashSet::new());
    let mut lines: Vec<(Option<(u64, u64)>, &[u8])> = Vec::new();
    // (A line that can't be read stays, where it is.)
    for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let what = serde_json::from_slice::<Any>(line).ok().map(|any| (any.id, any.unix));
        match what {
            Some((id, _)) if read.removed.contains(&id) => out.push(id),
            _ => {
                there.extend(what.map(|(id, _)| id));
                lines.push((what, line));
            }
        }
    }
    // (In the order they have in the history: of the same second, only that tells which is newer.)
    let mut known: Vec<(u64, u64, &str)> = read.lines.iter().map(|(item, line)| (item.id, item.unix, *line)).chain(read.unread.iter().copied()).collect();
    known.sort_by_key(|l| l.1);
    let place: HashMap<u64, usize> = known.iter().enumerate().map(|(n, l)| (l.0, n)).collect();
    let mut new = known.iter().filter(|(id, ..)| comes.contains(id) && !there.contains(id)).peekable();
    if out.is_empty() && new.peek().is_none() {
        return Ok(out);
    }
    let mut text = Vec::with_capacity(bytes.len());
    let mut add = |line: &[u8]| [line, b"\n"].iter().for_each(|part| text.extend_from_slice(part));
    for (what, line) in lines {
        // (Each before the first that is newer.)
        while let Some((_, _, new)) = what.and_then(|(id, unix)| new.next_if(|n| place.get(&id).map_or(unix > n.1, |at| *at > place[&n.0]))) {
            add(new.as_bytes());
        }
        add(line);
    }
    new.for_each(|(_, _, line)| add(line.as_bytes()));
    crate::savefile::write_synced(copy, &text)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::tests::a_line;
    use super::*;

    fn ids(p: &Path) -> Vec<u64> {
        let mut ids: Vec<u64> = parse(&String::from_utf8_lossy(&std::fs::read(p).unwrap())).iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids
    }

    fn line(n: u32) -> String {
        a_line(n, "a file").replace("\"unix\":1}", &format!("\"unix\":{n}}}"))
    }

    fn add(p: &Path, lines: &str) {
        add_lines(p, lines, |f, b| f.write_all(b)).unwrap();
    }

    /// A copy that can't be written, or a history that is damaged: nothing is lost, and what was removed still goes.
    #[test]
    fn the_copy_loses_only_what_was_removed() {
        let dir = std::env::temp_dir().join(format!("sharecrab-copy-{}", crate::naming::random_u64()));
        let (p, backup) = (dir.join("history.jsonl"), dir.join("Backup"));
        let copy = backup.join("history.jsonl");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(&p, (1..=5).map(line).collect::<String>() + &removal(2)).unwrap();
        // The entry leaves the history all the same, which remembers it for the copy.
        assert!(tidy(&p).is_err() && tidy(&p).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), line(1) + &line(3) + &line(4) + &line(5) + &removal(2));
        change_file(&p, |items| put(items, parse(&line(6)))).unwrap();
        assert!(ids(&p) == [1, 3, 4, 5, 6] && std::fs::read_to_string(&p).unwrap().ends_with(&removal(2)));
        // One that came back meanwhile stays.
        add(&p, &(removal(5) + &line(5)));
        assert!(tidy(&p).is_err() && ids(&p) == [1, 3, 4, 5, 6]);
        std::fs::remove_dir(&copy).unwrap();
        std::fs::write(&copy, line(2)).unwrap();
        tidy(&p).unwrap();
        assert_eq!((ids(&p), ids(&copy)), (vec![1, 3, 4, 5, 6], vec![1, 3, 4, 5, 6]));
        // Damage takes one, and leaves a part of another.
        let cut = &line(4)[..30];
        std::fs::write(&p, line(1) + cut + "\n" + &line(5) + &line(6)).unwrap();
        add(&p, &(line(7) + &removal(5)));
        for _ in 0..2 {
            tidy(&p).unwrap();
            assert_eq!((ids(&p), ids(&copy)), (vec![1, 6, 7], vec![1, 3, 4, 6, 7]));
            assert!(std::fs::read_to_string(&p).unwrap().contains(cut));
            // Undo, and once more.
            add(&p, &(removal(5) + &line(5)));
            tidy(&p).unwrap();
            assert_eq!((ids(&p), ids(&copy)), (vec![1, 5, 6, 7], vec![1, 3, 4, 5, 6, 7]));
            change_file(&p, |_| ()).unwrap();
            add(&p, &removal(5));
        }
        // The damaged one is removed: no part of it stays.
        add(&p, &removal(4));
        tidy(&p).unwrap();
        assert_eq!((ids(&p), ids(&copy)), (vec![1, 6, 7], vec![1, 3, 6, 7]));
        assert!(!std::fs::read_to_string(&p).unwrap().contains(cut));
        // That something was lost is still known.
        add(&p, &removal(7));
        tidy(&p).unwrap();
        assert_eq!((ids(&p), ids(&copy)), (vec![1, 6], vec![1, 3, 6]));
        // The copy can't be written while something comes back: it's done once it can.
        std::fs::rename(&copy, dir.join("aside")).unwrap();
        std::fs::create_dir(&copy).unwrap();
        add(&p, &line(7));
        add(&p, &(removal(6) + &line(6)));
        assert!(tidy(&p).is_err());
        std::fs::remove_dir(&copy).unwrap();
        std::fs::rename(dir.join("aside"), &copy).unwrap();
        tidy(&p).unwrap();
        assert_eq!((ids(&p), ids(&copy)), (vec![1, 6, 7], vec![1, 3, 6, 7]));
        // The whole file is lost: a new capture, an import or a removal leaves the copy what it has.
        for new in [|p: &Path, l: String| add_lines(p, &l, |f, b| f.write_all(b)).unwrap(), |p: &Path, l: String| change_file(p, |items| put(items, parse(&l))).unwrap()] {
            for damage in [|p: &Path| std::fs::remove_file(p).unwrap(), |p: &Path| std::fs::write(p, "").unwrap()] {
                damage(&p);
                new(&p, line(8));
                add(&p, &(line(9) + &removal(9)));
                tidy(&p).unwrap();
                assert_eq!((ids(&p), ids(&copy)), (vec![8], vec![1, 3, 6, 7, 8]));
            }
        }
        // All removed is not lost.
        std::fs::write(&p, line(1) + &removal(1)).unwrap();
        tidy(&p).unwrap();
        assert_eq!((std::fs::metadata(&p).unwrap().len(), std::fs::metadata(&copy).unwrap().len()), (0, 0));
        add(&p, &line(2));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), line(2));
        std::fs::remove_dir_all(dir).unwrap();
    }


    /// Only what the person removes leaves the copies of earlier weeks, and Undo puts it back.
    #[test]
    fn dated_copies_change_only_by_a_removal() {
        let dir = std::env::temp_dir().join(format!("sharecrab-weeks-{}", crate::naming::random_u64()));
        let (p, backup) = (dir.join("history.jsonl"), dir.join("Backup"));
        std::fs::create_dir_all(&backup).unwrap();
        let week = |n: u32| backup.join(format!("history-2020-01-W{n:02}.jsonl"));
        let texts = || [1, 2, 3].map(|n| std::fs::read(week(n)).unwrap());
        // One has damaged bytes and an older line of 2, one doesn't have 2.
        let odd = [line(1).as_bytes(), b"\xff\0{\"id\":7,\"ki\n", line(2).as_bytes(), a_line(2, "older").as_bytes(), line(3).as_bytes()].concat();
        let first = [odd, (line(1) + &line(3)).into_bytes(), (line(2) + &line(3) + &line(4)).into_bytes()];
        (1..).zip(&first).for_each(|(n, bytes)| std::fs::write(week(n), bytes).unwrap());
        // Damage, a lost file and other changes leave them alone.
        std::fs::write(&p, line(3) + &line(3) + "{\"id\":2,\"ki\n").unwrap();
        tidy(&p).unwrap();
        change_file(&p, |items| items.clear()).unwrap();
        std::fs::remove_file(&p).unwrap();
        add(&p, &(line(5) + &line(5)));
        tidy(&p).unwrap();
        assert!(texts() == first);
        // A removal, while one can't be written.
        std::fs::write(&p, (1..=5).map(line).collect::<String>()).unwrap();
        add(&p, &(removal(2) + &removal(9)));
        let busy = std::fs::read(week(3)).unwrap();
        std::fs::remove_file(week(3)).unwrap();
        std::fs::create_dir(week(3)).unwrap();
        assert!(tidy(&p).is_err());
        change_file(&p, |_| ()).unwrap();
        std::fs::remove_dir(week(3)).unwrap();
        std::fs::write(week(3), busy).unwrap();
        assert!(ids(&p) == [1, 3, 4, 5] && ids(&week(3)) == [2, 3, 4]);
        tidy(&p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("\"path\":\"\""));
        let without = [[line(1).as_bytes(), b"\xff\0{\"id\":7,\"ki\n", line(3).as_bytes()].concat(), first[1].clone(), (line(3) + &line(4)).into_bytes()];
        assert!(texts() == without);
        // Undo: back in those that had it.
        add(&p, &(removal(2) + &line(2)));
        tidy(&p).unwrap();
        let with = [[line(1).as_bytes(), b"\xff\0{\"id\":7,\"ki\n", line(2).as_bytes(), line(3).as_bytes()].concat(), first[1].clone(), first[2].clone()];
        assert!(texts() == with);
        let copies = crate::safecopy::dated(&p).unwrap();
        assert!(copies.len() == 4 && ids(&copies[3]) == [3], "the one of this week");
        // One that was removed long ago comes back only where it was taken out last.
        add(&p, &removal(3));
        tidy(&p).unwrap();
        add(&p, &removal(4));
        tidy(&p).unwrap();
        add(&p, &(removal(4) + &line(4)));
        tidy(&p).unwrap();
        assert_eq!([1, 2, 3].map(|n| ids(&week(n))), [vec![1, 2], vec![1], vec![2, 4]]);
        // Of one second, and a copy with a removal in it, as older versions made them.
        let same = |n: u32| a_line(n, "same");
        std::fs::write(&p, (6..=8).map(same).collect::<String>()).unwrap();
        std::fs::write(week(1), (6..=8).map(same).collect::<String>() + &line(9) + &removal(9)).unwrap();
        let text = std::fs::read(week(1)).unwrap();
        add(&p, &removal(7));
        tidy(&p).unwrap();
        assert_eq!(ids(&week(1)), [6, 8]);
        let whole = (6..=8).map(same).collect::<String>();
        let undo = in_order(&parse(&whole).into_iter().rev().map(|i| (i.id == 7, i)).collect::<Vec<_>>(), &whole);
        add(&p, &undo);
        tidy(&p).unwrap();
        assert!(std::fs::read(week(1)).unwrap() == text);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Something else was removed before the Undo, such as files whose deletion ended late.
    #[test]
    fn a_removal_between_keeps_the_undo_of_the_copies() {
        let dir = std::env::temp_dir().join(format!("sharecrab-between-{}", crate::naming::random_u64()));
        let (p, week) = (dir.join("history.jsonl"), dir.join("Backup/history-2020-01-W01.jsonl"));
        std::fs::create_dir_all(dir.join("Backup")).unwrap();
        let all: String = (1..=4).map(line).collect();
        std::fs::write(&p, &all).unwrap();
        std::fs::write(&week, &all).unwrap();
        for lines in [removal(2), removal(4), removal(2) + &line(2)] {
            add(&p, &lines);
            tidy(&p).unwrap();
        }
        let left = (ids(&p), ids(&week));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(left, (vec![1, 2, 3], vec![1, 2, 3]));
    }
}

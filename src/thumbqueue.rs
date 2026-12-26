//! Which small picture is made next, and which one nobody looks at any more. Only the rules: thumbs.rs has the
//! files and the threads.

use std::cmp::Reverse;
use std::collections::HashMap;

/// How large, and of which file.
pub type Key = (u32, String);

struct Asked {
    /// Another one each time: what was begun before a file changed isn't taken for what is asked now.
    number: u64,
    /// When the window was drawn that asked last, and the place in it.
    turn: u64,
    place: u64,
    /// A video's.
    video: bool,
    begun: bool,
}

#[derive(Default)]
pub struct Queue {
    asked: HashMap<Key, Asked>,
    turn: u64,
    count: u64,
}

impl Queue {
    /// The window is drawn again. What the last drawing didn't ask for is off the screen: it isn't made, and
    /// has to be asked for again.
    pub fn begin(&mut self) {
        let last = self.turn;
        self.asked.retain(|_, a| a.begun || a.turn == last);
        self.turn += 1;
    }

    /// Whether it wasn't asked for already.
    pub fn ask(&mut self, key: &Key, video: bool) -> bool {
        self.count += 1;
        let (turn, place) = (self.turn, self.count);
        if let Some(asked) = self.asked.get_mut(key) {
            (asked.turn, asked.place) = (turn, place);
            return false;
        }
        self.asked.insert(key.clone(), Asked { number: place, turn, place, video, begun: false });
        true
    }

    /// The first of those on the screen now, from the top.
    pub fn next(&mut self, video: bool) -> Option<(Key, u64)> {
        let waits = self.asked.iter_mut().filter(|(_, a)| !a.begun && a.video == video);
        let (key, asked) = waits.max_by_key(|(_, a)| (a.turn, Reverse(a.place)))?;
        asked.begun = true;
        Some((key.clone(), asked.number))
    }

    /// One is made. False: its file changed since, or is gone, so it isn't to be shown.
    pub fn done(&mut self, key: &Key, number: u64) -> bool {
        let wanted = self.asked.get(key).is_some_and(|a| a.number == number);
        if wanted {
            self.asked.remove(key);
        }
        wanted
    }

    /// The file changed: one that is being made still shows what was there before.
    pub fn forget(&mut self, path: &str) {
        self.asked.retain(|(_, of), _| of != path);
    }

    /// Nobody looks any more.
    pub fn stop(&mut self) {
        self.asked.retain(|_, a| a.begun);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: usize) -> Key {
        (420, format!("{n}.png"))
    }

    fn draw(queue: &mut Queue, tiles: std::ops::Range<usize>) {
        queue.begin();
        tiles.for_each(|n| {
            queue.ask(&key(n), false);
        });
    }

    /// After a fast scroll the ones on the screen are made at once, from the top, and those passed on the way
    /// aren't made until they're on the screen again.
    #[test]
    fn those_on_the_screen_come_first() {
        let mut queue = Queue::default();
        draw(&mut queue, 0..4);
        let begun = queue.next(false).unwrap();
        assert_eq!(begun.0, key(0));
        for top in 1..100 {
            draw(&mut queue, top..top + 4);
        }
        assert_eq!(queue.next(false).unwrap().0, key(99));
        draw(&mut queue, 99..103);
        let made: Vec<_> = std::iter::from_fn(|| queue.next(false)).map(|(key, _)| key).collect();
        assert_eq!(made, [key(100), key(101), key(102)]);
        assert!(queue.done(&begun.0, begun.1), "one that was begun is still of use");
        draw(&mut queue, 0..2);
        assert_eq!(queue.next(false).unwrap().0, key(0), "asked for again");
    }

    #[test]
    fn a_hidden_window_waits_for_none() {
        let mut queue = Queue::default();
        draw(&mut queue, 0..3);
        queue.ask(&key(9), true);
        let begun = queue.next(false).unwrap();
        queue.stop();
        assert!(queue.next(false).is_none() && queue.next(true).is_none());
        assert!(queue.done(&begun.0, begun.1));
        assert!(queue.ask(&key(1), false));
    }

    /// One from before a change is thrown away, also when the new one was begun or is there already.
    #[test]
    fn one_from_before_a_change_is_not_shown() {
        let mut queue = Queue::default();
        draw(&mut queue, 0..1);
        let (key, old) = queue.next(false).unwrap();
        queue.forget(&key.1);
        assert!(!queue.done(&key, old));
        assert!(queue.ask(&key, false) && !queue.ask(&key, false));
        let (_, new) = queue.next(false).unwrap();
        assert!(!queue.done(&key, old) && queue.done(&key, new) && !queue.done(&key, new));
    }

    /// Videos have a thread of their own.
    #[test]
    fn videos_and_pictures_wait_apart() {
        let mut queue = Queue::default();
        queue.ask(&key(1), true);
        assert!(queue.next(false).is_none());
        assert_eq!(queue.next(true).unwrap().0, key(1));
        assert!(!queue.ask(&key(1), true) && queue.next(true).is_none(), "only once");
    }
}

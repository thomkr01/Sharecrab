//! Where the person has been, so "back" (mouse button, Esc, Alt+Left, the Back button) returns to
//! what was seen before the last click, and "forward" the other way.

pub struct Nav<T> {
    back: Vec<T>,
    forward: Vec<T>,
}

impl<T> Default for Nav<T> {
    fn default() -> Self {
        Nav { back: Vec::new(), forward: Vec::new() }
    }
}

/// How many steps are kept.
const MOST: usize = 50;

impl<T> Nav<T> {
    /// Something new is about to be shown; `from` is what's seen now.
    pub fn leave(&mut self, from: T) {
        self.back.push(from);
        if self.back.len() > MOST {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// What Back would show.
    pub fn previous(&self) -> Option<&T> {
        self.back.last()
    }

    /// Forget places that can't be shown any more.
    pub fn keep(&mut self, mut ok: impl FnMut(&T) -> bool) {
        self.back.retain(|t| ok(t));
        self.forward.retain(|t| ok(t));
    }

    /// One step back; `now` can be returned to with `forward`.
    pub fn back(&mut self, now: T) -> Option<T> {
        let to = self.back.pop()?;
        self.forward.push(now);
        Some(to)
    }

    pub fn forward(&mut self, now: T) -> Option<T> {
        let to = self.forward.pop()?;
        self.back.push(now);
        Some(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward() {
        let mut n = Nav::default();
        assert_eq!(n.back("home"), None);
        n.leave("home"); // to stats
        n.leave("stats"); // to stats with a filter
        assert_eq!(n.previous(), Some(&"stats"));
        assert_eq!(n.back("filtered"), Some("stats"));
        assert_eq!(n.back("stats"), Some("home"));
        assert_eq!(n.forward("home"), Some("stats"));
        assert_eq!(n.forward("stats"), Some("filtered"));
        assert_eq!(n.back("filtered"), Some("stats"));
        // Going somewhere new: nothing to go forward to.
        n.leave("stats");
        assert_eq!(n.forward("history"), None);
        n.keep(|t| *t != "stats");
        assert_eq!(n.back("history"), Some("home"));
        for i in 0..80 {
            n.leave(if i < 79 { "old" } else { "new" });
        }
        assert_eq!((n.back.len(), n.previous()), (MOST, Some(&"new")), "the oldest steps go, not the newest");
    }
}

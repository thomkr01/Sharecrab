//! The person's own uploaders: the one in use and the saved ones, so that none is lost when another comes in.

use super::{Service, Settings, Uploader};

/// This uploader, with the first number behind its name that makes it free.
fn numbered(new: Uploader, taken: impl Fn(&Uploader) -> bool) -> Uploader {
    let named = |n| if n == 1 { new.clone() } else { Uploader { name: format!("{} {n}", new.name), ..new.clone() } };
    (1..).map(named).find(|u| !taken(u)).unwrap_or_default()
}

impl Settings {
    /// The custom uploader in use was edited: its entry among the saved ones follows, so another one
    /// can be picked and this one again without losing it.
    pub fn keep_uploader(&mut self, before: &Uploader) {
        if self.uploader == *before {
            return;
        }
        let listed = self.custom_uploaders.contains(&self.uploader);
        let list = &mut self.custom_uploaders;
        if listed {
            // Another one came in: one that was only typed goes into the list.
            if !before.request_url.is_empty() && !list.contains(before) {
                let typed = numbered(before.clone(), |u| list.iter().any(|other| other.name == u.name));
                list.push(typed);
            }
        } else if let Some(at) = list.iter().position(|u| u == before) {
            list[at] = self.uploader.clone();
        }
    }

    /// One from a file goes into the list and is used from now on. Another one that has its name stays: this one gets
    /// a number behind it.
    pub fn add_uploader(&mut self, new: Uploader) {
        let typed = Some(&self.uploader).filter(|u| !u.request_url.is_empty());
        let new = numbered(new, |u| self.custom_uploaders.iter().chain(typed).any(|other| other.name == u.name && other != u));
        if !self.custom_uploaders.contains(&new) {
            self.custom_uploaders.push(new.clone());
        }
        (self.uploader, self.service) = (new, Service::Custom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Editing the uploader in use edits its saved entry; picking another one edits nothing.
    #[test]
    fn the_saved_uploader_follows() {
        fn named(name: &str) -> Uploader {
            Uploader { name: name.into(), ..Default::default() }
        }
        let mut s = Settings { uploader: named("a"), custom_uploaders: vec![named("a"), named("b")], ..Default::default() };
        let mut change = |f: fn(&mut Settings)| {
            let before = s.uploader.clone();
            f(&mut s);
            s.keep_uploader(&before);
            s.custom_uploaders.iter().map(|u| format!("{} {}", u.name, u.request_url)).collect::<Vec<_>>()
        };
        assert_eq!(change(|s| s.uploader.request_url = "x".into()), ["a x", "b "]);
        assert_eq!(change(|s| s.uploader.name = "c".into()), ["c x", "b "]);
        assert_eq!(change(|s| s.uploader = s.custom_uploaders[1].clone()), ["c x", "b "]);
        assert_eq!(change(|s| s.uploader.request_url = "y".into()), ["c x", "b y"]);
        // One that was only typed stays when another is brought in.
        assert_eq!(change(|s| s.custom_uploaders.clear()), Vec::<String>::new());
        assert_eq!(change(|s| (s.uploader, s.custom_uploaders) = (named("n"), vec![named("n")])), ["n ", "b y"]);
    }

    /// An uploader from a file takes the place of no other one, also not of one that was only typed.
    #[test]
    fn an_uploader_from_a_file_replaces_none() {
        let of = |name: &str, url: &str| Uploader { name: name.into(), request_url: url.into(), ..Default::default() };
        let mut s = Settings { uploader: of("a", "typed"), custom_uploaders: vec![of("b", "kept")], ..Default::default() };
        let mut change = |f: &dyn Fn(&mut Settings)| {
            let before = s.uploader.clone();
            f(&mut s);
            s.keep_uploader(&before);
            (s.uploader.name.clone(), s.custom_uploaders.iter().map(|u| format!("{} {}", u.name, u.request_url)).collect::<Vec<_>>())
        };
        assert_eq!(change(&|s| s.add_uploader(of("a", "file"))), ("a 2".into(), ["b kept", "a 2 file", "a typed"].map(String::from).to_vec()));
        // The same file once more is the same uploader.
        assert_eq!(change(&|s| s.add_uploader(of("a", "file"))).1.len(), 3);
        assert_eq!(change(&|s| s.add_uploader(of("b", "kept"))), ("b".into(), ["b kept", "a 2 file", "a typed"].map(String::from).to_vec()));
        // One that is typed and has the name of another for a while changes only itself.
        let mut s = Settings { uploader: of("typed", "new"), custom_uploaders: vec![of("b", "kept")], ..Default::default() };
        for change in [|s: &mut Settings| s.uploader.name = "b".into(), |s: &mut Settings| s.uploader.request_url = "newer".into()] {
            let before = s.uploader.clone();
            change(&mut s);
            s.keep_uploader(&before);
        }
        assert_eq!(s.custom_uploaders, [of("b", "kept")]);
    }
}

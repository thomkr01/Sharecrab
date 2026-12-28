//! What settings of an earlier version get when this one reads them.

use super::{leads_to_own_screenshots, text_hotkey, Hotkey, Service, Settings};
use std::path::Path;

impl Settings {
    /// Settings as they were in a file with this `text`. True when any changed.
    /// `free`: whether these keys can be had.
    pub fn bring_up_to_date(&mut self, text: &str, free: impl Fn(&Hotkey) -> bool) -> bool {
        // Settings saved before services existed: keep a custom uploader that was set up.
        if !text.contains("\"service\"") && !self.uploader.request_url.is_empty() {
            self.service = Service::Custom;
        }
        // Two rows with the same keys can't both work (the second looked "taken by another
        // program"): keep the first, leave the later one without a key to pick.
        let mut changed = self.clear_duplicate_hotkeys();
        // The update switches as a mix no choice of "When an update is found" covers (download on,
        // notify off): the choice they show, so it does what it says.
        let before = (self.notify_update, self.auto_download_update, self.auto_install_update);
        self.set_update_when(self.update_when());
        changed |= before != (self.notify_update, self.auto_download_update, self.auto_install_update);
        // A screenshots folder that is only a link to Sharecrab's own (ShareX's old folder, left as
        // a link when its files moved over): use Sharecrab's own path.
        if !self.screenshots_folder.is_empty() && leads_to_own_screenshots(Path::new(self.screenshots_folder.trim())) {
            self.screenshots_folder.clear();
            changed = true;
        }
        // Settings saved while big screenshots became JPEGs by default: keep them lossless now,
        // once (a later choice to switch it back on stays).
        // An MP4 recording also made an animated WebP beside it, which looked like a second (GIF)
        // recording: off once; switching it on again in Recording settings stays.
        if !self.exact_copy_default_off {
            self.exact_copy = false;
            self.exact_copy_default_off = true;
            changed = true;
        }
        if !self.bitrate_restored {
            if self.native_bitrate_kbps == 6_000 {
                self.native_bitrate_kbps = 10_000;
            }
            self.bitrate_restored = true;
            changed = true;
        }
        if !self.lossless_default_applied {
            self.auto_jpeg = false;
            self.lossless_default_applied = true;
            changed = true;
        }
        changed |= self.turn_gradients_off();
        changed |= self.read_own_language();
        changed |= self.name_the_program();
        changed |= self.add_text_hotkey(free);
        changed
    }

    /// Icons have one colour unless gradients are switched on: settings saved before that get it
    /// once, also those with gradients on.
    fn turn_gradients_off(&mut self) -> bool {
        if std::mem::replace(&mut self.gradients_off_applied, true) {
            return false;
        }
        self.gradients = false;
        true
    }

    /// Text was read as English unless another language was chosen: settings saved before that get the languages of
    /// the system once.
    fn read_own_language(&mut self) -> bool {
        if std::mem::replace(&mut self.own_language_applied, true) {
            return false;
        }
        if self.ocr_language == "en" {
            self.ocr_language.clear();
        }
        true
    }

    /// Settings saved before new file names began with the program get that once, unless the pattern
    /// was changed.
    fn name_the_program(&mut self) -> bool {
        if std::mem::replace(&mut self.program_in_name, true) {
            return false;
        }
        if self.name_pattern == "%ra{10}" {
            self.name_pattern = Settings::default().name_pattern;
        }
        true
    }

    /// Settings saved before the hotkey for reading text get it once, unless its keys are in use,
    /// here or in another program (`free` asks Windows).
    fn add_text_hotkey(&mut self, free: impl Fn(&Hotkey) -> bool) -> bool {
        if std::mem::replace(&mut self.text_hotkey_added, true) {
            return false;
        }
        let new = text_hotkey();
        if !self.hotkeys.iter().any(|h| h.combo() == new.combo()) && free(&new) {
            self.hotkeys.push(new);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::*;

    #[test]
    fn older_settings_get_the_text_hotkey_once() {
        let mut old: Settings = serde_json::from_str("{}").unwrap();
        old.hotkeys = vec![Hotkey::new(Action::Region, true, false, false, VK_SNAPSHOT)];
        assert!(old.add_text_hotkey(|_| true));
        assert_eq!(old.hotkeys.iter().map(|h| h.action).collect::<Vec<_>>(), [Action::Region, Action::Ocr]);
        // Removed later, it stays away.
        old.hotkeys.pop();
        assert!(!old.add_text_hotkey(|_| true));
        assert_eq!(old.hotkeys.len(), 1);
        // Keys that already do something else keep doing it.
        old.hotkeys = vec![Hotkey::new(Action::Region, true, true, false, VK_SNAPSHOT)];
        old.text_hotkey_added = false;
        old.add_text_hotkey(|_| true);
        assert_eq!(old.hotkeys.len(), 1);
        // Nor are keys taken that another program has.
        old.hotkeys.clear();
        old.text_hotkey_added = false;
        old.add_text_hotkey(|_| false);
        assert!(old.hotkeys.is_empty());
        assert!(default_hotkeys().iter().any(|h| h.action == Action::Ocr) && Settings::default().text_hotkey_added);
    }

    #[test]
    fn older_settings_name_the_program_once() {
        let new = Settings::default().name_pattern;
        for (before, after) in [("%ra{10}", new.as_str()), ("%y_%ra{10}", "%y_%ra{10}"), ("", "")] {
            let mut s: Settings = serde_json::from_str(&format!(r#"{{"name_pattern": "{before}"}}"#)).unwrap();
            assert!(s.name_the_program());
            assert_eq!(s.name_pattern, after);
            // Put back by hand, it stays.
            s.name_pattern = "%ra{10}".into();
            assert!(!s.name_the_program());
            assert_eq!(s.name_pattern, "%ra{10}");
        }
        assert!(!Settings::default().name_the_program());
    }

    #[test]
    fn gradients_go_off_once() {
        let read = |file: &str| serde_json::from_str::<Settings>(file).unwrap();
        // A new file.
        let mut new = Settings::default();
        assert!(!new.gradients && !new.turn_gradients_off());
        // Older files, with them on and from before the switch.
        for file in [r#"{"gradients": true}"#, "{}"] {
            let mut old = read(file);
            assert!(old.turn_gradients_off());
            assert!(!old.gradients);
            // Switched on again, saved and read: they stay.
            old.gradients = true;
            let mut again = read(&serde_json::to_string(&old).unwrap());
            assert!(!again.turn_gradients_off() && again.gradients);
        }
        // An older backup leaves the choice made here; a newer one brings its own.
        for on in [false, true] {
            let here = Settings { gradients: on, ..Default::default() };
            let mut old = Settings::restored(r#"{"gradients": true}"#, &here).unwrap().0;
            assert!(old.gradients == on && !old.turn_gradients_off());
            let mut newer = Settings { gradients: !on, ..Default::default() };
            newer = Settings::restored(&serde_json::to_string(&newer).unwrap(), &here).unwrap().0;
            assert_eq!(newer.gradients, !on);
        }
    }

    #[test]
    fn text_is_read_in_the_languages_of_the_system_once() {
        let read = |file: &str| serde_json::from_str::<Settings>(file).unwrap();
        for (kept, now) in [("en", ""), ("nb", "nb"), ("", "")] {
            let mut old = read(&format!(r#"{{"ocr_language": "{kept}"}}"#));
            assert!(old.read_own_language());
            assert_eq!(old.ocr_language, now);
            // English chosen after that stays.
            old.ocr_language = "en".into();
            let mut again = read(&serde_json::to_string(&old).unwrap());
            assert!(!again.read_own_language() && again.ocr_language == "en");
        }
        assert!(!Settings::default().read_own_language());
    }

    #[test]
    fn older_settings_become_lossless() {
        let old: Settings = serde_json::from_str(r#"{"auto_jpeg": true}"#).unwrap();
        assert!(!old.lossless_default_applied);
        assert!(Settings::default().lossless_default_applied);
        assert!(!Settings::default().auto_jpeg);
    }
}

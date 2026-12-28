//! Settings from a file: a backup, or another program's. What they may change here, and what stays as it is on this PC.

use crate::hosts::Service;
use crate::settings::{Action, Hotkey, Settings, Uploader};
use crate::shares::ShareService;

impl Settings {
    /// The kind of video, frame rates, quality and GIF settings back to how they started.
    pub fn reset_recording(&mut self) {
        let d = Settings::default();
        self.video_codec = d.video_codec;
        self.record_fps = d.record_fps;
        self.auto_bitrate = d.auto_bitrate;
        self.video_quality = d.video_quality;
        self.native_bitrate_kbps = d.native_bitrate_kbps;
        self.gif_fps = d.gif_fps;
        self.gif_dither = d.gif_dither;
        self.gif_width = d.gif_width;
        self.gif_smaller = d.gif_smaller;
    }

    /// The settings in a backup, to take the place of `here`: what an older backup doesn't know stays as it is on
    /// this PC. Also gives what was switched off (`only_as_in`).
    pub fn restored(text: &str, here: &Settings) -> serde_json::Result<(Settings, Vec<String>)> {
        let mut file: serde_json::Value = serde_json::from_str(text)?;
        let held = |s: Settings| crate::newer::value(&s.for_file());
        let (old, new, here_now) = (held(Settings::parse("{}")?)?, held(Settings::default())?, held(here.clone())?);
        if let (Some(file), serde_json::Value::Object(here)) = (file.as_object_mut(), here_now) {
            for (name, value) in here {
                // (Where an older file means something else than a new one, `bring_up_to_date` sees to it.)
                if !file.contains_key(&name) && old.get(&name) == new.get(&name) {
                    file.insert(name, value);
                }
            }
        }
        let mut s = Settings::parse(&file.to_string())?;
        // Its gradients are from before they were off for everybody.
        if !std::mem::replace(&mut s.gradients_off_applied, true) {
            s.gradients = here.gradients;
        }
        // (Now, as the next start would take back what is chosen until then. The keys here are free for it: they are
        // this program's.)
        s.install_only_what_is_downloaded(text);
        // (Not opened when it is on another computer.)
        let folder = s.folder_as_in(here);
        // Replay's hotkey from here doesn't take the keys of another one.
        let used: Vec<_> = s.hotkeys.iter().filter(|h| h.action != Action::SaveReplay).map(Hotkey::combo).collect();
        s.hotkeys.iter_mut().filter(|h| h.action == Action::SaveReplay && used.contains(&h.combo())).for_each(|h| h.key = 0);
        s.bring_up_to_date(text, |new| here.hotkeys.iter().any(|h| h.combo() == new.combo()));
        let mut off = s.keep_from(here);
        off.extend(folder);
        Ok((s, off))
    }

    pub fn keep_from(&mut self, here: &Settings) -> Vec<String> {
        // Answered questions stay answered, and what was set up once on this PC isn't set up again.
        self.sharex_import_asked = true;
        self.sharex_files_missing = here.sharex_files_missing;
        self.sharex_folders_away = here.sharex_folders_away.clone();
        (self.autostart_listed, self.print_screen_claimed) = (here.autostart_listed, here.print_screen_claimed);
        self.search_pictures &= here.search_pictures;
        // (The system knows of the viewer only when it is switched on here.)
        self.internal_viewer = here.internal_viewer;
        // (Fewer would delete some that are kept here.)
        if here.backup_cleanup {
            self.backup_keep = self.backup_keep.max(here.backup_keep);
        }
        if self.editor_format.is_empty() {
            self.editor_format = here.editor_format.clone();
        }
        self.only_as_in(here)
    }

    /// A folder for captures on another computer is left out: each capture would go there. Gives the line about it.
    fn folder_as_in(&mut self, here: &Settings) -> Option<String> {
        let folder = self.screenshots_folder.trim_start().replace('/', r"\");
        // (Or one of another system: "D:\Shots" would be a folder beside the program on Linux.)
        let elsewhere = !folder.is_empty() && !std::path::Path::new(self.screenshots_folder.trim()).is_absolute();
        let left_out = self.screenshots_folder != here.screenshots_folder && (elsewhere || [r"\\", r"\??\"].iter().any(|net| folder.starts_with(net)));
        left_out.then(|| {
            let theirs = std::mem::replace(&mut self.screenshots_folder, here.screenshots_folder.clone());
            format!("The screenshots folder ({theirs}): choose it in Settings › Files and folders.")
        })
    }

    /// Settings from a file can be somebody else's. What starts, sends, records or deletes something by itself
    /// is on only if it is here already. Captures and links go by themselves only to where they go from here, and
    /// the AI key only to the service here. Gives a line for each thing left out, with where to set it.
    pub fn only_as_in(&mut self, here: &Settings) -> Vec<String> {
        let mut off = Vec::new();
        for a in self.actions.iter_mut().filter(|a| a.enabled) {
            a.enabled = here.actions.iter().any(|h| h.enabled && (&h.program, &h.args) == (&a.program, &a.args));
            if !a.enabled {
                off.push(format!("The action \"{}\" ({}): switch it on in Settings › After capture.", a.name, a.program));
            }
        }
        // (Uploads that wait for an answer here don't go by themselves.)
        let asks = |s: &Settings| [s.before_upload_window, s.after_capture_window, s.quick_task_menu];
        let asked = self.before_upload_window || asks(self).iter().zip(asks(here)).all(|(file, here)| *file >= here);
        if self.upload_image && !(here.upload_image && self.uploads_to() == here.uploads_to() && asked) {
            self.upload_image = false;
            // Switched on again, they ask as before.
            [self.before_upload_window, self.after_capture_window, self.quick_task_menu] = std::array::from_fn(|n| asks(self)[n] || asks(here)[n]);
            off.push(format!("Upload every capture after it's taken ({}): switch it on in Settings › Destinations.", self.service.label()));
        }
        if self.share_url && !(here.share_url && self.shares_to() == here.shares_to()) {
            self.share_url = false;
            off.push(format!("Share the link with {}: tick it in the After upload tasks menu.", self.share_service.label()));
        }
        if here.record_mic.trim().is_empty() && !self.record_mic.trim().is_empty() {
            self.set_record_mic(String::new());
            off.push("The microphone, in recordings and replay: choose it in Settings › Screen recording.".into());
        }
        for (on, on_here, what) in [
            (&mut self.run_actions, here.run_actions, "Run other programs (actions): tick it in the After capture tasks menu."),
            (&mut self.print_image, here.print_image, "Print: tick it in the After capture tasks menu."),
            (&mut self.analyze_image, here.analyze_image, "Analyse the picture (AI): tick it in the After capture tasks menu."),
            (&mut self.delete_after_upload, here.delete_after_upload, "Delete the file after uploading: tick it in the After capture tasks menu."),
            (&mut self.shorten_url, here.shorten_url, "Shorten URL (is.gd): tick it in the After upload tasks menu."),
            (&mut self.replay, here.replay, "Replay: switch it on in Settings › Screen recording."),
            (&mut self.replay_all_screens, here.replay_all_screens, "All screens in replay: choose it in Settings › Screen recording."),
            (&mut self.replay_mic, here.replay_mic, "The microphone in replay: tick it in Settings › Screen recording."),
            (&mut self.record_desktop_audio, here.record_desktop_audio, "Record desktop sound: switch it on in Settings › Screen recording."),
            (&mut self.webcam, here.webcam, "The webcam in recordings: switch it on in Settings › Screen recording."),
            (&mut self.backup_cleanup, here.backup_cleanup, "Clean up old weekly backups: switch it on in Settings › Log and backups."),
        ] {
            // (Only what this computer shows is named.)
            let shown = crate::sys::shows(what.split(':').next().unwrap_or_default());
            if std::mem::replace(on, *on && on_here) && !on_here && shown {
                off.push(what.into());
            }
        }
        off.extend(self.folder_as_in(here));
        // (The AI key here is for the service here.)
        if self.ai_endpoint != here.ai_endpoint {
            let theirs = std::mem::replace(&mut self.ai_endpoint, here.ai_endpoint.clone());
            off.push(format!("The address of the AI service ({theirs}): enter it in Settings › Text reading."));
        }
        if self.ffmpeg_path != here.ffmpeg_path {
            let theirs = std::mem::replace(&mut self.ffmpeg_path, here.ffmpeg_path.clone());
            // (Empty: found by itself.)
            if !theirs.is_empty() && crate::sys::shows("ffmpeg") {
                off.push(format!("The place of ffmpeg ({theirs}): choose it in Settings › Screen recording."));
            }
        }
        off
    }

    /// Who gets the uploads: the service, and what of the settings chooses an account or a server there.
    fn uploads_to(&self) -> (Service, Option<&Uploader>, &str) {
        let (uploader, account) = match self.service {
            Service::Custom => (Some(&self.uploader), ""),
            // (What Imgur refuses goes to Catbox.)
            Service::Catbox | Service::Imgur => (None, self.catbox_userhash.trim()),
            Service::Vgyme => (None, self.vgyme_user_key.trim()),
            // (The sign-in isn't in the settings: it is this PC's.)
            Service::Litterbox | Service::Uguu | Service::Dropbox | Service::OneDrive | Service::GoogleDrive => (None, ""),
        };
        (self.service, uploader, account)
    }

    /// The same for shared links.
    fn shares_to(&self) -> (ShareService, Option<&str>) {
        (self.share_service, self.share_service.info().asks.map(|asks| (asks.get)(self)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{default_hotkeys, ExternalAction, DEFAULT_MIC};

    /// What an older version didn't know isn't in its backup, and stays as it is here.
    #[test]
    fn an_older_backup_leaves_newer_settings() {
        let mut here = Settings { hotkeys: default_hotkeys(), saved_themes: vec!["{}".into()], saved_glasses: vec!["{}".into()], jpeg_quality: 70, ..Default::default() };
        here.set_replay(true, |_| true);
        let keys = here.hotkeys.iter().find(|h| h.action == Action::SaveReplay).unwrap().clone();
        let own = Hotkey { action: Action::Region, ..keys.clone() };
        let mut file = serde_json::json!({ "jpeg_quality": 61, "hotkeys": [] });
        let read = |file: &serde_json::Value| Settings::restored(&file.to_string(), &here).unwrap().0;
        let s = read(&file);
        assert_eq!((s.jpeg_quality, s.replay, &s.saved_themes, &s.saved_glasses), (61, true, &here.saved_themes, &here.saved_glasses));
        assert_eq!(s.hotkeys, [keys, crate::settings::text_hotkey()]);
        // It's brought up to date as an older file is.
        assert!(s.text_hotkey_added && s.lossless_default_applied);
        file["hotkeys"] = serde_json::json!([own]);
        file["saved_themes"] = serde_json::json!([]);
        let s = read(&file);
        assert!(s.saved_themes.is_empty());
        assert_eq!(s.hotkeys.iter().map(|h| (h.action, h.key != 0)).collect::<Vec<_>>().into_iter().filter(|h| h.1).collect::<Vec<_>>(), [(Action::Region, true), (Action::Ocr, true)]);
        // Also when replay's hotkey is above it here.
        let first = Settings { hotkeys: vec![here.hotkeys.iter().find(|h| h.action == Action::SaveReplay).unwrap().clone()], ..here.clone() };
        file["hotkeys"] = serde_json::json!([Hotkey { action: Action::Fullscreen, ctrl: !own.ctrl, ..own.clone() }, own]);
        let s = Settings::restored(&file.to_string(), &first).unwrap().0;
        assert!(s.hotkeys.contains(&own), "{:?}", s.hotkeys);
    }

    /// Whoever made the backup doesn't choose which programs run here, or where captures and keys go.
    #[test]
    fn a_backup_switches_nothing_risky_on() {
        let action = |program: &str| ExternalAction { program: program.into(), enabled: true, ..Default::default() };
        let mine = Settings { run_actions: true, actions: vec![action("mine")], upload_image: true, share_url: true, ..Default::default() };
        let mut s = mine.clone();
        assert!(s.keep_from(&mine).is_empty(), "one's own backup changes nothing");
        (s.ffmpeg_path, s.ai_endpoint) = ("theirs".into(), "https://theirs.example".into());
        let off = s.keep_from(&mine);
        assert!(off[0].contains("https://theirs.example") && off[0].contains("Settings › Text reading"));
        assert_eq!(off.len(), 1 + crate::sys::shows("ffmpeg") as usize);
        assert!(s.actions[0].enabled && s.upload_image && s.share_url);
        assert_eq!((&s.ffmpeg_path, &s.ai_endpoint), (&mine.ffmpeg_path, &mine.ai_endpoint));

        s.actions.extend([action("theirs"), action("another")]);
        (s.service, s.uploader.request_url) = (Service::Custom, "https://theirs.example".into());
        (s.share_service, s.share_custom) = (ShareService::Custom, "theirs".into());
        let off = s.keep_from(&mine);
        // Each one is named, with where it is switched on.
        for (line, (what, place)) in off.iter().zip([("theirs", "Settings › After capture"), ("another", "Settings › After capture"), ("every capture", "Settings › Destinations"), ("Share the link", "After upload tasks")]) {
            assert!(line.contains(what) && line.contains(place), "{line}");
        }
        assert_eq!(off.len(), 4);
        assert_eq!(s.actions.iter().map(|a| a.enabled).collect::<Vec<_>>(), [true, false, false]);
        assert!(!s.upload_image && !s.share_url);
    }

    /// What is off here stays off, also when it would go to the same place, and each one is named.
    #[test]
    fn a_backup_leaves_off_what_is_off_here() {
        let on = |s: &Settings| [s.upload_image, s.share_url, s.run_actions, s.print_image, s.analyze_image, s.delete_after_upload, s.shorten_url, s.replay, s.replay_all_screens, s.replay_mic, s.webcam, !s.record_mic.is_empty(), s.record_desktop_audio, s.backup_cleanup, !s.screenshots_folder.is_empty()];
        let all = Settings {
            upload_image: true,
            share_url: true,
            run_actions: true,
            print_image: true,
            analyze_image: true,
            delete_after_upload: true,
            shorten_url: true,
            replay: true,
            replay_all_screens: true,
            replay_mic: true,
            webcam: true,
            record_mic: DEFAULT_MIC.into(),
            record_desktop_audio: true,
            backup_cleanup: true,
            screenshots_folder: r"\\theirs\shots".into(),
            ..Default::default()
        };
        let text = serde_json::to_string(&all.clone().for_file()).unwrap();
        // One's own changes nothing.
        let (own, off) = Settings::restored(&text, &all).unwrap();
        assert!(off.is_empty() && on(&own) == [true; 15], "{off:?}");
        let here = Settings { autostart_listed: true, print_screen_claimed: true, record_desktop_audio: false, ..Default::default() };
        let (theirs, off) = Settings::restored(&text, &here).unwrap();
        assert_eq!(on(&theirs), [false; 15]);
        // (The microphone is one line, for recordings and replay.)
        assert_eq!(off.len(), 13 + crate::sys::shows("Print") as usize, "{off:?}");
        assert!(off.iter().all(|line| line.contains("Settings › ") || line.contains(" tasks menu")), "{off:?}");
        // Answered here already: Sharecrab doesn't add itself to what starts with the desktop again.
        assert!(theirs.autostart_listed && theirs.print_screen_claimed);
        // Asked about here, in any way: it isn't sent without a question, also when it is switched on again.
        let asks: [fn(&mut Settings) -> &mut bool; 3] = [|s| &mut s.before_upload_window, |s| &mut s.after_capture_window, |s| &mut s.quick_task_menu];
        for ask in asks {
            let mut asking = all.clone();
            *ask(&mut asking) = true;
            let mut file = all.clone();
            assert_eq!(file.only_as_in(&asking).len(), 1);
            assert!(!file.upload_image && *ask(&mut file));
            // Asked about in both, or only in the file.
            assert!(asking.clone().only_as_in(&asking).is_empty() && asking.only_as_in(&all).is_empty());
        }
        for net in [r"\/theirs\shots", "/\\theirs/shots", "//theirs/shots", r"\??\UNC\theirs\shots"] {
            let mut file = Settings { screenshots_folder: net.into(), ..Default::default() };
            assert!(file.only_as_in(&here).len() == 1 && file.screenshots_folder.is_empty(), "{net}");
        }
        // A folder of this computer comes along.
        let (own, other) = if cfg!(windows) { (r"C:\pictures", "/pictures") } else { ("/pictures", r"C:\pictures") };
        let mut local = Settings { screenshots_folder: own.into(), ..Default::default() };
        assert!(local.only_as_in(&here).is_empty() && local.screenshots_folder == own);
        // One of the other system has no place here.
        let mut file = Settings { screenshots_folder: other.into(), ..Default::default() };
        assert!(file.only_as_in(&here).len() == 1 && file.screenshots_folder.is_empty());
    }

    /// What a file from somebody else must not bring along: a value there, and the one here that has to stay.
    fn risky() -> Vec<(&'static str, serde_json::Value, serde_json::Value)> {
        use serde_json::json;
        let action = |program: &str, enabled: bool| json!([ExternalAction { program: program.into(), enabled, ..Default::default() }]);
        let switches = [
            "analyze_image", "backup_cleanup", "delete_after_upload", "print_image", "record_desktop_audio", "replay", "replay_all_screens", "replay_mic", "run_actions", "search_pictures", "share_url", "shorten_url",
            "upload_image", "webcam",
        ];
        let mut all: Vec<_> = switches.into_iter().map(|name| (name, json!(true), json!(false))).collect();
        all.extend([
            ("actions", action("theirs", true), action("theirs", false)),
            ("ai_endpoint", json!("https://theirs.example"), json!("https://mine.example")),
            ("backup_keep", json!(1), json!(30)),
            ("ffmpeg_path", json!("theirs"), json!("mine")),
            ("record_mic", json!("theirs"), json!("")),
            ("screenshots_folder", json!(r"\\theirs\shots"), json!("/mine")),
        ]);
        all
    }

    /// What may come along, for one reason each.
    const HARMLESS: &[(&str, &[&str])] = &[
        ("how Sharecrab looks", &[
            "dark_theme", "colour_theme", "custom_theme", "saved_themes", "gradients", "colour_blind", "glass", "glass_kind", "glass_tone", "glass_solid", "own_glass", "saved_glasses", "sharp_gallery",
            "stats_pinned", "stats_hidden", "stats_columns", "toolbar_actions", "toolbar_open", "toolbar_place",
        ]),
        ("what a capture or recording looks like, or where it is taken", &[
            "image_format", "jpeg_quality", "auto_jpeg", "auto_jpeg_kb", "auto_jpeg_quality", "fast_png", "shrink_png", "show_cursor", "capture_delay_secs", "auto_capture_secs", "auto_capture_last_region",
            "last_region", "custom_region", "window_transparent", "scroll_yourself", "beautify_image", "beautify_pad", "beautify_radius", "beautify_colours", "add_effects", "effect", "effect_strength",
            "record_fps", "gif_fps", "gif_dither", "gif_width", "gif_smaller", "video_codec", "native_bitrate_kbps", "auto_bitrate", "video_quality", "hdr_mode", "exact_copy", "record_cursor", "record_highlight", "record_bar",
            "record_delay_secs", "record_length_secs", "replay_seconds", "audio_wav_files", "mic_volume", "desktop_volume",
        ]),
        ("only counts when the webcam is on", &["webcam_device", "webcam_corner", "webcam_round", "webcam_width", "webcam_margin", "webcam_mirror"]),
        ("a name for a file or folder, without the signs that lead out of the folder", &["name_pattern", "name_pattern_window", "subfolder_pattern"]),
        ("stays on this computer: a file, a copy, a window or a message", &[
            "save_image", "copy_image", "copy_file", "copy_file_path", "copy_folder_path", "copy_url", "open_folder", "open_editor", "pin_to_screen", "save_as_dialog", "play_sound", "show_qr", "scan_qr",
            "do_ocr", "save_thumbnail", "thumbnail_width", "quick_task_menu", "after_capture_window", "before_upload_window", "after_upload_window", "show_notification", "toast_preview", "internal_viewer",
            "editor_format", "editor_guides", "editor_recent_colors", "editor_favorite_colors", "editor_style", "ocr_language", "ocr_scale", "ocr_single_line", "ocr_auto_copy", "never_leave_fullscreen", "close_to_tray",
            "start_in_tray", "told_about_tray", "at_next_start", "disable_logging",
        ]),
        ("starts nothing before a key is pressed", &["hotkeys", "replay_rows", "replay_buttons"]),
        ("opens only the link that the person's own upload gave", &["open_url"]),
        ("where uploads and links go: nothing goes there by itself while `upload_image` and `share_url` are held back", &[
            "service", "uploader", "custom_uploaders", "imgur_client_id", "imgur_unofficial", "catbox_userhash", "litterbox_time", "vgyme_user_key", "dropbox_app_key", "onedrive_client_id",
            "gdrive_client_id", "gdrive_client_secret", "share_service", "share_custom", "pushbullet_token",
        ]),
        ("what the AI is asked: it goes only to the address that is here", &["ai_model", "ai_prompt"]),
        ("a model is only read, and only for the background remover", &["bg_model", "bg_gpu"]),
        ("updates come only from Sharecrab's own project (`updates::repository`)", &[
            "update_repo", "auto_check_update", "check_prerelease", "auto_download_update", "auto_install_update", "notify_update", "update_installed", "update_failed", "after_update_window",
            "after_update_page", "shutter_next",
        ]),
        ("the person is asked before the helper is set up", &["admin_keys", "admin_keys_asked"]),
        ("what was done once stays done, and here `keep_from` decides", &[
            "gradients_off_applied", "own_language_applied", "lossless_default_applied", "text_hotkey_added", "exact_copy_default_off", "replay_hotkey_added", "bitrate_restored", "program_in_name", "sharex_import_asked",
            "sharex_files_missing", "sharex_folders_away", "autostart_listed", "print_screen_claimed",
        ]),
    ];

    /// A setting that sends, records, deletes or starts something came along in a backup of somebody else, because
    /// nobody had thought of it here. So each one is named, and what is named as risky is tried.
    #[test]
    fn each_setting_is_known_as_risky_or_harmless() {
        let all = serde_json::to_value(Settings::default()).unwrap();
        let mut named: Vec<&str> = risky().iter().map(|(name, ..)| *name).chain(HARMLESS.iter().flat_map(|(_, names)| names.iter().copied())).collect();
        named.sort_unstable();
        let twice: Vec<_> = named.windows(2).filter(|two| two[0] == two[1]).collect();
        assert!(twice.is_empty(), "named twice: {twice:?}");
        let new: Vec<_> = all.as_object().unwrap().keys().filter(|name| !named.contains(&name.as_str())).collect();
        assert!(new.is_empty(), "{new:?}: can it send, record, delete or start something? Then leave it out in `only_as_in`, and add it to `risky`. If not, add it to `HARMLESS`.");
        let gone: Vec<_> = named.iter().filter(|name| all.get(**name).is_none()).collect();
        assert!(gone.is_empty(), "no settings any more: {gone:?}");

        for (name, theirs, mine) in risky() {
            let with = |value: &serde_json::Value| {
                let mut all = all.clone();
                all[name] = value.clone();
                serde_json::from_value::<Settings>(all).unwrap()
            };
            let mut here = with(&mine);
            // (How many backups are kept matters only where old ones are removed.)
            here.backup_cleanup |= name == "backup_keep";
            let (restored, _) = Settings::restored(&serde_json::to_string(&with(&theirs)).unwrap(), &here).unwrap();
            assert_eq!(serde_json::to_value(&restored).unwrap()[name], mine, "{name} came along from another computer");
        }
    }

    /// One's own older backup: only what the chosen service uses counts.
    #[test]
    fn a_backup_keeps_uploading_to_the_same_place() {
        let theirs = Uploader { request_url: "https://theirs.example".into(), ..Default::default() };
        let stays = |service: Service, change: fn(&mut Settings)| {
            let here = Settings { service, upload_image: true, uploader: theirs.clone(), ..Default::default() };
            let mut s = here.clone();
            change(&mut s);
            let off = s.keep_from(&here);
            assert_eq!(off.is_empty(), s.upload_image, "{off:?}");
            s.upload_image
        };
        let (server, hash, key): (fn(&mut Settings), fn(&mut Settings), fn(&mut Settings)) =
            (|s| s.uploader = Uploader::default(), |s| s.catbox_userhash = "theirs".into(), |s| s.vgyme_user_key = "theirs".into());
        assert_eq!(Service::ALL.map(|v| stays(v, server)), Service::ALL.map(|v| v != Service::Custom));
        assert_eq!(Service::ALL.map(|v| stays(v, hash)), Service::ALL.map(|v| ![Service::Catbox, Service::Imgur].contains(&v)));
        assert_eq!(Service::ALL.map(|v| stays(v, key)), Service::ALL.map(|v| v != Service::Vgyme));
        assert!(!stays(Service::Uguu, |s| s.service = Service::Litterbox));
        // Links: another one's address of the custom service matters only where that is chosen.
        let shares = |share_service| {
            let here = Settings { share_service, share_url: true, ..Default::default() };
            let mut s = Settings { share_custom: "theirs".into(), ..here.clone() };
            s.keep_from(&here);
            s.share_url
        };
        // What is off here stays off, also to the same place.
        let here = Settings::default();
        let mut s = Settings { upload_image: true, share_url: true, ..here.clone() };
        assert_eq!((s.keep_from(&here).len(), s.upload_image, s.share_url), (2, false, false));
        assert!(shares(ShareService::Email) && shares(ShareService::Pushbullet) && !shares(ShareService::Custom));
    }

    /// What was chosen after an old backup came back stays at the next start.
    #[test]
    fn an_old_backup_is_up_to_date_at_once() {
        let old = r#"{"ocr_language": "en", "name_pattern": "%ra{10}", "exact_copy": true, "hotkeys": []}"#;
        let here = Settings { hotkeys: default_hotkeys(), ..Default::default() };
        let mut s = Settings::restored(old, &here).unwrap().0;
        assert_eq!((s.ocr_language.as_str(), s.exact_copy, &s.name_pattern), ("", false, &here.name_pattern));
        assert!(s.hotkeys.iter().any(|h| h.action == Action::Ocr));
        (s.ocr_language, s.exact_copy) = ("en".into(), true);
        s.hotkeys.clear();
        let text = serde_json::to_string(&s.for_file()).unwrap();
        let mut next = Settings::parse(&text).unwrap();
        assert!(!next.bring_up_to_date(&text, |_| true));
        assert!(next.ocr_language == "en" && next.exact_copy && next.hotkeys.is_empty());
        // The old address of one's own uploads isn't used for what goes by itself.
        let theirs = r#"{"upload_image": true, "uploader": {"request_url": "https://theirs.example"}}"#;
        assert!(!Settings::restored(theirs, &Settings { upload_image: true, ..here }).unwrap().0.upload_image);
    }

    /// A backup from a copy that wasn't installed doesn't switch these on again.
    #[test]
    fn a_backup_leaves_what_was_set_up_on_this_pc() {
        for (there, here) in [(false, true), (true, false)] {
            let with = |on| Settings { autostart_listed: on, print_screen_claimed: on, backup_cleanup: true, backup_keep: if on { 30 } else { 5 }, ..Default::default() };
            let text = serde_json::to_string(&with(there).for_file()).unwrap();
            let s = Settings::restored(&text, &with(here)).unwrap().0;
            assert_eq!((s.autostart_listed, s.print_screen_claimed, s.backup_keep), (here, here, 30));
        }
    }

    /// A new setting of videos or GIFs is reset too: it's found by its name.
    #[test]
    fn reset_brings_back_each_recording_option() {
        let own = |name: &str| ["video", "gif", "fps", "bitrate", "codec"].iter().any(|of| name.contains(of));
        // (Not options of a recording: a note of what was done once.)
        const OTHER: [&str; 1] = ["bitrate_restored"];
        let start = crate::newer::value(&Settings::default()).unwrap();
        let mut changed = start.clone();
        let mut names = Vec::new();
        for (name, value) in changed.as_object_mut().unwrap().iter_mut().filter(|(name, _)| own(name) && !OTHER.contains(&name.as_str())) {
            names.push(name.clone());
            *value = match &*value {
                serde_json::Value::Bool(on) => (!on).into(),
                serde_json::Value::Number(n) => (n.as_u64().unwrap() + 1).into(),
                serde_json::Value::String(s) if s == crate::settings::H264 => crate::settings::H265.into(),
                serde_json::Value::String(_) => "none".into(),
                other => panic!("{name}: how is {other} changed? Say it here"),
            };
        }
        assert!(names.len() > 6, "{names:?}");
        let mut settings: Settings = serde_json::from_value(changed.clone()).unwrap();
        let before = crate::newer::value(&settings).unwrap();
        // (Linux has one kind of video.)
        let same: Vec<_> = names.iter().filter(|name| before[*name] == start[*name] && (cfg!(windows) || *name != "video_codec")).collect();
        assert!(same.is_empty(), "these didn't change, so nothing is proved: {same:?}");
        settings.reset_recording();
        let after = crate::newer::value(&settings).unwrap();
        let left: Vec<_> = names.iter().filter(|name| after[*name] != start[*name]).collect();
        assert!(left.is_empty(), "put these into `reset_recording`, or into OTHER when they are none of its options: {left:?}");
    }
}

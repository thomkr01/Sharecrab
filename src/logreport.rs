//! The debug report: what helps to find a problem, for the person to copy or save.

/// A report to send along with a problem: the version and build, Windows, the screens, the
/// settings that shape what happens (no keys, passwords, tokens or folders) and the log's last
/// lines. Nothing is sent by itself; the person copies or saves it.
pub fn report(s: &crate::settings::Settings) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let _ = writeln!(o, "Sharecrab debug report");
    let _ = writeln!(o, "=====================");
    let _ = writeln!(o, "Version: {} ({}){}{}", crate::updates::shown_version(), if cfg!(debug_assertions) { "test build" } else { "release build" },
        option_env!("SHARECRAB_COMMIT").filter(|c| !c.is_empty()).map(|c| format!(", commit {c}")).unwrap_or_default(),
        option_env!("SHARECRAB_BUILT").filter(|c| !c.is_empty()).map(|c| format!(", built {c}")).unwrap_or_default());
    let _ = writeln!(o, "Installed copy: {}", if crate::install::is_installed_copy() { "yes" } else { "no (run from elsewhere)" });
    let _ = writeln!(o, "{}: {}", if cfg!(windows) { "Windows" } else { "System" }, crate::os::pc::name());
    {
        let screens = crate::capture::monitor_list();
        let _ = writeln!(o, "Screens: {}", screens.len());
        for (i, (r, dpi)) in screens.iter().enumerate() {
            let _ = writeln!(o, "  {}: {}x{} at ({}, {}), scale {}%", i + 1, r.w, r.h, r.x, r.y, dpi * 100 / 96);
        }
    }
    let _ = writeln!(o, "Report made: {}", crate::naming::now().text());
    let _ = writeln!(o);
    let _ = writeln!(o, "Settings that matter");
    let _ = writeln!(o, "  Picture format: {:?}, JPEG quality {}, shrink PNGs {}, fast PNG {}", s.image_format, s.jpeg_quality, s.shrink_png, s.fast_png);
    let _ = writeln!(o, "  Capture: pointer {}, delay {} s, never leave fullscreen {}, see-through windows {}", s.show_cursor, s.capture_delay_secs, s.never_leave_fullscreen, s.window_transparent);
    let _ = writeln!(o, "  After capture: copy picture {}, save {}, upload {}, copy file {}, copy path {}, editor {}, pin {}, toast {}", s.copy_image, s.save_image, s.upload_image, s.copy_file, s.copy_file_path, s.open_editor, s.pin_to_screen, s.toast_preview);
    let _ = writeln!(o, "  Recording: {}, {} fps, auto bitrate {}, exact copy {}, desktop sound {}, microphone {}, webcam {}", crate::settings::codec_label(&s.video_codec), s.record_fps, s.auto_bitrate, s.exact_copy, s.record_desktop_audio, !s.record_mic.is_empty(), s.webcam);
    let _ = writeln!(o, "  Upload to: {:?}", s.service);
    let _ = writeln!(o, "  Updates: check {}, download {}, test versions {}", s.auto_check_update, s.auto_download_update, s.check_prerelease);
    let _ = writeln!(o, "  Screenshots folder: {}", if s.screenshots_folder.trim().is_empty() { "the default" } else { "chosen" });
    let _ = writeln!(o, "  Hotkeys:");
    for k in &s.hotkeys {
        let _ = writeln!(o, "    {} = {}", k.text(), k.action.label());
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "Log (last lines)");
    for l in crate::applog::last_lines(300) {
        // (Lines of an earlier version have the names still.)
        let _ = writeln!(o, "  {}", crate::applog::without_names(&l));
    }
    o
}

#[cfg(test)]
mod tests {
    /// The debug report says what matters and keeps secrets and folders out.
    #[test]
    fn report_keeps_secrets_out() {
        let mut s = crate::settings::Settings::default();
        s.pushbullet_token = "SECRET-PUSH-TOKEN".into();
        s.imgur_client_id = "SECRET-IMGUR-ID".into();
        s.catbox_userhash = "SECRET-CATBOX-HASH".into();
        s.screenshots_folder = r"C:\Users\Someone\Private".into();
        let r = super::report(&s);
        assert!(r.contains("Sharecrab debug report") && r.contains(if cfg!(windows) { "Windows:" } else { "System:" }) && r.contains("Hotkeys:"), "{r}");
        for secret in ["SECRET-PUSH-TOKEN", "SECRET-IMGUR-ID", "SECRET-CATBOX-HASH", r"C:\Users\Someone\Private"] {
            assert!(!r.contains(secret), "{secret} leaked");
        }
    }
}

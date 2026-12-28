//! Screen recording, webcam, sound and GIF settings.

use super::*;
use super::super::connected::instead;
use crate::hardware::{Hardware, Here};

// ------------------------------------------------------------- screen recording

/// Choose one of these words; what's kept is the word, what's shown is its label.
pub(super) fn choose(cx: &Context<App>, id: &'static str, all: Vec<(String, String)>, now: &str, set: impl Fn(&mut Settings, String) + 'static) -> Drop {
    let at = all.iter().position(|(v, _)| v == now);
    let (values, labels): (Vec<String>, Vec<String>) = all.into_iter().unzip();
    let choice = dropdown(id, labels, at, App::put(cx, move |s, i: usize| set(s, values[i].clone())));
    // (One that isn't there now, such as an unplugged microphone, is named as it's kept.)
    if at.is_none() { choice.says(now.to_string()) } else { choice }
}

pub(super) fn named(v: &str, label: &str) -> (String, String) {
    (v.to_string(), label.to_string())
}

/// A label with its control beside it, the controls under each other.
pub(super) fn line(label: &'static str, wide: f32, inner: impl IntoElement) -> Div {
    setsearch::setting(label, "", row().relative().child(text(label).flex_none().w(px(wide))).child(div().flex_1().min_w_0().child(inner)))
}

pub(super) fn recording_part(s: &Settings, here: &Here, wake: &crate::icons::Wake, cx: &mut Context<App>) -> Div {
    let has_ffmpeg = crate::sys::can_have(crate::sys::Depends::Ffmpeg);
    let found = if has_ffmpeg { crate::convert::found_ffmpeg(&s.ffmpeg_path, { let wake = wake.clone(); move || wake.wake() }) } else { None };
    let ff_sub = match &found {
        None => "Only for AV1 in the video converter, when the graphics card can't make it.".to_string(),
        Some(Some(p)) => format!("Only for AV1 in the video converter, when the graphics card can't make it. Using {}", p.display()),
        Some(None) => "Only for AV1 in the video converter, when the graphics card can't make it. Not found: install it (winget install ffmpeg) or choose ffmpeg.exe.".to_string(),
    };
    let wake = wake.clone();
    let mut codec_sub = "H.264 plays everywhere. H.265 looks better at the same size, but some browsers and apps can't play it.".to_string();
    if crate::mf::H265.ask(move || wake.wake()).is_some_and(|by| by.is_none_or(|name| name.contains("software"))) {
        codec_sub += " Without a graphics card that makes H.265, as on this PC, H.264 gives the better picture.";
    }
    let codec = row().children(settings::RECORDS.iter().map(|&c| pick(cx, settings::codec_label(c), s.video_codec == c, move |s| s.video_codec = c.into())));
    let browse = App::on(cx, |_, _, cx| {
        ask(cx, || rfd::FileDialog::new().add_filter("ffmpeg", &crate::sys::files::kinds(&["exe"])).pick_file(), |app, f, cx| app.edit(cx, |s| s.ffmpeg_path = f.display().to_string()));
    });
    let ffmpeg = row()
        .child(field("ffmpeg-path", s.ffmpeg_path.clone(), App::put(cx, |s, v| s.ffmpeg_path = v)).hint("found automatically").width(160.0))
        .child(btn("Browse…").click(browse));
    const RATES: [u32; 3] = [24, 30, 60];
    let rates = row().children(RATES.map(|n| pick(cx, format!("{n} FPS"), s.record_fps == n, move |s| s.record_fps = n)));
    // An imported setting can have another one.
    let rate_sub = if RATES.contains(&s.record_fps) { "Pictures a second in videos. More is smoother and makes bigger files.".to_string() } else { format!("Pictures a second in videos. Now {}.", s.record_fps) };
    let delay = num("record-delay", s.record_delay_secs as f64, 0.0..=60.0, App::put(cx, |s, v: f64| s.record_delay_secs = v as u32)).fmt(|v| if v < 1.0 { "right away".into() } else { format!("{v:.0} s") });
    let length = num("record-length", s.record_length_secs as f64, 0.0..=86_400.0, App::put(cx, |s, v: f64| s.record_length_secs = v as u32)).fmt(|v| if v < 1.0 { "never".into() } else { format!("{v:.0} s") });
    let hdr = crate::gpu::HdrMode::ALL;
    let hdr_mode = dropdown("hdr", hdr.iter().map(|m| m.label()), hdr.iter().position(|m| *m == s.hdr_mode), App::put(cx, move |s, i: usize| s.hdr_mode = hdr[i])).width(200.0);
    div()
        // (With one kind there's nothing to choose.)
        .when(settings::RECORDS.len() > 1, |d| d.child(card("\u{E714}", crate::sys::Depends::VideoKind.name(), &codec_sub, codec).children(instead(Hardware::H265, s, here))))
        .child(card("\u{E916}", "Frame rate", &rate_sub, rates))
        .child(video_quality(s, cx))
        .child(heading("While recording"))
        .child(toggle(cx, "record-cursor", "\u{E962}", crate::sys::Depends::ShowPointer.name(), "In recordings.", s.record_cursor, |s, v| s.record_cursor = v))
        .child(toggle(cx, "record-highlight", "\u{E7B3}", crate::sys::Depends::HighlightPointer.name(), crate::sys::words::RECORDING_RING, s.record_highlight, |s, v| s.record_highlight = v))
        .child(toggle(cx, "record-bar", "\u{E769}", crate::sys::Depends::RecordingBar.name(), crate::sys::words::RECORDING_BAR, s.record_bar, |s, v| s.record_bar = v))
        .child(card("\u{E916}", "Start after", "A countdown before recording starts.", delay.boxed()))
        .child(card("\u{E71A}", "Stop by itself after", "Recordings end on their own after this long.", length.boxed()))
        .child(card("\u{E706}", crate::sys::Depends::HdrScreens.name(), "How an HDR screen's highlights become a normal video's colours.", hdr_mode).when(crate::sys::can_have(crate::sys::Depends::HdrScreens), |d| d.children(instead(Hardware::HdrScreen, s, here))))
        .child(toggle(cx, "exact-copy", "\u{E91B}", "Exact copy", "Also keep each recording as an animated .webp beside it, every pixel 0 of 255 off (no sound; not for fullscreen games).", s.exact_copy, |s, v| s.exact_copy = v))
        .child(heading("Replay"))
        .child(replay_cards(s, cx))
        .child(heading("Webcam"))
        .child(webcam_cards(s, here, cx))
        .child(heading("Sound"))
        .child(sound_cards(s, here, cx))
        .child(heading("GIF"))
        .child(gif_cards(s, cx))
        // (Its heading stands over this one card.)
        .when(has_ffmpeg, |d| d.child(heading("Video converter")).child(card("\u{E8B7}", crate::sys::Depends::Ffmpeg.name(), &ff_sub, ffmpeg)))
}

/// The last seconds of the screens, kept to save them afterwards.
pub(super) fn replay_cards(s: &Settings, cx: &mut Context<App>) -> Div {
    let keys = match s.hotkeys.iter().find(|h| h.action == Action::SaveReplay) {
        Some(h) if h.key != 0 => Some(h.text()),
        // (They are added when it's first switched on.)
        None if !s.replay_hotkey_added => Some(settings::replay_hotkey().text()),
        _ => None,
    };
    // (Without hotkeys, a key of the desktop is bound to the command.)
    let command = crate::sys::no_hotkeys().filter(|_| crate::sys::offers(Action::SaveReplay)).and(Action::SaveReplay.info().command);
    let keys = command.map(|c| c.1.to_string()).or(keys);
    let saves = keys.map_or("Choose keys to save them in Settings \u{203A} Hotkeys.".into(), |k| format!("{k} saves them."));
    // (With one screen there is nothing to choose. The choice stays for when there are more.)
    let several = crate::sys::replay::screens().len() > 1;
    let what = match (several, s.replay_all_screens) {
        (true, true) => "all your screens, a video for each,",
        (true, false) => "your main screen",
        (false, _) => "your screen",
    };
    let sub = format!("Keeps the last seconds of {what} and the PC's sound in memory. {saves} Uses up to {} MB.{}", crate::native::replay_megabytes(s), crate::sys::replay::note());
    let lengths = wrap().children([(15, "15 s"), (30, "30 s"), (60, "1 minute")].map(|(n, label)| pick(cx, label, s.replay_seconds == n, move |s| s.replay_seconds = n)));
    let screens = several.then(|| wrap().children([(false, "Main screen"), (true, "All screens")].map(|(all, label)| pick(cx, label, s.replay_all_screens == all, move |s| s.replay_all_screens = all))));
    let on = toggle(cx, "replay", "\u{E81C}", "Replay", &sub, s.replay, |s, on| s.set_replay(on, crate::native::hotkey_free));
    div().child(on.child(col().mt(px(SPACE_M)).pl(px(CARD_INDENT)).gap(px(SPACE_S)).children(screens).child(lengths)))
}

/// The quality of recordings: fitted to the recording, or up to a bitrate of the person.
pub(super) fn video_quality(s: &Settings, cx: &mut Context<App>) -> Div {
    let m = crate::capture::cursor_monitor();
    let sub = if s.auto_bitrate {
        format!("Fitted to the recording; this screen at {} frames: up to {} kbps.{}", s.record_fps, settings::quality_bitrate_kbps(m.w, m.h, s.record_fps, s.video_quality), words::VIDEO_MAKER)
    } else {
        format!("Up to this bitrate (the original's: 10000 kbps).{}", words::VIDEO_MAKER)
    };
    let auto = check("auto-bitrate", s.auto_bitrate, "Automatic", App::put(cx, |s, v| s.auto_bitrate = v)).tip("1080p at 30 frames 10,000 kbps, 1440p at 30 15,500, 1440p at 60 31,000, 4K at 60 70,000. Still or simple pictures use much less.");
    let mut body = wrap().child(auto);
    if s.auto_bitrate {
        for (i, (name, _, _, measured)) in settings::VIDEO_QUALITY.iter().enumerate() {
            body = body.child(pick(cx, *name, s.video_quality == i as u8, move |s| s.video_quality = i as u8).tip(format!("Measured: {measured}. Still or simple pictures use far less.")));
        }
    } else {
        body = body.child(num("native-bitrate", s.native_bitrate_kbps as f64, 500.0..=100_000.0, App::put(cx, |s, v: f64| s.native_bitrate_kbps = v as u32)).nudge(100.0).suffix(" kbps").boxed());
    }
    card_below("\u{E9D2}", "Quality", &sub, body)
}

pub(super) fn webcam_cards(s: &Settings, here: &Here, cx: &mut Context<App>) -> Div {
    let on = toggle(cx, "webcam", "\u{E714}", "Webcam in recordings", "In a corner of videos and GIFs.", s.webcam, |s, v| s.webcam = v);
    if !s.webcam {
        return on;
    }
    let mut all = vec![named("", "First camera")];
    all.extend(here.cameras.iter().flatten().map(|c| named(c, c)));
    let camera = choose(cx, "camera", all, &s.webcam_device, |s, v| s.webcam_device = v).width(150.0);
    let corners = wrap().children(crate::settings::Corner::ALL.map(|c| pick(cx, c.label(), s.webcam_corner == c, move |s| s.webcam_corner = c)));
    let shape = wrap()
        .child(pick(cx, "Rectangle", !s.webcam_round, |s| s.webcam_round = false))
        .child(pick(cx, "Circle", s.webcam_round, |s| s.webcam_round = true))
        .child(check("webcam-mirror", s.webcam_mirror, "Mirrored", App::put(cx, |s, v| s.webcam_mirror = v)));
    let size = num("webcam-width", s.webcam_width as f64, 5.0..=100.0, App::put(cx, |s, v: f64| s.webcam_width = v as u32)).suffix(" % of the width").slider(114.0);
    let edge = num("webcam-margin", s.webcam_margin as f64, 0.0..=500.0, App::put(cx, |s, v: f64| s.webcam_margin = v as u32)).suffix(" px").boxed();
    let wide = 130.0;
    let options = col()
        .ml(px(SPACE_M))
        .pl(px(SPACE_L))
        .border_l_1()
        .border_color(pal().sep)
        .child(line("Camera", wide, camera))
        .child(line("Where", wide, corners))
        .child(line("Shape", wide, shape))
        .child(line("Size", wide, size))
        .child(line("Distance to the edge", wide, row().child(edge)));
    on.children(instead(Hardware::Camera, s, here)).child(div().mt(px(SPACE_M)).pl(px(CARD_INDENT)).child(options))
}

pub(super) fn sound_cards(s: &Settings, here: &Here, cx: &mut Context<App>) -> Div {
    // Replay keeps the desktop sound whatever recordings take.
    let desktop = (s.record_desktop_audio || s.replay).then(|| {
        let n = num("desktop-volume", s.desktop_volume as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.desktop_volume = v as u32)).log().suffix(" %");
        card("\u{E767}", "Desktop volume", "How loud the desktop sound is in recordings and replay.", side(n))
    });
    let mut all = vec![named("", "None"), named(settings::DEFAULT_MIC, words::OWN_MIC)];
    all.extend(here.microphones.iter().flatten().map(|m| named(m, m)));
    let mic = choose(cx, "mic", all, &s.record_mic, |s, v| s.set_record_mic(v)).width(260.0);
    let microphone = wrap().child("Microphone").child(mic).children((s.record_mic.is_empty() && here.microphones.as_ref().is_some_and(Vec::is_empty)).then(|| weak("none connected")));
    let volume = (!s.record_mic.is_empty()).then(|| {
        let n = num("mic-volume", s.mic_volume as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.mic_volume = v as u32)).log().suffix(" %");
        row().child(n.slider(114.0)).child("volume")
    });
    // Greyed out without a microphone.
    let chosen = !s.record_mic.is_empty();
    let replay = check("replay-mic", chosen && s.replay_mic, "Also in replay", App::put(cx, |s, v| {
        if !s.record_mic.is_empty() {
            s.replay_mic = v;
        }
    }))
    .when(!chosen, |d| d.opacity(0.4).cursor_default());
    let replay = wrap().child(replay).child(small("Replay then listens as long as it is on."));
    // Only with a sound to save.
    let wav = App::put(cx, |s, v| {
        if s.record_desktop_audio || !s.record_mic.is_empty() {
            s.audio_wav_files = v;
        }
    });
    div()
        .child(toggle(cx, "desktop-sound", "\u{E767}", "Record desktop sound", "What the computer plays, in recordings. Replay always keeps it.", s.record_desktop_audio, |s, v| s.record_desktop_audio = v).children(instead(Hardware::Speakers, s, here)))
        .children(desktop)
        .child(card_below("\u{E720}", "Microphone", crate::movie::by_kind("In recordings, heard with the desktop sound. The MP4 also keeps each on its own track, to change later.", "In recordings, mixed with the desktop sound."), col().gap(px(SPACE_S)).child(microphone).children(volume).child(replay)).children(instead(Hardware::Microphone, s, here)))
        .child(card_switch("wav-files", "\u{E74E}", "Each sound as its own file too", "Saved as .wav beside the recording. GIFs have no sound.", s.audio_wav_files, wav))
}

pub(super) fn gif_cards(s: &Settings, cx: &mut Context<App>) -> Div {
    let fps = num("gif-fps", s.gif_fps as f64, 1.0..=crate::pace::MOST_RATE.into(), App::put(cx, |s, v: f64| s.gif_fps = v as u32)).suffix(" fps").boxed();
    let widths = wrap().children([(1280, "1280"), (960, "960"), (0, "Original")].map(|(width, label)| pick(cx, label, s.gif_width == width, move |s| s.gif_width = width)));
    let reset = App::put(cx, |s, ()| s.reset_recording());
    div()
        .child(card("\u{E916}", "Frame rate", "Pictures a second in GIFs.", fps))
        .child(card("\u{E740}", "Width", "GIFs are at most this wide. A smaller area keeps its size.", widths))
        .child(toggle(cx, "gif-dither", "\u{E71E}", "Dithering", "Mixes the colours between a GIF's 256 with a fine pattern.", !s.plain_gifs(), |s, v| s.gif_dither = if v { Settings::default().gif_dither } else { "none".into() }))
        .child(toggle(cx, "gif-smaller", "\u{E74E}", "Smaller GIF files", "About a third to a half smaller. Colours can be a little off.", s.gif_smaller, |s, v| s.gif_smaller = v))
        .child(card("\u{E72C}", "Reset recording options", "The kind of video, frame rates, quality and GIF settings back to how they started.", btn("Reset").click(move |w, cx| reset((), w, cx))))
}

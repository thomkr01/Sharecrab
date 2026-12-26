//! What the tray says on every system: the lines of its menu, its tip, and the message about a new
//! version. Each system shows them its own way.

use crate::settings::{Action, Hotkey};

/// What a line of the menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    Action(Action),
    /// Switches replay on (true) or off: the other way than the line shows, whatever it is by then.
    Replay(bool),
    /// Ends Sharecrab, also while a capture is busy.
    Exit,
}

pub struct Line {
    pub text: &'static str,
    /// The keys that do the same.
    pub keys: Option<String>,
    /// For a switch: whether it's on.
    pub on: Option<bool>,
    pub does: Does,
}

/// What the lines depend on.
#[derive(Clone, Copy, Default)]
pub struct Now {
    pub auto_capture: bool,
    pub recording: bool,
    /// None: the recording can't be paused now.
    pub paused: Option<bool>,
    pub replay: bool,
    /// Replay hears the microphone.
    pub listens: bool,
}

/// The menu's lines, in groups with a gap between them. `hotkeys`: as they are set. `offers`: what works here.
pub fn lines(now: Now, hotkeys: &[Hotkey], offers: impl Fn(Action) -> bool) -> Vec<Vec<Line>> {
    let line = |action: Action, text| {
        let keys = hotkeys.iter().find(|h| h.key != 0 && h.action == action).map(|h| h.text().replace(" + ", "+"));
        offers(action).then_some(Line { text, keys, on: None, does: Does::Action(action) })
    };
    let capture = vec![
        line(Action::Region, "Capture region"),
        line(Action::DrawRegion, Action::DrawRegion.label()),
        line(Action::Fullscreen, "Capture entire screen"),
        line(Action::ActiveWindow, Action::ActiveWindow.label()),
        line(Action::LastRegion, "Capture last region"),
        line(Action::Ocr, "Capture text (OCR)"),
        line(Action::ColorPicker, "Screen colour picker"),
        line(Action::AutoCapture, if now.auto_capture { "Stop auto capture" } else { "Start auto capture" }),
    ];
    let mut record = if now.recording {
        vec![
            line(Action::StopRecording, "Stop screen recording"),
            now.paused.and_then(|paused| line(Action::PauseRecording, if paused { "Resume screen recording" } else { "Pause screen recording" })),
            line(Action::AbortRecording, "Throw the recording away"),
        ]
    } else {
        vec![line(Action::RecordVideo, "Screen recording"), line(Action::RecordGif, "Screen recording (GIF)")]
    };
    let replay = if now.listens { "Replay on, microphone listening" } else { "Replay" };
    record.push(offers(Action::SaveReplay).then_some(Line { text: replay, keys: None, on: Some(now.replay), does: Does::Replay(!now.replay) }));
    let rest = vec![
        line(Action::UploadClipboard, "Upload from clipboard"),
        line(Action::OpenScreenshotsFolder, "Screenshots folder"),
        line(Action::OpenMainWindow, "Open main window"),
    ];
    let exit = vec![Some(Line { text: "Exit", keys: None, on: None, does: Does::Exit })];
    let groups = [capture, record, rest, exit].into_iter().map(|g| g.into_iter().flatten().collect::<Vec<_>>());
    groups.filter(|g| !g.is_empty()).collect()
}

/// What the icon says under the pointer. An empty one says nothing; a recording comes before the rest.
pub fn tip(recording: &str, replay: &str, update: &str) -> String {
    let rest = [replay, update].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    let says = if recording.is_empty() { &rest } else { recording };
    if says.is_empty() { crate::APP_NAME.into() } else { format!("{} \u{2014} {says}", crate::APP_NAME) }
}

pub fn recording_tip(paused: bool, game: bool, mic: bool) -> String {
    let what = match (paused, game) {
        (true, _) => "recording paused",
        (false, true) => "recording the game",
        (false, false) => "recording",
    };
    // (It's open during a pause too.)
    let mic = if mic { ", microphone on" } else { "" };
    let how = match (paused, game) {
        (true, _) => "",
        (false, true) => " (press the hotkey again to stop)",
        (false, false) => " (click tray menu to stop)",
    };
    format!("{what}{mic}{how}")
}

/// The tip about a new version. `ready`: it's downloaded, else only found.
pub fn update_tip(version: &str, ready: bool) -> String {
    format!("update {version} {}", if ready { "ready" } else { "available" })
}

/// The title and the text of the message about it.
pub fn update_message(version: &str, ready: bool) -> (String, &'static str) {
    let name = crate::APP_NAME;
    if ready {
        (format!("{name} {version} is downloaded"), "Click to install it when it suits you.")
    } else {
        (format!("A new {name}: {version}"), "Click to see it, then Download and install.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(now: Now) -> Vec<&'static str> {
        lines(now, &[], crate::sys::offers).iter().flatten().map(|l| l.text).collect()
    }

    #[test]
    fn lines_follow_what_runs() {
        assert!(texts(Now::default()).contains(&"Start auto capture"));
        assert!(texts(Now { auto_capture: true, ..Default::default() }).contains(&"Stop auto capture"));
        let recording = Now { recording: true, ..Default::default() };
        if crate::sys::offers(Action::RecordVideo) {
            assert!(texts(Now::default()).contains(&"Screen recording"));
            assert!(texts(recording).contains(&"Stop screen recording") && !texts(recording).contains(&"Screen recording"));
            assert!(!texts(recording).iter().any(|t| t.starts_with("Pause")));
            assert!(texts(Now { paused: Some(true), ..recording }).contains(&"Resume screen recording"));
            assert!(texts(Now { listens: true, ..recording }).contains(&"Replay on, microphone listening"));
        }
        assert_eq!(texts(recording).last(), Some(&"Exit"));
    }

    #[test]
    fn a_line_names_its_keys() {
        let s = crate::settings::Settings::default();
        let all = lines(Now::default(), &s.hotkeys, crate::sys::offers);
        let region = all.iter().flatten().find(|l| l.does == Does::Action(Action::Region)).unwrap();
        let set = s.hotkeys.iter().find(|h| h.key != 0 && h.action == Action::Region).map(|h| h.text().replace(" + ", "+"));
        assert_eq!(region.keys, set);
    }

    /// The tip of a recording says when the microphone is open, also during a pause.
    #[test]
    fn a_recording_says_its_microphone() {
        assert_eq!(recording_tip(false, false, false), "recording (click tray menu to stop)");
        assert_eq!(recording_tip(false, false, true), "recording, microphone on (click tray menu to stop)");
        assert_eq!(recording_tip(false, true, true), "recording the game, microphone on (press the hotkey again to stop)");
        assert_eq!(recording_tip(true, false, true), "recording paused, microphone on");
    }

    /// A recording comes before the rest, which is told again after it.
    #[test]
    fn a_recording_hides_the_rest_for_now() {
        let name = crate::APP_NAME;
        let update = update_tip("9.9.9", true);
        assert_eq!(tip("", "", ""), name);
        assert_eq!(tip("", "Replay on: last 30 s", &update), format!("{name} \u{2014} Replay on: last 30 s\nupdate 9.9.9 ready"));
        assert_eq!(tip("recording", "Replay on: last 30 s", &update), format!("{name} \u{2014} recording"));
        assert_eq!(tip("", "", &update), format!("{name} \u{2014} update 9.9.9 ready"));
    }
}

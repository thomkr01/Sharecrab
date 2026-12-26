//! What Sharecrab can be asked to do: by a hotkey, the tray, the toolbar, a menu or a command. Each
//! action is one name in the list in kinds.rs and one row in the table here, with all there is to know
//! about it. Nothing else has to change for a new one, except the menus that shall show it.

use crate::actions as run;
pub use crate::kinds::Action;
use crate::movie::by_kind;
use crate::tasks::Shared;
use std::sync::Arc;

pub enum Label {
    Is(&'static str),
    /// Of the window that the person chooses, or of the active one. The desktop says which, and it can
    /// take a while to answer: only a label that is shown asks it.
    Window { chosen: &'static str, active: &'static str },
}

pub struct Info {
    pub label: Label,
    /// On the toolbar.
    pub icon: &'static str,
    /// What a key of the desktop is bound to where Sharecrab has no hotkeys of its own, and its
    /// place in the list of these (with room between them).
    pub command: Option<(u16, &'static str)>,
    pub needs: Needs,
    pub does: Does,
}

/// What the desktop has to let a program do for it. Windows lets it do everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    /// Film the screens.
    Film,
    /// And tell which window is active, or let the person choose one.
    FilmWindow,
    Window,
    /// Tell where the pointer is.
    Pointer,
    /// See and turn the page.
    Scroll,
    /// A clear window over the others.
    Clear,
    /// A mark around the pointer.
    Highlight,
    /// A window over the others.
    Over,
    /// Change the windows of others.
    KeepOnTop,
    TakeBorder,
}

#[derive(Clone, Copy)]
pub enum Does {
    /// Take the screen or a part of it. Waits out the delay, and nothing else is taken meanwhile.
    Take(Take),
    /// Record it. The same again stops it.
    Film { gif: bool, what: Filmed },
    /// Show a place in Sharecrab's window.
    Open(Place),
    /// Something that is over at once. (With whether it was asked for in the window.)
    Do(fn(&Arc<Shared>, bool)),
    /// The same, also while a capture is made: later would be too late.
    AtOnce(fn(&Arc<Shared>, bool)),
}

/// A capture, or something that is picked on the screen as it is now.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Screen,
    Monitor,
    Window,
    Region,
    /// And drawn on before it's taken.
    DrawRegion,
    /// Picked while the screen goes on.
    LiveRegion,
    LastRegion,
    FixedRegion,
    /// A long page.
    Scrolling,
    Text,
    Qr,
    /// To the AI.
    Analysis,
    Pin,
    Distance,
    Colour,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filmed {
    /// Picked first.
    Region,
    FixedRegion,
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    History,
    Gallery,
    Editor,
    Tools,
    VideoConverter,
    Borderless,
}

/// The icon of those that have none of their own.
const PLAIN: &str = "\u{E700}";

impl Action {
    /// Sharecrab's own ideas: ShareX has nothing like them.
    pub const OWN: [Action; 2] = [Action::SaveReplay, Action::DrawRegion];

    pub fn info(self) -> Info {
        use Needs::*;
        let row = |label, icon, command, needs, does| Info { label: Label::Is(label), icon, command, needs, does };
        let window = |chosen, active, info| Info { label: Label::Window { chosen, active }, ..info };
        let film = |label, icon, command, needs, gif, what| row(label, icon, Some(command), needs, Does::Film { gif, what });
        match self {
            Action::Region => row("Capture region", "\u{F407}", Some((0, "sharecrab --capture region")), Nothing, Does::Take(Take::Region)),
            Action::DrawRegion => row("Capture region and draw", "\u{E70F}", Some((5, "sharecrab --capture draw")), Nothing, Does::Take(Take::DrawRegion)),
            Action::Fullscreen => row("Capture entire screen", "\u{E7F4}", Some((10, "sharecrab --capture screen")), Nothing, Does::Take(Take::Screen)),
            Action::ActiveWindow => window("Capture a window that you choose", "Capture active window", row("", "\u{E737}", Some((40, "sharecrab --capture window")), Window, Does::Take(Take::Window))),
            Action::ActiveMonitor => row("Capture active monitor", "\u{E7F8}", Some((50, "sharecrab --capture monitor")), Pointer, Does::Take(Take::Monitor)),
            Action::LastRegion => row("Capture last region", "\u{E72C}", Some((30, "sharecrab --capture last-region")), Nothing, Does::Take(Take::LastRegion)),
            Action::CustomRegion => row("Capture the fixed region", PLAIN, None, Nothing, Does::Take(Take::FixedRegion)),
            Action::RegionLive => row("Capture region on the live screen (see-through)", "\u{F407}", Some((20, "sharecrab --capture live-region")), Clear, Does::Take(Take::LiveRegion)),
            Action::ScrollingCapture => row("Scrolling capture (long pages)", "\u{E8CB}", Some((60, "sharecrab --capture scrolling")), Scroll, Does::Take(Take::Scrolling)),
            Action::Ocr => row("Capture text (OCR)", "\u{E8D2}", Some((70, "sharecrab --capture text")), Nothing, Does::Take(Take::Text)),
            Action::QrScan => row("Read QR code from screen", "\u{ED14}", Some((80, "sharecrab --capture qr")), Nothing, Does::Take(Take::Qr)),
            Action::ColorPicker => row("Screen colour picker", "\u{E790}", Some((90, "sharecrab --capture colour")), Nothing, Does::Take(Take::Colour)),
            Action::Ruler => row("Screen ruler", "\u{ECC6}", None, Nothing, Does::Take(Take::Distance)),
            Action::AnalyzeImage => row("Analyse a part of the screen (AI)", "\u{E9D9}", None, Nothing, Does::Take(Take::Analysis)),
            Action::PinRegion => row("Pin a part of the screen", "\u{E718}", Some((200, "sharecrab --pin region")), Over, Does::Take(Take::Pin)),

            Action::RecordVideo => film(by_kind("Screen recording (MP4)", "Screen recording (WebM)"), "\u{E714}", (100, "sharecrab --capture video"), Film, false, Filmed::Region),
            Action::RecordGif => film("Screen recording (GIF)", "\u{E786}", (110, "sharecrab --capture gif"), Film, true, Filmed::Region),
            Action::RecordCustomRegion => film(by_kind("Record the fixed region (MP4)", "Record the fixed region (WebM)"), PLAIN, (120, "sharecrab --capture video-fixed"), Film, false, Filmed::FixedRegion),
            Action::RecordGifCustomRegion => film("Record the fixed region (GIF)", PLAIN, (130, "sharecrab --capture gif-fixed"), Film, true, Filmed::FixedRegion),
            Action::RecordActiveWindow => {
                let chosen = by_kind("Record a window that you choose (MP4)", "Record a window that you choose (WebM)");
                let active = by_kind("Record the active window (MP4)", "Record the active window (WebM)");
                window(chosen, active, film("", PLAIN, (140, "sharecrab --capture video-window"), FilmWindow, false, Filmed::Window))
            }
            Action::RecordGifActiveWindow => window("Record a window that you choose (GIF)", "Record the active window (GIF)", film("", PLAIN, (150, "sharecrab --capture gif-window"), FilmWindow, true, Filmed::Window)),
            Action::StopRecording => row("Stop screen recording", PLAIN, Some((160, "sharecrab --capture stop")), Film, Does::Do(run::stop_recording)),
            Action::PauseRecording => row("Pause / resume screen recording", PLAIN, Some((170, "sharecrab --capture pause")), Film, Does::Do(run::pause_recording)),
            Action::AbortRecording => row("Abort recording (throws the file away)", PLAIN, Some((180, "sharecrab --capture discard")), Film, Does::Do(run::abort_recording)),
            Action::SaveReplay => row("Save the replay (the last seconds)", "\u{E81C}", Some((190, "sharecrab --capture replay")), Film, Does::AtOnce(run::save_replay)),

            Action::UploadClipboard => row("Upload from clipboard", "\u{E898}", None, Nothing, Does::Do(run::upload_clipboard)),
            Action::ClipboardPreview => row("Upload from clipboard, shown first", "\u{E77F}", None, Nothing, Does::Do(run::preview_clipboard)),
            Action::UploadUrl => row("Upload from the copied link", PLAIN, None, Nothing, Does::Do(run::upload_copied_link)),
            Action::StopUploads => row("Stop all uploads", PLAIN, None, Nothing, Does::Do(run::stop_uploads)),

            Action::OpenMainWindow => row("Open main window", "\u{E80F}", None, Nothing, Does::Do(run::open_window)),
            Action::OpenScreenshotsFolder => row("Open screenshots folder", "\u{E8B7}", None, Nothing, Does::Do(run::open_folder)),
            Action::OpenHistory => row("Open history", PLAIN, None, Nothing, Does::Open(Place::History)),
            Action::OpenImageHistory => row("Open the gallery", PLAIN, None, Nothing, Does::Open(Place::Gallery)),
            Action::OpenEditor => row("Open the image editor", PLAIN, None, Nothing, Does::Open(Place::Editor)),
            Action::OpenTools => row("Open image and file tools", PLAIN, None, Nothing, Does::Open(Place::Tools)),
            Action::VideoConverter => row("Video converter", "\u{E8AB}", None, Nothing, Does::Open(Place::VideoConverter)),
            Action::BorderlessPicker => row("Choose windows to make borderless", PLAIN, None, TakeBorder, Does::Open(Place::Borderless)),

            Action::PinClipboard => row("Pin the copied picture to the screen", PLAIN, Some((210, "sharecrab --pin clipboard")), Over, Does::Do(run::pin_clipboard)),
            Action::ClosePins => row("Close all pinned pictures", PLAIN, Some((220, "sharecrab --pin none")), Over, Does::Do(run::close_pins)),
            Action::ActionsToolbar => row("Show / hide the actions toolbar", PLAIN, Some((230, "sharecrab --show toolbar")), Over, Does::Do(run::toggle_toolbar)),
            Action::RulerBar => row("Ruler bar on / off", "\u{ECC6}", Some((240, "sharecrab --show ruler")), Over, Does::Do(run::toggle_ruler)),
            Action::TrayMenu => row("Show the tray menu", PLAIN, Some((250, "sharecrab --show tray-menu")), Over, Does::Do(run::show_tray_menu)),
            Action::MouseHighlighter => row("Pointer highlighter on / off", PLAIN, Some((260, "sharecrab --show pointer")), Highlight, Does::Do(run::toggle_highlighter)),
            Action::MonitorTest => row("Monitor test", PLAIN, Some((270, "sharecrab --show monitor-test")), Nothing, Does::Do(run::test_monitor)),
            Action::TopMost => row("Keep the active window on top (on / off)", PLAIN, Some((280, "sharecrab --window on-top")), KeepOnTop, Does::Do(run::toggle_top_most)),
            Action::Borderless => row("Make the active window borderless (on / off)", PLAIN, Some((290, "sharecrab --window borderless")), TakeBorder, Does::Do(run::toggle_borderless)),

            Action::AutoCapture => row("Start / stop auto capture", PLAIN, None, Nothing, Does::Do(run::toggle_auto_capture)),
            Action::DisableHotkeys => row("Switch all other hotkeys off / on", PLAIN, None, Nothing, Does::Do(run::toggle_hotkeys)),
            Action::Exit => row("Exit Sharecrab", PLAIN, None, Nothing, Does::Do(run::exit)),
        }
    }

    pub fn label(self) -> &'static str {
        match self.info().label {
            Label::Is(label) => label,
            // (Only GNOME asks which window it shall be.)
            Label::Window { chosen, active } => if crate::sys::chooses_window() { chosen } else { active },
        }
    }
}

/// The commands and what each asks for, in the order they are shown.
pub fn commands() -> Vec<(&'static str, Action)> {
    let mut all: Vec<_> = Action::ALL.into_iter().filter_map(|a| Some((a.info().command?, a))).collect();
    all.sort_unstable_by_key(|c| c.0 .0);
    all.into_iter().map(|((_, command), action)| (command, action)).collect()
}

/// Where a command begins among these arguments.
fn command_at(args: &[String]) -> Option<usize> {
    let known = commands();
    args.iter().position(|a| known.iter().any(|c| c.0.split(' ').nth(1) == Some(a)))
}

/// What the command asks for, also when this desktop can't do it: then that is said. `--capture` alone is a region.
pub fn asked_action(args: &[String]) -> Option<Action> {
    let at = command_at(args)?;
    let what = args.get(at + 1).map_or("region", String::as_str);
    let asked = format!("sharecrab {} {what}", args[at]);
    commands().into_iter().find(|c| c.0 == asked).map(|c| c.1)
}

/// What to say when no command has this word: nothing would come of it.
pub fn unknown_word(args: &[String]) -> Option<String> {
    let at = command_at(args)?;
    if asked_action(args).is_some() {
        return None;
    }
    let words: Vec<_> = commands().into_iter().map(|c| c.0.split(' ').skip(1)).filter_map(|mut c| (c.next()? == args[at]).then(|| c.next())?).collect();
    let wrong = args.get(at + 1).map(|a| format!(", not \u{201C}{a}\u{201D}")).unwrap_or_default();
    Some(format!("{} takes one of these{wrong}: {}.", args[at], words.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_is_asked_for_by_its_words() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(asked_action(&args("--capture region")) == Some(Action::Region));
        assert!(asked_action(&args("--capture")) == Some(Action::Region));
        assert!(asked_action(&args("--capture nothing")).is_none());
        assert!(asked_action(&args("--minimized")).is_none());
        // A word that is wrong or missing is said, with the right ones.
        for known in ["--capture region", "--capture", "--pin", "--window on-top", "--minimized", "--edit a.png"] {
            assert_eq!(unknown_word(&args(known)), None, "{known}");
        }
        assert_eq!(unknown_word(&args("--window ontop")).unwrap(), "--window takes one of these, not \u{201C}ontop\u{201D}: on-top, borderless.");
        assert!(unknown_word(&args("--capture regoin")).unwrap().contains("region, draw, screen, live-region"));
        assert!(unknown_word(&args("--show")).unwrap().starts_with("--show takes one of these: toolbar"));
        // (Also where the desktop can't do it: `do_action` says so.)
        assert!(asked_action(&args("--window on-top")) == Some(Action::TopMost));
    }

    #[test]
    fn each_command_is_its_own() {
        let mut all: Vec<_> = Action::ALL.iter().filter_map(|a| a.info().command).collect();
        all.sort_unstable();
        for pair in all.windows(2) {
            assert!(pair[0].0 != pair[1].0, "{pair:?} have the same place");
        }
        let mut words: Vec<_> = all.iter().map(|c| c.1).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), all.len(), "two actions have the same command");
    }
}

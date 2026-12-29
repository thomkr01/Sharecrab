//! What Windows calls things.

/// Where deleted files go.
pub const BIN: &str = "the Recycle Bin";
/// The key with the system's sign.
pub const SUPER: &str = "Win";
pub const STARTS: &str = "Start with Windows";
pub const PRINT_SCREEN: &str = "Print Screen opens Sharecrab";
pub const STARTS_HOW: &str = "It's also in Task Manager › Startup apps, where it can be switched too.";
pub const TO_TRAY: &str = "Keep running in the tray when closed";
pub const TO_TRAY_HOW: &str = "Closing the window leaves Sharecrab by the clock, where its hotkeys keep working.";
pub const START_HIDDEN: &str = "Start in the tray";
pub const STARTS_IN_TRAY: &str = "When it starts with Windows: quietly by the clock. Off: the window opens, in the middle of the screen.";
pub const PREVIEW: &str = "Picture in the corner after a screenshot";
pub const PREVIEW_HOW: &str = "Shown a few seconds, longer while the pointer is on it. Click it to edit, right-click to close. Not shown over a fullscreen or borderless program.";
pub const NOTIFIES: &str = "A Windows notification; click it to open the file. Not for screenshots while the picture in the corner is on.";
pub const KEYS_KEPT: &str = "Kept in Windows' Credential Manager, never in a file.";
pub const OWN_LANGUAGE: &str = "Like en, de, fr or ja; empty reads in Windows' own language.";
pub const SYSTEM: &str = "Windows";
pub const PIN_TIP: &str = "Drag to move · scroll to zoom · double-click or Esc to close";
pub const UPDATE_NOTIFIES: &str = "A Windows notification.";
pub const UPDATES_UNSEEN: &str = "Installs unseen. Never during a recording. Tells you when you next open Sharecrab or start Windows.";
pub const RECORDING_RING: &str = "A yellow ring around it, orange while a button is held, so clicks can be followed.";
pub const RECORDING_BAR: &str = "A small bar with the time, pause and stop. Kept out of recordings and screenshots; not shown over fullscreen games.";
pub const VIEWER_HOW: &str = "Open images and videos here. Turn on to choose file types in Windows. Turn off to remove the viewer from Open with.";
pub const VIEWER_WHEN_INSTALLED: &str = "Open images and videos here. Install Sharecrab to use this switch for Windows defaults.";
pub const SEES_WINDOWS: &str = "Let Sharecrab see your windows";
pub const VIEWER_TROUBLE: &str = "Windows could not update the viewer registration. Try again.";

/// The program that the list of external actions has at first, switched off: its name and its place.
pub const PAINT: (&str, &str) = ("Paint", r"%windir%\system32\mspaint.exe");

/// The microphone that the system uses when nobody chose one.
pub const OWN_MIC: &str = "Windows default microphone";

/// What makes the video of a recording.
pub const VIDEO_MAKER: &str = " Uses the graphics card's encoder when there is one.";

pub const IN_GAMES: &str = "With a fullscreen game in front nothing pops up: captures take the whole game screen, recordings record it, read through the graphics driver (no black screenshots).";

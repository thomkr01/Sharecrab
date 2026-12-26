//! What a Linux desktop calls things.

/// Where deleted files go.
pub const BIN: &str = "the trash";
/// The key with the system's sign.
pub const SUPER: &str = "Super";
pub const STARTS: &str = "Start when you sign in";
pub const STARTS_HOW: &str = "Sharecrab is ready as soon as the desktop is.";
pub const TO_TRAY: &str = "Keep running when its window is closed";
pub const TO_TRAY_HOW: &str = "Its hotkeys keep working. The icon in the tray opens it again, and so does starting it again.";
pub const START_HIDDEN: &str = "Start without its window";
pub const STARTS_IN_TRAY: &str = "When it starts as you sign in: quietly, without its window. Off: the window opens.";
pub const PREVIEW: &str = "Picture in the corner after a screenshot";
pub const PREVIEW_HOW: &str = "Shown a few seconds, longer while the pointer is on it. Click it to edit, right-click to close. Not shown over a fullscreen program. A desktop that lets no window lie over the others shows it as a notification.";
pub const NOTIFIES: &str = "A notification of the desktop; click it to open the file. Not for screenshots while the picture in the corner is on.";
pub const KEYS_KEPT: &str = "Kept in the desktop's password store, never in a file.";
pub const OWN_LANGUAGE: &str = "Like en, de, fr or ja; empty reads in the system's own language.";
pub const SYSTEM: &str = "Linux";
pub const PIN_TIP: &str = "Drag to move · scroll to zoom · double-click or Esc to close";
pub const UPDATE_NOTIFIES: &str = "A notification of the desktop.";
pub const UPDATES_UNSEEN: &str = "Installs unseen, while its window is closed. Tells you when you next open Sharecrab.";
pub const NO_HOTKEYS: &str = "This desktop gives programs no hotkeys. In its own keyboard settings, bind keys to these commands.";
pub const HOTKEYS_WHEN_INSTALLED: &str = "This desktop gives hotkeys only to an installed Sharecrab, and this copy isn't installed. Install it, or bind keys to these commands in the desktop's keyboard settings, with the full path of this copy.";
pub const RECORDING_RING: &str = "A yellow ring around it, so it is easy to follow. On X11, it is orange while a button is held.";
pub const RECORDING_BAR: &str = "A small bar with the time, pause and stop. It stays beside the recorded area, as recordings and screenshots show every window. With no room beside it, there is no bar.";
/// Where only the person can scroll, and no bar can be beside the page.
pub const SCROLL_NOW: &str = "Scroll through the page now";
/// Started with the button held: GNOME gives the page no wheel before it is let go.
pub const SCROLL_LET_GO: &str = "Let go of the button and scroll through the page";
pub const SCROLL_HOTKEY: &str = "When you're done, press the same hotkey again or click here.";
pub const SCROLL_COMMAND: &str = "When you're done, start the same capture again or click here.";
pub const VIEWER_HOW: &str = "Open images and videos here. Turn on to find it under Open with in your file manager, where you choose what opens a file. Turn off to remove it there.";
pub const VIEWER_WHEN_INSTALLED: &str = "Open images and videos here. Install Sharecrab to find the viewer under Open with too.";
pub const VIEWER_TROUBLE: &str = "The viewer couldn't be added to Open with, or removed from it. Try again.";

pub const SEES_WINDOWS: &str = "Let Sharecrab see your windows";
pub const SEES_WINDOWS_HOW: &str = "Adds a small extension to GNOME. It tells Sharecrab which windows are open, where they are and where the pointer is. Then the active window, the list of windows, the window inspector and fullscreen games work here too. It answers only Sharecrab, and nothing is sent anywhere. Turn off to remove it.";
pub const SEES_AFTER_SIGN_IN: &str = "Sign out and in again to finish: GNOME finds the new extension only then. Sharecrab switches it on when it starts.";
pub const SEES_NONE: &str = "Extensions are switched off in GNOME. Switch them on in GNOME's Extensions app.";
pub const SEES_NOT_HERE: &str = "This version of GNOME can't run the extension. You can still choose a window in GNOME's own list.";

/// The program that the list of external actions has at first, switched off: its name and its place.
pub const PAINT: (&str, &str) = ("GIMP", "gimp");

/// The microphone that the system uses when nobody chose one.
pub const OWN_MIC: &str = "The system's default microphone";

/// What makes the video of a recording. (Always Sharecrab itself.)
pub const VIDEO_MAKER: &str = "";

pub const IN_GAMES: &str = "With a fullscreen game in front nothing pops up: captures take the whole game screen, recordings record it.";

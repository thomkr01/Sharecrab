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
pub const PREVIEW: &str = "Notification with the picture after a screenshot";
pub const PREVIEW_HOW: &str = "A notification of the desktop that shows what you captured; click it to edit.";
pub const NOTIFIES: &str = "A notification of the desktop; click it to open the file. Not for screenshots while the one with the picture is on.";
pub const KEYS_KEPT: &str = "Kept in the desktop's password store, never in a file.";
pub const OWN_LANGUAGE: &str = "Like en, de, fr or ja; empty reads in the system's own language.";
pub const SYSTEM: &str = "Linux";
pub const PIN_TIP: &str = "Drag to move · scroll to zoom · double-click or Esc to close";
pub const NO_HOTKEYS: &str = "This desktop gives programs no hotkeys. In its own keyboard settings, bind keys to these commands.";
pub const HOTKEYS_WHEN_INSTALLED: &str = "This desktop gives hotkeys only to an installed Sharecrab, and this copy isn't installed. Install it, or bind keys to these commands in the desktop's keyboard settings, with the full path of this copy.";
/// What `--capture` takes, each with what it does. The last one only where it is offered.
pub const KEY_COMMANDS: &[(&str, &str)] = &[
    ("sharecrab --capture region", "Capture region"),
    ("sharecrab --capture screen", "Capture entire screen"),
    ("sharecrab --capture last-region", "Capture last region"),
    ("sharecrab --capture text", "Capture text (OCR)"),
    ("sharecrab --capture qr", "Scan a QR code"),
    ("sharecrab --capture colour", "Pick a colour from the screen"),
    ("sharecrab --capture video", "Record an area, or stop recording"),
    ("sharecrab --capture gif", "Record an area as a GIF"),
    ("sharecrab --capture pause", "Pause or resume the recording"),
    ("sharecrab --capture scrolling", "Scrolling capture"),
];

//! Settings, kept in one small JSON file. Defaults follow MECHANICS.md.

use crate::movie::{by_kind, WEBM_ONLY};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What is in the settings file: settings and their text, something else, or it can't be opened.
enum Kept {
    Nothing,
    Whole(Box<Settings>, String),
    Damaged,
    Closed(std::io::Error),
}

/// What was said about the settings file, and whether the window showed it.
static SAID: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// Each thing once. The settings are read before there is a window, so that waits for `unsaid`.
fn say(what: String) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.iter().all(|s| s.0 != what) {
        said.push((what.clone(), crate::tasks::has_window()));
        crate::tasks::failed(what);
    }
}

/// What the window has to say about the settings file.
pub fn unsaid() -> Vec<String> {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    said.iter_mut().filter_map(|s| (!std::mem::replace(&mut s.1, true)).then(|| s.0.clone())).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    Png,
    Jpeg,
    WebP,
}

impl ImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::WebP => "WebP (lossless, smaller)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Action {
    Region,
    Fullscreen,
    ActiveWindow,
    ActiveMonitor,
    LastRegion,
    RecordVideo,
    RecordGif,
    StopRecording,
    PauseRecording,
    UploadClipboard,
    OpenMainWindow,
    OpenScreenshotsFolder,
    Ocr,
    ColorPicker,
    QrScan,
    AutoCapture,
    AbortRecording,
    PinClipboard,
    ClosePins,
    TopMost,
    Borderless,
    DisableHotkeys,
    OpenHistory,
    OpenImageHistory,
    OpenEditor,
    OpenTools,
    Exit,
    CustomRegion,
    RecordCustomRegion,
    RecordGifCustomRegion,
    RecordActiveWindow,
    RecordGifActiveWindow,
    UploadUrl,
    TrayMenu,
    ScrollingCapture,
    Ruler,
    AnalyzeImage,
    StopUploads,
    MonitorTest,
    ActionsToolbar,
    PinRegion,
    MouseHighlighter,
    RegionLive,
    RulerBar,
    ClipboardPreview,
    BorderlessPicker,
    VideoConverter,
    SaveReplay,
}

impl Action {
    pub const ALL: [Action; 48] = [
        Action::Region,
        Action::Fullscreen,
        Action::ActiveWindow,
        Action::ActiveMonitor,
        Action::LastRegion,
        Action::RecordVideo,
        Action::RecordGif,
        Action::StopRecording,
        Action::PauseRecording,
        Action::UploadClipboard,
        Action::OpenMainWindow,
        Action::OpenScreenshotsFolder,
        Action::Ocr,
        Action::ColorPicker,
        Action::QrScan,
        Action::AutoCapture,
        Action::AbortRecording,
        Action::PinClipboard,
        Action::ClosePins,
        Action::TopMost,
        Action::Borderless,
        Action::DisableHotkeys,
        Action::OpenHistory,
        Action::OpenImageHistory,
        Action::OpenEditor,
        Action::OpenTools,
        Action::Exit,
        Action::CustomRegion,
        Action::RecordCustomRegion,
        Action::RecordGifCustomRegion,
        Action::RecordActiveWindow,
        Action::RecordGifActiveWindow,
        Action::UploadUrl,
        Action::TrayMenu,
        Action::ScrollingCapture,
        Action::Ruler,
        Action::AnalyzeImage,
        Action::StopUploads,
        Action::MonitorTest,
        Action::ActionsToolbar,
        Action::PinRegion,
        Action::MouseHighlighter,
        Action::RegionLive,
        Action::RulerBar,
        Action::ClipboardPreview,
        Action::BorderlessPicker,
        Action::VideoConverter,
        Action::SaveReplay,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::Region => "Capture region",
            Action::Fullscreen => "Capture entire screen",
            Action::ActiveWindow if crate::sys::chooses_window() => "Capture a window that you choose",
            Action::ActiveWindow => "Capture active window",
            Action::ActiveMonitor => "Capture active monitor",
            Action::LastRegion => "Capture last region",
            Action::RecordVideo => by_kind("Screen recording (MP4)", "Screen recording (WebM)"),
            Action::RecordGif => "Screen recording (GIF)",
            Action::StopRecording => "Stop screen recording",
            Action::PauseRecording => "Pause / resume screen recording",
            Action::UploadClipboard => "Upload from clipboard",
            Action::OpenMainWindow => "Open main window",
            Action::OpenScreenshotsFolder => "Open screenshots folder",
            Action::Ocr => "Capture text (OCR)",
            Action::ColorPicker => "Screen colour picker",
            Action::QrScan => "Read QR code from screen",
            Action::AutoCapture => "Start / stop auto capture",
            Action::AbortRecording => "Abort recording (throws the file away)",
            Action::PinClipboard => "Pin the copied picture to the screen",
            Action::ClosePins => "Close all pinned pictures",
            Action::TopMost => "Keep the active window on top (on / off)",
            Action::Borderless => "Make the active window borderless (on / off)",
            Action::DisableHotkeys => "Switch all other hotkeys off / on",
            Action::OpenHistory => "Open history",
            Action::OpenImageHistory => "Open the gallery",
            Action::OpenEditor => "Open the image editor",
            Action::OpenTools => "Open image and file tools",
            Action::Exit => "Exit Sharecrab",
            Action::CustomRegion => "Capture the fixed region",
            Action::RecordCustomRegion => by_kind("Record the fixed region (MP4)", "Record the fixed region (WebM)"),
            Action::RecordGifCustomRegion => "Record the fixed region (GIF)",
            Action::RecordActiveWindow if crate::sys::chooses_window() => by_kind("Record a window that you choose (MP4)", "Record a window that you choose (WebM)"),
            Action::RecordGifActiveWindow if crate::sys::chooses_window() => "Record a window that you choose (GIF)",
            Action::RecordActiveWindow => by_kind("Record the active window (MP4)", "Record the active window (WebM)"),
            Action::RecordGifActiveWindow => "Record the active window (GIF)",
            Action::UploadUrl => "Upload from the copied link",
            Action::TrayMenu => "Show the tray menu",
            Action::ScrollingCapture => "Scrolling capture (long pages)",
            Action::Ruler => "Screen ruler",
            Action::AnalyzeImage => "Analyse a part of the screen (AI)",
            Action::StopUploads => "Stop all uploads",
            Action::MonitorTest => "Monitor test",
            Action::ActionsToolbar => "Show / hide the actions toolbar",
            Action::PinRegion => "Pin a part of the screen",
            Action::MouseHighlighter => "Pointer highlighter on / off",
            Action::RegionLive => "Capture region on the live screen (see-through)",
            Action::RulerBar => "Ruler bar on / off",
            Action::ClipboardPreview => "Upload from clipboard, shown first",
            Action::BorderlessPicker => "Choose windows to make borderless",
            Action::VideoConverter => "Video converter",
            Action::SaveReplay => "Save the replay (the last seconds)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub action: Action,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code (0 = not set).
    pub key: u32,
}

pub const VK_SNAPSHOT: u32 = 0x2C;

impl Hotkey {
    fn new(action: Action, ctrl: bool, alt: bool, shift: bool, key: u32) -> Self {
        Hotkey { action, ctrl, alt, shift, win: false, key }
    }

    /// The keys alone (modifiers + key), to spot two rows using the same shortcut.
    pub fn combo(&self) -> (bool, bool, bool, bool, u32) {
        (self.ctrl, self.alt, self.shift, self.win, self.key)
    }

    pub fn text(&self) -> String {
        if self.key == 0 {
            return "None".into();
        }
        let mut s = String::new();
        if self.ctrl {
            s += "Ctrl + ";
        }
        if self.alt {
            s += "Alt + ";
        }
        if self.shift {
            s += "Shift + ";
        }
        if self.win {
            s += crate::sys::words::SUPER;
            s += " + ";
        }
        s += &key_name(self.key);
        s
    }
}

pub fn key_name(vk: u32) -> String {
    match vk {
        0x2C => "Print Screen".into(),
        0x13 => "Pause".into(),
        0x91 => "Scroll Lock".into(),
        0x2D => "Insert".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        _ => format!("Key {vk}"),
    }
}

/// Where a recording shows the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => "Top left",
            Corner::TopRight => "Top right",
            Corner::BottomLeft => "Bottom left",
            Corner::BottomRight => "Bottom right",
        }
    }
}

/// Where uploads go. The original's built-ins include Imgur (its default image host), vgy.me
/// and Uguu (UploadersLib ImageDestination / FileDestination enums); Catbox and Litterbox are
/// popular no-account hosts the original reaches through custom uploaders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Service {
    #[default]
    Catbox,
    Litterbox,
    Imgur,
    Uguu,
    Vgyme,
    Custom,
    Dropbox,
    OneDrive,
    GoogleDrive,
}

impl Service {
    pub const ALL: [Service; 9] = [
        Service::Catbox,
        Service::Litterbox,
        Service::Imgur,
        Service::Uguu,
        Service::Vgyme,
        Service::Dropbox,
        Service::OneDrive,
        Service::GoogleDrive,
        Service::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Service::Catbox => "Catbox (no account, kept)",
            Service::Litterbox => "Litterbox (no account, temporary)",
            Service::Imgur => "Imgur (needs a Client ID)",
            Service::Uguu => "Uguu (no account, 3 hours)",
            Service::Vgyme => "vgy.me (pictures)",
            Service::Custom => "Custom uploader",
            Service::Dropbox => "Dropbox (your account)",
            Service::OneDrive => "OneDrive (your account)",
            Service::GoogleDrive => "Google Drive (your account)",
        }
    }

    /// What the list of destinations says under the name.
    pub fn note(self) -> &'static str {
        match self {
            Service::Catbox => "No account, files are kept",
            Service::Litterbox => "No account, files are temporary",
            Service::Imgur => "Needs a Client ID",
            Service::Uguu => "No account, kept 3 hours",
            Service::Vgyme => "Pictures only",
            Service::Custom => "Your own server",
            Service::Dropbox | Service::OneDrive | Service::GoogleDrive => "Your account",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Service::Catbox => "Catbox",
            Service::Litterbox => "Litterbox",
            Service::Imgur => "Imgur",
            Service::Uguu => "Uguu",
            Service::Vgyme => "vgy.me",
            Service::Custom => "Custom uploader",
            Service::Dropbox => "Dropbox",
            Service::OneDrive => "OneDrive",
            Service::GoogleDrive => "Google Drive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Uploader {
    pub name: String,
    pub request_url: String,
    pub file_form_name: String,
    pub headers: Vec<(String, String)>,
    pub arguments: Vec<(String, String)>,
    /// How to read the link from the answer: `{json:data.link}`, `{response}` or plain text.
    pub url_template: String,
    /// The same for the address of the page that deletes the upload; empty: the server gives none.
    pub delete_template: String,
}

impl Default for Uploader {
    fn default() -> Self {
        Uploader {
            name: "My uploader".into(),
            request_url: String::new(),
            file_form_name: "file".into(),
            headers: Vec::new(),
            arguments: Vec::new(),
            url_template: "{response}".into(),
            delete_template: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark_theme: bool,
    /// The colour theme's id (assets/brand/app-themes.json); empty: the main one.
    pub colour_theme: String,
    /// The custom theme, as a theme file (docs/themes.md); empty until it's made.
    pub custom_theme: String,
    /// Custom themes kept under their names, as theme files, to choose again (at most `SAVED_THEMES`).
    pub saved_themes: Vec<String>,
    /// Icons in a gradient along the logo's colours; off: one solid colour, the accent.
    pub gradients: bool,
    /// Gradients were switched off once for settings saved before that (switching them on again
    /// stays). Missing from an older file means false (not the new-settings value).
    #[serde(default)]
    pub gradients_off_applied: bool,
    /// Sharecrab's themes in colours that are told apart without red and green.
    pub colour_blind: bool,
    /// The main window is glass (glass.rs).
    pub glass: bool,
    /// Which glass: a ready-made one's id, or the own one's.
    pub glass_kind: String,
    /// "light" or "dark": the glass is always that. Else: as Sharecrab is.
    pub glass_tone: String,
    /// A ready-made glass as solid as this, in percent; none: as it was made.
    pub glass_solid: Option<u32>,
    /// The own glass, as a glass file (docs/themes.md).
    pub own_glass: String,
    /// Own glasses kept under their names, as files.
    pub saved_glasses: Vec<String>,
    pub close_to_tray: bool,
    pub show_notification: bool,
    /// The capture's picture in the corner of the screen for a few seconds;
    /// clicking it opens the editor. It never takes the focus.
    pub toast_preview: bool,
    pub internal_viewer: bool,
    /// The file type the video editor saved in last (see `convert::Format::named`).
    pub editor_format: String,
    /// Started with Windows: stay in the tray (else the window opens, centered).
    pub start_in_tray: bool,
    /// The image editor's guidelines: things being placed or moved line up with the others.
    pub editor_guides: bool,
    /// The image editor's colour picker: recent and favourite colours (red, green, blue, opacity).
    pub editor_recent_colors: Vec<[u8; 4]>,
    pub editor_favorite_colors: Vec<[u8; 4]>,
    pub screenshots_folder: String,
    pub subfolder_pattern: String,
    pub name_pattern: String,
    pub name_pattern_window: String,
    pub image_format: ImageFormat,
    pub jpeg_quality: u8,
    pub auto_jpeg: bool,
    /// Save PNGs with less squeezing: the same pixels, about 10 % bigger, several times faster.
    pub fast_png: bool,
    /// The switch to "always lossless" (auto JPEG off) was made once for settings saved before it.
    /// Missing from an older file means false (not the new-settings value).
    #[serde(default)]
    pub lossless_default_applied: bool,
    /// The hotkey for reading text was added once to settings saved before it.
    #[serde(default)]
    pub text_hotkey_added: bool,
    pub auto_jpeg_kb: u32,
    pub auto_jpeg_quality: bool,
    pub show_cursor: bool,
    pub capture_delay_secs: f32,
    // After capture
    pub copy_image: bool,
    pub save_image: bool,
    pub upload_image: bool,
    pub copy_file_path: bool,
    pub open_folder: bool,
    /// More after-capture steps: editor, pin, Save as, copy file, sound.
    pub open_editor: bool,
    pub pin_to_screen: bool,
    pub save_as_dialog: bool,
    pub copy_file: bool,
    pub play_sound: bool,
    // After upload
    pub copy_url: bool,
    pub open_url: bool,
    pub shorten_url: bool,
    pub show_qr: bool,
    /// Auto capture: every N seconds, whole screen or the last region.
    pub auto_capture_secs: u32,
    pub auto_capture_last_region: bool,
    /// Microphone recorded with videos (DirectShow name; empty = none).
    /// Microphone for recordings: empty = none, DEFAULT_MIC = Windows' default, else its name.
    pub record_mic: String,
    /// Record what the computer plays (its own track).
    pub record_desktop_audio: bool,
    /// Also save each sound as its own .wav file beside the video.
    pub audio_wav_files: bool,
    /// How loud each sound is recorded, in percent.
    pub mic_volume: u32,
    pub desktop_volume: u32,
    /// The webcam in recordings (empty device = the first camera).
    pub webcam: bool,
    pub webcam_device: String,
    pub webcam_corner: Corner,
    pub webcam_round: bool,
    pub webcam_width: u32,
    pub webcam_margin: u32,
    pub webcam_mirror: bool,
    /// Also keep an exact copy (lossless animated WebP, every pixel as on screen) of recordings,
    /// except of fullscreen games. Off by default: one recording makes one file.
    pub exact_copy: bool,
    /// The exact copy was on by default in earlier versions; switched off once.
    #[serde(default)]
    pub exact_copy_default_off: bool,
    /// How an HDR screen's highlights are turned into a normal video's colours.
    pub hdr_mode: crate::gpu::HdrMode,
    /// The small bar with the time, pause and stop while recording (never in recordings).
    pub record_bar: bool,
    /// Wait this long before recording, and stop by itself after this long (0 = off).
    pub record_delay_secs: u32,
    pub record_length_secs: u32,
    /// Replay: the last seconds of the main screen stay in memory, to save them afterwards.
    pub replay: bool,
    /// How many: 15, 30 or 60.
    pub replay_seconds: u32,
    /// Replay hears the microphone too. (Choosing a microphone doesn't switch this on.)
    pub replay_mic: bool,
    /// Replay's hotkey was added, the first time it was switched on.
    pub replay_hotkey_added: bool,
    /// Only in the file: where replay's action stands in `hotkeys` and `toolbar_actions`. A Sharecrab
    /// from before replay reads nothing of settings with an action it doesn't know.
    #[serde(deserialize_with = "known")]
    pub replay_rows: Vec<(usize, Hotkey)>,
    pub replay_buttons: Vec<usize>,
    /// Stats page: diagrams shown first (in this order), not shown, and columns (0 = as many as fit).
    pub stats_pinned: Vec<String>,
    pub stats_hidden: Vec<String>,
    pub stats_columns: u32,
    #[serde(deserialize_with = "known")]
    pub hotkeys: Vec<Hotkey>,
    pub service: Service,
    pub imgur_client_id: String,
    /// Without a Client ID of one's own: use the one of Imgur's website. Unofficial, so it's off
    /// until it's switched on.
    pub imgur_unofficial: bool,
    /// A Catbox account's userhash: uploads go into that account, and can be deleted.
    pub catbox_userhash: String,
    /// How long Litterbox keeps files: 1h, 12h, 24h or 72h.
    pub litterbox_time: String,
    pub uploader: Uploader,
    /// Every custom uploader brought over or imported; `uploader` is the one in use.
    #[serde(deserialize_with = "known")]
    pub custom_uploaders: Vec<Uploader>,
    pub vgyme_user_key: String,
    /// The person's own registered apps for the sign-in services (keys, not passwords; the
    /// sign-ins themselves are kept in Windows' Credential Manager).
    pub dropbox_app_key: String,
    pub onedrive_client_id: String,
    pub gdrive_client_id: String,
    pub gdrive_client_secret: String,
    /// The "bring over your ShareX setup" question was answered.
    pub sharex_import_asked: bool,
    /// Remove old weekly backups, keeping the newest `backup_keep`.
    pub backup_cleanup: bool,
    pub backup_keep: u32,
    /// With a fullscreen game in front: never open a picker or window (the game would drop out
    /// of fullscreen); capture the game's screen through the graphics driver instead.
    pub never_leave_fullscreen: bool,
    /// The settings file couldn't be opened, so these aren't what the person chose last (see `write`).
    #[serde(skip)]
    pub stands_in: bool,
    /// Sharecrab was added to Windows' startup list once (so removing it there is respected).
    pub autostart_listed: bool,
    /// Print Screen was taken from the Snipping Tool once, at first start (so switching it back
    /// in Windows Settings is respected afterwards).
    pub print_screen_claimed: bool,
    /// Hotkeys without Ctrl or Alt also work over programs that run as administrator (see adminkeys).
    pub admin_keys: bool,
    /// Sharecrab 0.3.1 asked for its helper. Read once, for a no that was said there.
    pub admin_keys_asked: bool,
    pub ffmpeg_path: String,
    pub record_fps: u32,
    pub gif_fps: u32,
    /// How colours between a GIF's 256 are mixed: "none", or any other word for mixed.
    pub gif_dither: String,
    /// The kind of video: `H264` or `H265`.
    #[serde(deserialize_with = "read_codec")]
    pub video_codec: String,
    pub record_cursor: bool,
    /// Recording bitrate without `auto_bitrate` (the original's ScreenRecordVideoBitrate: 10000 kbps).
    pub native_bitrate_kbps: u32,
    /// Pick the bitrate from the recording's size and frame rate (see auto_bitrate_kbps).
    pub auto_bitrate: bool,
    /// Recording quality with the automatic bitrate: 0 standard, 1 high, 2 highest.
    pub video_quality: u8,
    /// Keep the gallery's small pictures as big as they're shown (more disk space, sharper).
    pub sharp_gallery: bool,
    /// Make saved PNGs smaller in the background with oxipng (same pixels).
    pub shrink_png: bool,
    /// An earlier version moved 10,000 to 6,000 after measuring a still picture only; put back once.
    #[serde(default)]
    pub bitrate_restored: bool,
    /// The default file name got the program's name: settings saved before that get it once.
    #[serde(default)]
    pub program_in_name: bool,
    /// Text reading (OCROptions): language tag, enlargement before reading, one line, auto copy.
    pub ocr_language: String,
    pub ocr_scale: f32,
    pub ocr_single_line: bool,
    pub ocr_auto_copy: bool,
    /// The gallery's search also finds the text in pictures (textindex.rs). Off: that text is deleted.
    pub search_pictures: bool,
    pub last_region: Option<[i32; 4]>,
    /// The fixed region (x, y, width, height) for its own capture and recording hotkeys.
    pub custom_region: Option<[i32; 4]>,
    /// Picture analysis: an OpenAI-style chat address, the model and what to ask (the key is kept
    /// in Windows' Credential Manager).
    pub ai_endpoint: String,
    pub ai_model: String,
    pub ai_prompt: String,
    /// The actions toolbar: its buttons, whether it's open, and where.
    #[serde(deserialize_with = "known")]
    pub toolbar_actions: Vec<Action>,
    pub toolbar_open: bool,
    pub toolbar_place: Option<(i32, i32)>,
    /// Background remover: the model file (ONNX) and whether the graphics card may run it.
    pub bg_model: String,
    pub bg_gpu: bool,
    /// Active-window captures with see-through corners and the window's shadow.
    pub window_transparent: bool,
    /// A ring around the mouse pointer in recordings, brighter while a button is held.
    pub record_highlight: bool,
    /// Scrolling capture starts with the person scrolling (else Sharecrab scrolls; either can
    /// switch while it runs).
    pub scroll_yourself: bool,
    /// After capture: also save a small copy beside the picture (200 px wide, the height kept
    /// in proportion, "-thumbnail" added to the name).
    pub save_thumbnail: bool,
    pub thumbnail_width: u32,
    /// The rest of the after-capture steps, in their order.
    pub quick_task_menu: bool,
    pub after_capture_window: bool,
    pub beautify_image: bool,
    pub add_effects: bool,
    pub print_image: bool,
    pub run_actions: bool,
    pub copy_folder_path: bool,
    pub analyze_image: bool,
    pub scan_qr: bool,
    pub do_ocr: bool,
    pub before_upload_window: bool,
    pub delete_after_upload: bool,
    /// Beautify: space around, corner radius, the two background colours.
    pub beautify_pad: u32,
    pub beautify_radius: f32,
    pub beautify_colours: [[u8; 3]; 2],
    /// Image effect (index in the effects list) and its strength.
    pub effect: usize,
    pub effect_strength: f32,
    /// Other programs run on each capture.
    #[serde(deserialize_with = "known")]
    pub actions: Vec<ExternalAction>,
    /// After upload: the after-upload window and sharing the link.
    pub after_upload_window: bool,
    pub share_url: bool,
    pub share_service: ShareService,
    pub share_custom: String,
    pub pushbullet_token: String,
    /// Updates: checked on GitHub at start and every day.
    pub auto_check_update: bool,
    pub check_prerelease: bool,
    /// Download new versions in the background (installed only when the person chooses Install now).
    pub auto_download_update: bool,
    /// Install a downloaded update by itself, silently: only while Sharecrab sits in the tray with
    /// nothing under way (no recording, no editor, no fullscreen game in front); it starts again in
    /// the tray and says so the next time its window opens.
    pub auto_install_update: bool,
    /// A Windows notification when an update is found (not while updates install silently).
    pub notify_update: bool,
    /// The version installed by itself, to say so when the window next opens.
    pub update_installed: Option<String>,
    /// The version that couldn't be installed: it's asked about, not tried again by itself.
    pub update_failed: Option<String>,
    /// What didn't work while Sharecrab ended: said at the next start.
    pub at_next_start: Vec<String>,
    /// Where the window was when "Install now" restarted Sharecrab (x, y, width, height in points,
    /// 1 when maximised): the updated Sharecrab opens there, then this is cleared.
    pub after_update_window: Option<Vec<f32>>,
    /// The page that was open then.
    pub after_update_page: Option<String>,
    /// owner/name of the GitHub repository releases come from (empty: the one it was built from).
    pub update_repo: String,
    /// The local log (Documents\\Sharecrab\\Logs) switched off.
    pub disable_logging: bool,
    /// "Still running in the tray" was said, the first time the window was closed: it is said once only.
    pub told_about_tray: bool,
}

/// The link-sharing services. Adapted from ShareX (URLSharingServices), changed for Rust.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShareService {
    #[default]
    Email,
    Facebook,
    Reddit,
    Pinterest,
    Tumblr,
    LinkedIn,
    StumbleUpon,
    Delicious,
    VK,
    Pushbullet,
    GoogleImageSearch,
    BingVisualSearch,
    Custom,
}

impl ShareService {
    pub const ALL: [ShareService; 13] = [
        ShareService::Email,
        ShareService::Facebook,
        ShareService::Reddit,
        ShareService::Pinterest,
        ShareService::Tumblr,
        ShareService::LinkedIn,
        ShareService::StumbleUpon,
        ShareService::Delicious,
        ShareService::VK,
        ShareService::Pushbullet,
        ShareService::GoogleImageSearch,
        ShareService::BingVisualSearch,
        ShareService::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShareService::Email => "E-mail",
            ShareService::Facebook => "Facebook",
            ShareService::Reddit => "Reddit",
            ShareService::Pinterest => "Pinterest",
            ShareService::Tumblr => "Tumblr",
            ShareService::LinkedIn => "LinkedIn",
            ShareService::StumbleUpon => "StumbleUpon (closed; goes to Mix)",
            ShareService::Delicious => "Delicious (closed)",
            ShareService::VK => "VK",
            ShareService::Pushbullet => "Pushbullet (needs an access token)",
            ShareService::GoogleImageSearch => "Google image search",
            ShareService::BingVisualSearch => "Bing visual search",
            ShareService::Custom => "Custom address",
        }
    }

    /// ShareX's import name (URLSharingServiceDestination).
    pub fn from_sharex(name: &str) -> Option<ShareService> {
        ShareService::ALL.into_iter().find(|s| format!("{s:?}").eq_ignore_ascii_case(name))
    }

    /// The address that shares `url` (Pushbullet is sent instead: None).
    pub fn address(self, url: &str, custom: &str) -> Option<String> {
        let u = percent(url);
        Some(match self {
            ShareService::Email => format!("mailto:?body={u}"),
            ShareService::Facebook => format!("https://www.facebook.com/sharer/sharer.php?u={u}"),
            ShareService::Reddit => format!("https://www.reddit.com/submit?url={u}"),
            ShareService::Pinterest => format!("https://pinterest.com/pin/create/button/?url={u}&media={u}"),
            ShareService::Tumblr => format!("https://www.tumblr.com/widgets/share/tool?canonicalUrl={u}"),
            ShareService::LinkedIn => format!("https://www.linkedin.com/sharing/share-offsite/?url={u}"),
            ShareService::StumbleUpon => format!("https://www.stumbleupon.com/submit?url={u}"),
            ShareService::Delicious => format!("https://del.icio.us/save?v=5&noui&jump=close&url={u}"),
            ShareService::VK => format!("https://vk.com/share.php?url={u}"),
            ShareService::GoogleImageSearch => format!("https://lens.google.com/uploadbyurl?url={u}"),
            ShareService::BingVisualSearch => format!("https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{u}"),
            ShareService::Custom => custom.replace("{url}", &u).replace("$url$", &u),
            ShareService::Pushbullet => return None,
        })
    }
}

/// Characters other than letters, digits and -._~ as %XX (for addresses).
pub fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A program run on a capture ("%input" in the arguments is the file).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalAction {
    pub name: String,
    pub program: String,
    pub args: String,
    pub enabled: bool,
    /// Run without showing its window.
    pub hidden: bool,
}

impl Default for ExternalAction {
    fn default() -> Self {
        let (name, program) = crate::sys::words::PAINT;
        ExternalAction { name: name.into(), program: program.into(), args: "\"%input\"".into(), enabled: false, hidden: false }
    }
}

impl ExternalAction {
    /// The program and its arguments for one file (environment names in the program expanded).
    pub fn command(&self, file: &std::path::Path) -> (String, Vec<String>) {
        let mut program = self.program.trim().to_string();
        // (One that isn't valid text can't be named here.)
        for (k, v) in std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))) {
            program = program.replace(&format!("%{k}%"), &v).replace(&format!("%{}%", k.to_ascii_lowercase()), &v);
        }
        let file = file.display().to_string();
        let mut args = Vec::new();
        let (mut cur, mut quoted) = (String::new(), false);
        let raw = if self.args.trim().is_empty() { "\"%input\"".to_string() } else { self.args.clone() };
        for c in raw.chars() {
            match c {
                '"' => quoted = !quoted,
                ' ' if !quoted => {
                    if !cur.is_empty() {
                        args.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() {
            args.push(cur);
        }
        (program, args.into_iter().map(|a| a.replace("%input", &file)).collect())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dark_theme: true,
            colour_theme: String::new(),
            custom_theme: String::new(),
            saved_themes: Vec::new(),
            gradients: false,
            gradients_off_applied: true,
            colour_blind: false,
            glass: false,
            glass_kind: String::new(),
            glass_tone: String::new(),
            glass_solid: None,
            own_glass: String::new(),
            saved_glasses: Vec::new(),
            close_to_tray: true,
            show_notification: true,
            toast_preview: true,
            internal_viewer: false,
            editor_format: String::new(),
            start_in_tray: true,
            editor_guides: true,
            editor_recent_colors: Vec::new(),
            editor_favorite_colors: Vec::new(),
            screenshots_folder: String::new(),
            subfolder_pattern: "%y-%mo".into(),
            name_pattern: "%pn_%ra{10}".into(),
            name_pattern_window: "%pn_%ra{10}".into(),
            image_format: ImageFormat::Png,
            jpeg_quality: 90,
            // Every screenshot stays lossless unless the person switches this on.
            auto_jpeg: false,
            fast_png: false,
            lossless_default_applied: true,
            text_hotkey_added: true,
            auto_jpeg_kb: 2048,
            auto_jpeg_quality: false,
            show_cursor: true,
            capture_delay_secs: 0.0,
            copy_image: true,
            save_image: true,
            upload_image: false,
            copy_file_path: false,
            open_folder: false,
            open_editor: false,
            pin_to_screen: false,
            save_as_dialog: false,
            copy_file: false,
            play_sound: true,
            copy_url: true,
            open_url: false,
            shorten_url: false,
            show_qr: false,
            auto_capture_secs: 60,
            auto_capture_last_region: false,
            record_mic: String::new(),
            record_desktop_audio: false,
            audio_wav_files: false,
            mic_volume: 100,
            desktop_volume: 100,
            webcam: false,
            webcam_device: String::new(),
            webcam_corner: Corner::BottomRight,
            webcam_round: false,
            webcam_width: 20,
            webcam_margin: 20,
            webcam_mirror: false,
            exact_copy: false,
            exact_copy_default_off: true,
            hdr_mode: crate::gpu::HdrMode::Auto,
            record_bar: true,
            record_delay_secs: 0,
            record_length_secs: 0,
            replay: false,
            replay_seconds: 30,
            replay_mic: false,
            replay_hotkey_added: false,
            replay_rows: Vec::new(),
            replay_buttons: Vec::new(),
            stats_pinned: Vec::new(),
            stats_hidden: Vec::new(),
            stats_columns: 0,
            hotkeys: default_hotkeys(),
            service: Service::Catbox,
            imgur_client_id: String::new(),
            imgur_unofficial: false,
            catbox_userhash: String::new(),
            litterbox_time: "24h".into(),
            uploader: Uploader::default(),
            custom_uploaders: Vec::new(),
            vgyme_user_key: String::new(),
            dropbox_app_key: String::new(),
            onedrive_client_id: String::new(),
            gdrive_client_id: String::new(),
            gdrive_client_secret: String::new(),
            sharex_import_asked: false,
            backup_cleanup: false,
            backup_keep: 10,
            never_leave_fullscreen: true,
            stands_in: false,
            autostart_listed: false,
            print_screen_claimed: false,
            admin_keys: true,
            admin_keys_asked: false,
            ffmpeg_path: String::new(),
            record_fps: 30,
            gif_fps: 15,
            gif_dither: "sierra2_4a".into(),
            video_codec: H264.into(),
            record_cursor: true,
            // Used when automatic is off.
            native_bitrate_kbps: 10_000,
            auto_bitrate: true,
            video_quality: 0,
            sharp_gallery: false,
            shrink_png: true,
            bitrate_restored: true,
            program_in_name: true,
            ocr_language: "en".into(),
            ocr_scale: 2.0,
            ocr_single_line: false,
            ocr_auto_copy: false,
            search_pictures: true,
            last_region: None,
            custom_region: None,
            record_highlight: false,
            scroll_yourself: false,
            save_thumbnail: false,
            thumbnail_width: 200,
            quick_task_menu: false,
            after_capture_window: false,
            beautify_image: false,
            add_effects: false,
            print_image: false,
            run_actions: false,
            copy_folder_path: false,
            analyze_image: false,
            scan_qr: false,
            do_ocr: false,
            before_upload_window: false,
            delete_after_upload: false,
            beautify_pad: 60,
            beautify_radius: 14.0,
            beautify_colours: [[94, 60, 190], [40, 150, 210]],
            effect: 0,
            effect_strength: 30.0,
            actions: vec![ExternalAction::default()],
            after_upload_window: false,
            share_url: false,
            share_service: ShareService::Email,
            share_custom: String::new(),
            pushbullet_token: String::new(),
            auto_check_update: true,
            check_prerelease: false,
            auto_download_update: true,
            auto_install_update: true,
            notify_update: true,
            update_installed: None,
            update_failed: None,
            at_next_start: Vec::new(),
            after_update_window: None,
            after_update_page: None,
            update_repo: String::new(),
            disable_logging: false,
            told_about_tray: false,
            window_transparent: false,
            ai_endpoint: "https://api.openai.com/v1/chat/completions".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_prompt: "Describe this picture in detail.".into(),
            toolbar_actions: vec![Action::Region, Action::Fullscreen, Action::ActiveWindow, Action::RecordVideo, Action::RecordGif, Action::Ocr, Action::ColorPicker, Action::OpenMainWindow],
            toolbar_open: false,
            toolbar_place: None,
            bg_model: String::new(),
            bg_gpu: true,
        }
    }
}

/// A list from the settings file without what this version can't read, as an action of a later version:
/// else none of the settings can be read.
fn known<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(file: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(file)?;
    Ok(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

pub fn default_hotkeys() -> Vec<Hotkey> {
    #[cfg(target_os = "linux")]
    if crate::sys::pc::print_is_taken() {
        // Windows' key and Shift, with S, F, W and T.
        let own = [(Action::Region, 0x53), (Action::Fullscreen, 0x46), (Action::ActiveWindow, 0x57), (Action::Ocr, 0x54)];
        return own.into_iter().filter(|o| crate::sys::offers(o.0)).map(|(a, key)| Hotkey { win: true, ..Hotkey::new(a, false, false, true, key) }).collect();
    }
    let mut all = vec![
        Hotkey::new(Action::Region, true, false, false, VK_SNAPSHOT),
        Hotkey::new(Action::Fullscreen, false, false, false, VK_SNAPSHOT),
        Hotkey::new(Action::ActiveWindow, false, true, false, VK_SNAPSHOT),
        Hotkey::new(Action::RecordVideo, false, false, true, VK_SNAPSHOT),
        Hotkey::new(Action::RecordGif, true, false, true, VK_SNAPSHOT),
        text_hotkey(),
    ];
    all.retain(|h| crate::sys::offers(h.action));
    all
}

fn text_hotkey() -> Hotkey {
    Hotkey::new(Action::Ocr, true, true, false, VK_SNAPSHOT)
}

pub fn replay_hotkey() -> Hotkey {
    Hotkey::new(Action::SaveReplay, true, false, true, 0x79) // F10
}

/// Where captures go when no folder is chosen: Screenshots in Sharecrab's folder, on Linux in the person's pictures.
pub fn own_screenshots() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(pictures) = crate::sys::files::pictures_folder() {
        return pictures;
    }
    data_dir().join("Screenshots")
}

/// The folder is Sharecrab's own screenshots folder, or a link (junction) that leads there.
pub fn leads_to_own_screenshots(p: &Path) -> bool {
    match (std::fs::canonicalize(p), std::fs::canonicalize(own_screenshots())) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The app's own folder: Documents\Sharecrab, on Linux where the desktop keeps what programs own.
/// The test build uses it too.
pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    #[cfg(target_os = "linux")]
    if let Some(own) = crate::sys::files::own_folder() {
        return DIR.get_or_init(|| own).clone();
    }
    DIR.get_or_init(|| own_folder(&documents_dirs(), &std::env::temp_dir())).clone()
}

/// Take Sharecrab's own files off: settings, history, logs and model. Pictures and recordings stay,
/// in the folder that's returned.
pub fn remove_own_files() -> PathBuf {
    let d = data_dir();
    for name in ["settings.json", "history.jsonl", "history.lock", "moving.json"] {
        let _ = std::fs::remove_file(d.join(name));
    }
    for dir in ["Thumbnails", "Backup", "ShareX comparison", crate::keptedits::FOLDER] {
        let _ = std::fs::remove_dir_all(d.join(dir));
    }
    let _ = std::fs::remove_file(d.join("Models").join("u2netp.onnx"));
    let _ = std::fs::remove_dir(d.join("Models"));
    let logs = d.join("Logs");
    if let Ok(files) = std::fs::read_dir(&logs) {
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("Sharecrab-Log-") && name.ends_with(".txt") {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
    let _ = std::fs::remove_dir(logs);
    d
}

/// The places Documents can be: in the person's folder, and where Windows says it was moved to
/// (another drive, OneDrive).
pub fn documents_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    #[cfg(windows)]
    let moved = {
        use crate::install::{known_folder, KnownFolder};
        // Another USERPROFILE than Windows' own was set to keep a run apart: it stays in there.
        (home == known_folder(KnownFolder::Profile)).then(|| known_folder(KnownFolder::Documents)).flatten()
    };
    #[cfg(not(windows))]
    let moved = None;
    home.map(|h| h.join("Documents")).into_iter().chain(moved).collect()
}

/// Sharecrab's folder in Documents: where it is already, else in the last of `documents` (where
/// they are now). It was in the temporary folder when Documents had been moved; the settings and
/// the history come over from there, and captures stay where the history finds them.
fn own_folder(documents: &[PathBuf], temp: &Path) -> PathBuf {
    let temp = temp.join("Sharecrab");
    // (Only for now when their drive isn't there yet: a new folder in the old place would stay in use.)
    let there = || documents.last().filter(|d| d.is_dir()).map(|d| d.join("Sharecrab"));
    let Some(own) = documents.iter().map(|d| d.join("Sharecrab")).find(|d| d.is_dir()).or_else(there) else { return temp };
    if !own.join("settings.json").exists() && temp.join("settings.json").is_file() && std::fs::create_dir_all(&own).is_ok() {
        for name in ["history.jsonl", "settings.json"] {
            if !own.join(name).exists() {
                let _ = std::fs::copy(temp.join(name), own.join(name));
            }
        }
    }
    own
}

/// `record_mic` value meaning Windows' default microphone.
pub const DEFAULT_MIC: &str = "Windows default microphone";

/// The kinds of video a recording can be (`Settings::video_codec`), under the names that Sharecrab up
/// to 0.4.7 knows too: it takes any other as one that only ffmpeg makes.
pub const H264: &str = "libx264";
pub const H265: &str = "libx265";

/// Those that a recording can be in this program. Where it has none of them, it's VP9 (`movie::WEBM_ONLY`).
pub const RECORDS: &[&str] = if WEBM_ONLY {
    &[]
} else if cfg!(any(windows, feature = "hevc")) {
    &[H264, H265]
} else {
    &[H264]
};

/// A kind of video as it's shown.
pub fn codec_label(codec: &str) -> &'static str {
    if codec == H265 && RECORDS.contains(&H265) { "H.265" } else { by_kind("H.264", "VP9") }
}

/// The kind of video for a setting that names one of ffmpeg's encoders, as Sharecrab's settings did
/// up to 0.4.7 and ShareX's do.
pub fn codec_of(name: &str) -> &'static str {
    if name.contains("265") || name.contains("hevc") { H265 } else { H264 }
}

fn read_codec<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    <String as serde::Deserialize>::deserialize(d).map(|name| codec_of(&name).into())
}

/// The bitrate that fits a recording. No single number is right for everything: it has to grow
/// with the pixels per second. Measured here (off screen, H.264, 1080p and 1440p at 30 and 60
/// fps): 0.14 bits per pixel keeps hard, game-like motion at about 34.5 dB (0.055 gave 30.5, 0.2
/// gave 36.5), and the encoder spends far less when it doesn't need it (scrolling text used a
/// third of it, a still screen almost nothing). Never below 10,000.
/// The quality levels for recordings: name, bits per pixel, most kbps, and what was measured
/// (2560 x 1440 at 30 frames, off screen, brightness PSNR on game-like motion and scrolling text).
pub const VIDEO_QUALITY: [(&str, f64, u32, &str); 3] = [
    ("Standard", 0.14, 80_000, "game-like motion 35.1 dB, text 54.9 dB; about 14 Mbps on hard motion at 1440p"),
    ("High", 0.4, 160_000, "42.9 dB and 66.0 dB; about 36 Mbps (270 MB a minute) on hard motion at 1440p"),
    ("Highest", 0.7, 200_000, "45.0 dB and 67.9 dB, close to the original; about 49 Mbps (365 MB a minute) on hard motion at 1440p"),
];

/// The bitrate for a recording at a quality level (see VIDEO_QUALITY); still screens use far less.
pub fn quality_bitrate_kbps(w: i32, h: i32, fps: u32, level: u8) -> u32 {
    let (_, bpp, most, _) = VIDEO_QUALITY[(level as usize).min(2)];
    ((w.max(1) as f64 * h.max(1) as f64 * fps.max(1) as f64 * bpp / 1000.0).round() as u32).clamp(10_000, most)
}

#[cfg(test)]
pub fn auto_bitrate_kbps(w: i32, h: i32, fps: u32) -> u32 {
    ((w.max(1) as f64 * h.max(1) as f64 * fps.max(1) as f64 * 0.14 / 1000.0).round() as u32).clamp(10_000, 80_000)
}

/// "When an update is found" in About: the choices, from the least to the most done by itself.
pub const UPDATE_WHEN: [&str; 4] = ["Tray dot only", "Notify", "Download and notify", "Install silently"];

impl Settings {
    /// The choice of UPDATE_WHEN these settings make (they were three switches before).
    pub fn update_when(&self) -> usize {
        if self.auto_install_update {
            3
        } else if self.auto_download_update {
            2
        } else {
            usize::from(self.notify_update)
        }
    }

    pub fn set_update_when(&mut self, k: usize) {
        self.notify_update = k >= 1;
        self.auto_download_update = k >= 2;
        self.auto_install_update = k == 3;
    }

    /// The bitrate for a recording of this size.
    pub fn bitrate_for(&self, w: i32, h: i32, fps: u32) -> u32 {
        if self.auto_bitrate { quality_bitrate_kbps(w, h, fps, self.video_quality) } else { self.native_bitrate_kbps }
    }
    /// The microphone, chosen in Settings. Replay's tick never comes back with it: going to or
    /// from "None" takes the tick away, so replay only listens when the person says so.
    pub fn set_record_mic(&mut self, name: String) {
        if self.record_mic.trim().is_empty() || name.is_empty() {
            self.replay_mic = false;
        }
        self.record_mic = name;
    }

    /// The sound a recording should take, from these settings.
    pub fn audio_plan(&self) -> crate::audio::AudioPlan {
        let mic = match self.record_mic.trim() {
            "" => None,
            m if m == DEFAULT_MIC => Some(String::new()),
            m => Some(m.to_string()),
        };
        crate::audio::AudioPlan {
            mic,
            desktop: self.record_desktop_audio,
            wav_files: self.audio_wav_files,
            mic_volume: self.mic_volume.min(400) as f32 / 100.0,
            desktop_volume: self.desktop_volume.min(400) as f32 / 100.0,
        }
    }

    /// How recordings show the webcam, when they do.
    pub fn cam_plan(&self) -> Option<crate::webcam::CamPlan> {
        self.webcam.then(|| crate::webcam::CamPlan {
            device: self.webcam_device.clone(),
            corner: self.webcam_corner,
            round: self.webcam_round,
            width: self.webcam_width,
            margin: self.webcam_margin,
            mirror: self.webcam_mirror,
        })
    }

    pub fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    /// The settings as a file holds them: a settings file, or the one in a backup.
    pub fn parse(text: &str) -> serde_json::Result<Settings> {
        let (mut s, unknown) = crate::newer::read::<Settings>(text)?;
        // Uploads go to a service of a later version: never to a public one instead. (Without an
        // uploader of one's own, that says it isn't set up.)
        if unknown.iter().any(|name| name == "service") {
            s.service = Service::Custom;
        }
        s.install_only_what_is_downloaded(text);
        Ok(s.from_file())
    }

    /// A file from before updates could be installed silently doesn't say so. With downloads off there, that is off.
    fn install_only_what_is_downloaded(&mut self, file: &str) {
        self.auto_install_update &= self.auto_download_update || file.contains("\"auto_install_update\"");
    }

    /// What the settings file itself holds.
    fn kept(path: &Path) -> Kept {
        let bytes = match crate::tasks::when_free(crate::tasks::SHORT_WAIT, crate::sys::files::used, || std::fs::read(path)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Kept::Nothing,
            Err(e) => return Kept::Closed(e),
        };
        let whole = String::from_utf8(bytes).ok().and_then(|text| Settings::parse(&text).ok().map(|s| (s, text)));
        whole.map_or(Kept::Damaged, |(s, text)| Kept::Whole(Box::new(s), text))
    }

    /// The settings in a file and its text. If the file is missing or damaged, the
    /// last good copy.
    fn read(path: &Path) -> Option<(Settings, String)> {
        match Self::kept(path) {
            Kept::Whole(s, text) => Some((*s, text)),
            _ => Self::last_good(path),
        }
    }

    fn last_good(path: &Path) -> Option<(Settings, String)> {
        crate::backup::last_good(path).and_then(|t| Settings::parse(&t).ok().map(|s| (s, t)))
    }

    /// The same, and it's said when the file is there but not to be read. What is held then is not what the
    /// person chose last.
    fn read_aloud(path: &Path) -> Option<(Settings, String)> {
        let (why, closed) = match Self::kept(path) {
            Kept::Whole(s, text) => return Some((*s, text)),
            Kept::Nothing => return Self::last_good(path),
            Kept::Damaged => ("it is damaged".to_string(), false),
            Kept::Closed(e) => (e.to_string(), true),
        };
        let good = Self::last_good(path);
        let used = if good.is_some() { "the copy from before the last change" } else { "the usual settings" };
        say(format!("Couldn't read {}: {why}. Sharecrab uses {used}.", path.display()));
        let (s, text) = good.unwrap_or_default();
        Some((Settings { stands_in: closed, ..s }, text))
    }

    /// `editor_format` as the file has it, for the viewer, which is mostly a program of its own.
    pub fn kept_editor_format() -> String {
        Self::read(&Self::path()).map(|(s, _)| s.editor_format).unwrap_or_default()
    }

    /// From the viewer. The running Sharecrab writes the settings it holds, so it's told; without
    /// one, the file is written here.
    pub fn keep_editor_format(name: &str) {
        if crate::native::format_to_running(name) {
            return;
        }
        let mut s = Self::read_aloud(&Self::path()).map(|(s, _)| s).unwrap_or_default();
        s.editor_format = name.into();
        s.write(&Self::path());
    }

    pub fn load() -> Settings {
        let Some((mut s, text)) = Self::read_aloud(&Self::path()) else {
            return Settings::default();
        };
        // Settings saved before services existed: keep a custom uploader that was set up.
        if !text.contains("\"service\"") && !s.uploader.request_url.is_empty() {
            s.service = Service::Custom;
        }
        // Two rows with the same keys can't both work (the second looked "taken by another
        // program"): keep the first, leave the later one without a key to pick.
        let mut changed = s.clear_duplicate_hotkeys();
        // The update switches as a mix no choice of "When an update is found" covers (download on,
        // notify off): the choice they show, so it does what it says.
        let before = (s.notify_update, s.auto_download_update, s.auto_install_update);
        s.set_update_when(s.update_when());
        changed |= before != (s.notify_update, s.auto_download_update, s.auto_install_update);
        // A screenshots folder that is only a link to Sharecrab's own (ShareX's old folder, left as
        // a link when its files moved over): use Sharecrab's own path.
        if !s.screenshots_folder.is_empty() && leads_to_own_screenshots(Path::new(s.screenshots_folder.trim())) {
            s.screenshots_folder.clear();
            changed = true;
        }
        // Settings saved while big screenshots became JPEGs by default: keep them lossless now,
        // once (a later choice to switch it back on stays).
        // An MP4 recording also made an animated WebP beside it, which looked like a second (GIF)
        // recording: off once; switching it on again in Recording settings stays.
        if !s.exact_copy_default_off {
            s.exact_copy = false;
            s.exact_copy_default_off = true;
            changed = true;
        }
        if !s.bitrate_restored {
            if s.native_bitrate_kbps == 6_000 {
                s.native_bitrate_kbps = 10_000;
            }
            s.bitrate_restored = true;
            changed = true;
        }
        if !s.lossless_default_applied {
            s.auto_jpeg = false;
            s.lossless_default_applied = true;
            changed = true;
        }
        changed |= s.turn_gradients_off();
        changed |= s.name_the_program();
        changed |= s.add_text_hotkey(crate::native::hotkey_free);
        if changed {
            s.save();
        }
        s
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

    /// The settings in a backup, to take the place of `here`: what an older backup doesn't know stays as it is on
    /// this PC. Also gives what was switched off (`only_as_in`).
    pub fn restored(text: &str, here: &Settings) -> serde_json::Result<(Settings, Vec<String>)> {
        let mut file: serde_json::Value = serde_json::from_str(text)?;
        let held = |s: Settings| crate::newer::value(&s.for_file());
        let (old, new, here_now) = (held(Settings::parse("{}")?)?, held(Settings::default())?, held(here.clone())?);
        if let (Some(file), serde_json::Value::Object(here)) = (file.as_object_mut(), here_now) {
            for (name, value) in here {
                // (Where an older file means something else than a new one, `load` brings it up to date.)
                if !file.contains_key(&name) && old.get(&name) == new.get(&name) {
                    file.insert(name, value);
                }
            }
        }
        let mut s = Settings::parse(&file.to_string())?;
        let off = s.keep_from(here);
        s.install_only_what_is_downloaded(text);
        // Replay's hotkey from here doesn't take the keys of another one.
        let used: Vec<_> = s.hotkeys.iter().filter(|h| h.action != Action::SaveReplay).map(Hotkey::combo).collect();
        s.hotkeys.iter_mut().filter(|h| h.action == Action::SaveReplay && used.contains(&h.combo())).for_each(|h| h.key = 0);
        Ok((s, off))
    }

    fn keep_from(&mut self, here: &Settings) -> Vec<String> {
        // Answered questions stay answered.
        self.sharex_import_asked = true;
        (self.autostart_listed, self.print_screen_claimed) = (here.autostart_listed, here.print_screen_claimed);
        self.search_pictures &= here.search_pictures;
        if self.editor_format.is_empty() {
            self.editor_format = here.editor_format.clone();
        }
        // Its gradients are from before they were off for everybody.
        if !std::mem::replace(&mut self.gradients_off_applied, true) {
            self.gradients = here.gradients;
        }
        self.only_as_in(here)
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
        let to = |s: &Settings| (s.service, s.uploader.clone(), s.catbox_userhash.clone(), s.vgyme_user_key.clone());
        // (Uploads that wait for an answer here don't go by themselves.)
        let asks = |s: &Settings| [s.before_upload_window, s.after_capture_window, s.quick_task_menu];
        let asked = self.before_upload_window || asks(self).iter().zip(asks(here)).all(|(file, here)| *file >= here);
        if self.upload_image && !(here.upload_image && to(self) == to(here) && asked) {
            self.upload_image = false;
            // Switched on again, they ask as before.
            [self.before_upload_window, self.after_capture_window, self.quick_task_menu] = std::array::from_fn(|n| asks(self)[n] || asks(here)[n]);
            off.push(format!("Upload every capture after it's taken ({}): switch it on in Settings › Destinations.", self.service.label()));
        }
        let shares = |s: &Settings| (s.share_service, s.share_custom.clone(), s.pushbullet_token.clone());
        if self.share_url && !(here.share_url && shares(self) == shares(here)) {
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
        // (A folder on another computer: each capture would go there.)
        let folder = self.screenshots_folder.trim_start().replace('/', r"\");
        if self.screenshots_folder != here.screenshots_folder && [r"\\", r"\??\"].iter().any(|net| folder.starts_with(net)) {
            let theirs = std::mem::replace(&mut self.screenshots_folder, here.screenshots_folder.clone());
            off.push(format!("The screenshots folder ({theirs}): choose it in Settings › Files and folders."));
        }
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
    fn add_text_hotkey(&mut self, free: fn(&Hotkey) -> bool) -> bool {
        if std::mem::replace(&mut self.text_hotkey_added, true) {
            return false;
        }
        let new = text_hotkey();
        if !self.hotkeys.iter().any(|h| h.combo() == new.combo()) && free(&new) {
            self.hotkeys.push(new);
        }
        true
    }

    /// Switch replay on or off. The first time on, its hotkey is added: without keys when they are in
    /// use, here or in another program (`free` asks Windows).
    pub fn set_replay(&mut self, on: bool, free: fn(&Hotkey) -> bool) {
        self.replay = on;
        if !on || std::mem::replace(&mut self.replay_hotkey_added, true) || self.hotkeys.iter().any(|h| h.action == Action::SaveReplay) {
            return;
        }
        let mut new = replay_hotkey();
        if self.hotkeys.iter().any(|h| h.combo() == new.combo()) || !free(&new) {
            new.key = 0;
        }
        self.hotkeys.push(new);
    }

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
            if !before.request_url.is_empty() && !list.iter().any(|u| u.name == before.name) {
                list.push(before.clone());
            }
        } else if let Some(at) = list.iter().position(|u| u == before).or_else(|| list.iter().position(|u| u.name == before.name)) {
            list[at] = self.uploader.clone();
        }
    }

    /// Give later rows that repeat an earlier row's keys no key ("None"). True when any changed.
    pub fn clear_duplicate_hotkeys(&mut self) -> bool {
        let mut seen = Vec::new();
        let mut changed = false;
        for hk in &mut self.hotkeys {
            if hk.key == 0 {
                continue;
            }
            let combo = hk.combo();
            if seen.contains(&combo) {
                hk.key = 0;
                changed = true;
            } else {
                seen.push(combo);
            }
        }
        changed
    }

    pub fn save(&self) {
        #[cfg(windows)]
        crate::viewer::set_preferred(self.internal_viewer);
        self.write(&Self::path());
    }

    /// With replay's action in the fields of its own.
    fn for_file(mut self) -> Settings {
        let new = |a: Action| a == Action::SaveReplay;
        self.replay_rows = self.hotkeys.iter().cloned().enumerate().filter(|(_, h)| new(h.action)).collect();
        self.replay_buttons = self.toolbar_actions.iter().enumerate().filter(|(_, a)| new(**a)).map(|(i, _)| i).collect();
        self.hotkeys.retain(|h| !new(h.action));
        self.toolbar_actions.retain(|a| !new(*a));
        self
    }

    fn from_file(mut self) -> Settings {
        for (i, h) in std::mem::take(&mut self.replay_rows) {
            self.hotkeys.insert(i.min(self.hotkeys.len()), h);
        }
        for i in std::mem::take(&mut self.replay_buttons) {
            self.toolbar_actions.insert(i.min(self.toolbar_actions.len()), Action::SaveReplay);
        }
        self
    }

    /// The new text of the settings file, with what a newer Sharecrab left in it.
    fn file_text(&self, path: &Path) -> serde_json::Result<String> {
        use crate::newer::{keep, reads, value};
        let mut new = value(&self.clone().for_file())?;
        if let Some((was, text)) = Self::read(path) {
            new = keep(
                &serde_json::from_str(&text)?,
                &value(&was.for_file())?,
                new,
                &[
                    ("hotkeys", reads::<Hotkey>),
                    ("replay_rows", reads::<(usize, Hotkey)>),
                    ("toolbar_actions", reads::<Action>),
                    ("custom_uploaders", reads::<Uploader>),
                    ("actions", reads::<ExternalAction>),
                ],
            );
        }
        serde_json::to_string_pretty(&new)
    }

    /// Whether the file holds them now.
    fn write(&self, path: &Path) -> bool {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let kept = Self::kept(path);
        let Ok(text) = self.file_text(path) else { return false };
        // A file that these settings don't come from is never lost: it gets another name.
        static ASIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let aside = match &kept {
            Kept::Nothing | Kept::Closed(_) => false,
            Kept::Damaged => true,
            Kept::Whole(_, old) if *old == text => return true, // nothing changed
            Kept::Whole(..) => self.stands_in && !ASIDE.swap(true, std::sync::atomic::Ordering::Relaxed),
        };
        if let Kept::Closed(e) = kept {
            return crate::backup::check(path, Err(e));
        }
        if aside {
            match crate::backup::set_aside(path) {
                Ok(Some(to)) => say(format!("The settings file that couldn't be read is kept as {}.", to.display())),
                Ok(None) => {}
                Err(e) => return crate::backup::check(path, Err(e)),
            }
        }
        // Keep the previous copy (and a weekly one) in Backup\. A damaged one
        // would take the place of the last good copy.
        if matches!(kept, Kept::Whole(..)) {
            crate::backup::before_save(path, self.backup_cleanup.then_some(self.backup_keep as usize));
        }
        crate::backup::check(path, crate::tasks::write_whole(path, text.as_bytes()))
    }

    pub fn screenshots_root(&self) -> PathBuf {
        if self.screenshots_folder.trim().is_empty() {
            own_screenshots()
        } else {
            PathBuf::from(self.screenshots_folder.trim())
        }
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

    /// Documents on another drive: Sharecrab's folder is there, with what it had kept before.
    #[test]
    fn documents_can_be_moved() {
        let base = std::env::temp_dir().join(format!("sharecrab-docs-{}", crate::naming::random_u64()));
        let (home, moved, temp) = (base.join("home"), base.join("moved"), base.join("temp"));
        for d in [&home, &moved, &temp.join("Sharecrab").join("Screenshots")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let both = [home.clone(), moved.clone()];
        assert_eq!(own_folder(&[], &temp), temp.join("Sharecrab"));
        assert_eq!(own_folder(&both, &temp), moved.join("Sharecrab"));
        assert_eq!(own_folder(&[home.clone(), base.join("drive that is gone")], &temp), temp.join("Sharecrab"));
        let was = |n: &str| temp.join("Sharecrab").join(n);
        for n in ["settings.json", "history.jsonl", "Screenshots/a.png"] {
            std::fs::write(was(n), n).unwrap();
        }
        assert_eq!(own_folder(&both, &temp), moved.join("Sharecrab"));
        assert_eq!(std::fs::read_to_string(moved.join("Sharecrab").join("settings.json")).unwrap(), "settings.json");
        assert!(moved.join("Sharecrab").join("history.jsonl").is_file() && was("Screenshots/a.png").is_file());
        // One in the old place stays in use.
        std::fs::create_dir_all(home.join("Sharecrab")).unwrap();
        assert_eq!(own_folder(&both, &base), home.join("Sharecrab"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Settings that couldn't be read at the start aren't written over: not while the file can't be opened, and
    /// then it's kept under another name. The same for a damaged one.
    #[test]
    fn a_file_that_was_not_read_is_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-not-read-{}", crate::naming::random_u64()));
        let (path, held) = (dir.join("settings.json"), dir.join("held.json"));
        let aside = |n: &str| std::fs::read_to_string(dir.join(format!("Backup/settings (not read){n}.json")));
        assert!(Settings { jpeg_quality: 61, ..Default::default() }.write(&path));
        let chosen = std::fs::read_to_string(&path).unwrap();
        // (A folder in its place can't be opened as a file.)
        std::fs::rename(&path, &held).unwrap();
        std::fs::create_dir(&path).unwrap();
        let (s, _) = Settings::read_aloud(&path).unwrap();
        assert!(s.stands_in && s.jpeg_quality != 61 && !s.write(&path));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&held, &path).unwrap();
        assert!(s.write(&path) && aside("").unwrap() == chosen);
        assert!(Settings { jpeg_quality: 62, ..s }.write(&path) && aside(" (1)").is_err());
        std::fs::write(&path, "{\"jpeg_quality\": 63").unwrap();
        let (s, _) = Settings::read_aloud(&path).unwrap();
        assert!(s.write(&path) && aside(" (1)").unwrap().contains("63"));
        assert!(unsaid().iter().filter(|says| says.contains("sharecrab-not-read-")).count() >= 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A damaged settings file gives the last good copy, and never takes that copy's place.
    #[test]
    fn a_damaged_file_leaves_the_good_copy() {
        let dir = std::env::temp_dir().join(format!("sharecrab-settings-{}", crate::naming::random_u64()));
        let path = dir.join("settings.json");
        let with = |jpeg_quality| Settings { jpeg_quality, ..Default::default() };
        let quality = || Settings::read(&path).map(|(s, _)| s.jpeg_quality);
        assert_eq!(quality(), None);
        with(61).write(&path);
        with(62).write(&path);
        assert_eq!(quality(), Some(62));
        for damaged in ["", "{\"jpeg_quality\": 6", "\0\0\0\0"] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(quality(), Some(61), "the copy from before the last save");
            with(63).write(&path);
            assert_eq!(quality(), Some(63));
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(quality(), Some(61), "still that copy");
        }
        // A place that can't be written is said.
        let blocked = dir.join("settings.json").join("settings.json");
        assert!(with(64).write(&path) && !with(64).write(&blocked));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The three old update switches show as the choice that does the same; each choice gives them back.
    #[test]
    fn update_when_keeps_the_old_switches() {
        let with = |download, install, notify| Settings { auto_download_update: download, auto_install_update: install, notify_update: notify, ..Default::default() }.update_when();
        assert_eq!(Settings::default().update_when(), 3, "silent install was on by default");
        assert_eq!(with(false, false, false), 0);
        assert_eq!(with(false, false, true), 1);
        assert_eq!(with(true, false, true), 2);
        assert_eq!(with(true, true, false), 3);
        assert_eq!(with(false, true, true), 3);
        let mut mixed = Settings { auto_download_update: true, auto_install_update: false, notify_update: false, ..Default::default() };
        mixed.set_update_when(mixed.update_when());
        assert!(mixed.notify_update, "download on, notify off: notifies, as its choice says");
        // From before there was a silent install.
        let off = r#"{"auto_download_update": false, "notify_update": true}"#;
        assert_eq!(Settings::parse(off).unwrap().update_when(), 1);
        assert_eq!(Settings::restored(off, &Settings::default()).unwrap().0.update_when(), 1);
        assert_eq!(Settings::parse("{}").unwrap().update_when(), 3);
        for k in 0..UPDATE_WHEN.len() {
            let mut s = Settings::default();
            s.set_update_when(k);
            assert_eq!(s.update_when(), k);
        }
    }

    #[test]
    fn own_screenshots_folder_is_recognised() {
        let own = own_screenshots();
        std::fs::create_dir_all(&own).unwrap();
        assert!(leads_to_own_screenshots(&own));
        // Its parent spelled another way still leads there.
        assert!(leads_to_own_screenshots(&own.parent().unwrap().join(".").join(own.file_name().unwrap())));
        let other = std::env::temp_dir().join("sharecrab-not-own-screens");
        std::fs::create_dir_all(&other).unwrap();
        assert!(!leads_to_own_screenshots(&other));
        assert!(!leads_to_own_screenshots(Path::new(r"Z:\does\not\exist")));
        let _ = std::fs::remove_dir(&other);
    }

    #[test]
    fn repeated_hotkeys_lose_their_keys() {
        let mut s = Settings::default();
        let first = s.hotkeys[0].clone();
        s.hotkeys.push(Hotkey { action: Action::ActiveMonitor, ..first.clone() });
        assert!(s.clear_duplicate_hotkeys());
        assert_eq!(s.hotkeys[0], first);
        assert_eq!(s.hotkeys.last().unwrap().key, 0);
        assert!(!s.clear_duplicate_hotkeys());
    }

    #[test]
    fn automatic_bitrate_follows_size_and_rate() {
        assert_eq!(auto_bitrate_kbps(1920, 1080, 30), 10_000);
        assert_eq!(auto_bitrate_kbps(1920, 1080, 60), 17_418);
        assert!((15_000..16_000).contains(&auto_bitrate_kbps(2560, 1440, 30)));
        assert_eq!(auto_bitrate_kbps(2560, 1440, 60), 2 * auto_bitrate_kbps(2560, 1440, 30));
        assert_eq!(auto_bitrate_kbps(100, 100, 30), 10_000);
        assert_eq!(quality_bitrate_kbps(2560, 1440, 30, 0), auto_bitrate_kbps(2560, 1440, 30));
        assert_eq!(quality_bitrate_kbps(2560, 1440, 30, 1), 44_237);
        assert_eq!(quality_bitrate_kbps(3840, 2160, 60, 2), 200_000);
        assert_eq!(quality_bitrate_kbps(3840, 2160, 60, 9), 200_000);
        let s = Settings::default();
        assert_eq!(s.bitrate_for(1920, 1080, 30), 10_000);
        // Settings saved by the version with 6,000: automatic now, and 10,000 again without it.
        let old: Settings = serde_json::from_str(r#"{"native_bitrate_kbps": 6000}"#).unwrap();
        assert!(old.auto_bitrate && !old.bitrate_restored);
    }

    /// Nothing listens or records until it's switched on, also with settings from before.
    #[test]
    fn replay_is_off_until_it_is_switched_on() {
        let old: Settings = serde_json::from_str(r#"{"record_mic": "My microphone", "record_desktop_audio": true}"#).unwrap();
        for mut s in [Settings::default(), old] {
            assert!(!s.replay && !s.replay_mic && s.replay_seconds == 30);
            let before = s.hotkeys.clone();
            s.set_replay(false, |_| true);
            assert_eq!(s.hotkeys, before);
            s.set_replay(true, |_| true);
            assert!(s.replay && !s.replay_mic);
            assert_eq!(s.hotkeys.last().map(|h| h.text()), Some("Ctrl + Shift + F10".into()));
            // Removed later, it stays away.
            s.hotkeys.pop();
            s.set_replay(false, |_| true);
            s.set_replay(true, |_| true);
            assert_eq!(s.hotkeys, before);
        }
        // Keys that do something else keep doing it: replay's are to be chosen.
        let mut s = Settings::default();
        s.set_replay(true, |_| false);
        assert_eq!(s.hotkeys.last().map(|h| (h.action, h.key)), Some((Action::SaveReplay, 0)));
    }

    /// An older Sharecrab can still read the file, and nothing changes its place in this one.
    #[test]
    fn replays_action_is_kept_apart_in_the_file() {
        let mut s = Settings::default();
        s.hotkeys.insert(1, replay_hotkey());
        s.toolbar_actions.insert(0, Action::SaveReplay);
        s.toolbar_actions.push(Action::SaveReplay);
        let file = serde_json::to_value(s.clone().for_file()).unwrap();
        assert!(!format!("{}{}", file["hotkeys"], file["toolbar_actions"]).contains("SaveReplay"));
        let back = serde_json::from_value::<Settings>(file).unwrap().from_file();
        assert_eq!((&back.hotkeys, &back.toolbar_actions), (&s.hotkeys, &s.toolbar_actions));
        assert!(back.replay_rows.is_empty() && back.replay_buttons.is_empty());
    }

    #[test]
    fn an_action_of_a_later_version_is_left_out() {
        let s = Settings { jpeg_quality: 61, toolbar_actions: vec![Action::Region, Action::Ocr], ..Default::default() };
        let mut file = serde_json::to_value(&s).unwrap();
        let mut row = file["hotkeys"][0].clone();
        row["action"] = "FromLater".into();
        file["hotkeys"].as_array_mut().unwrap().insert(1, row);
        file["toolbar_actions"].as_array_mut().unwrap().insert(0, "FromLater".into());
        let back: Settings = serde_json::from_str(&file.to_string()).unwrap();
        assert_eq!((back.jpeg_quality, &back.hotkeys, &back.toolbar_actions), (61, &s.hotkeys, &s.toolbar_actions));
    }

    /// This version saves over the settings of a newer one: only what was changed here is new.
    #[test]
    fn what_a_newer_version_wrote_stays() {
        let dir = std::env::temp_dir().join(format!("sharecrab-newer-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let own = Settings { upload_image: true, ocr_scale: 1.7, custom_uploaders: vec![Uploader::default()], ..Default::default() };
        assert!(own.write(&path));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, serde_json::to_string_pretty(&own.clone().for_file()).unwrap(), "nothing new: written as ever");
        let mut newer: serde_json::Value = serde_json::from_str(&text).unwrap();
        newer["tomorrow"] = serde_json::json!({ "on": true, "many": [1, 2] });
        newer["service"] = "FromLater".into();
        newer["image_format"] = "FromLater".into();
        newer["uploader"]["retries"] = 3.into();
        newer["custom_uploaders"][0]["retries"] = 4.into();
        newer["custom_uploaders"].as_array_mut().unwrap().push(serde_json::json!({ "name": "later", "headers": 1 }));
        newer["replay_rows"] = serde_json::json!([[2, { "action": "SaveReplay", "ctrl": true, "alt": false, "shift": false, "win": false, "key": 121, "mouse": true }]]);
        newer["hotkeys"][0]["mouse"] = true.into();
        newer["hotkeys"][1]["action"] = "FromLater".into();
        std::fs::write(&path, serde_json::to_string_pretty(&newer).unwrap()).unwrap();

        let mut s = Settings::read(&path).unwrap().0;
        assert_eq!((s.service, s.image_format, s.upload_image, s.ocr_scale), (Service::Custom, ImageFormat::Png, true, 1.7));
        assert_eq!((s.hotkeys.len(), s.custom_uploaders.len()), (own.hotkeys.len(), 1), "replay's is there, one is not known");
        assert!(s.write(&path));
        let there = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(there(), newer, "nothing was changed");

        s.jpeg_quality = 61;
        s.uploader.name = "mine".into();
        s.hotkeys[0].key = 0x41;
        assert!(s.write(&path));
        newer["jpeg_quality"] = 61.into();
        newer["uploader"]["name"] = "mine".into();
        newer["hotkeys"][0]["key"] = 0x41.into();
        assert_eq!(there(), newer, "only this was changed");
        s.hotkeys.remove(1);
        assert!(s.write(&path));
        newer["hotkeys"].as_array_mut().unwrap().remove(2);
        newer["replay_rows"][0][0] = 1.into();
        assert_eq!(there(), newer, "replay's hotkey is in another row");
        // A choice made here takes the place of the one that isn't known.
        s.service = Service::Imgur;
        assert!(s.write(&path));
        newer["service"] = "Imgur".into();
        assert_eq!(there(), newer);
        // The copy in Backup is a good one too.
        std::fs::write(&path, "").unwrap();
        assert!(s.write(&path));
        assert_eq!(there(), newer);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Settings and ShareX files that name an encoder of ffmpeg's: the nearest kind there is now.
    #[test]
    fn older_encoder_names_become_the_nearest_kind() {
        for (old, new) in [("libx264", H264), ("h264_nvenc", H264), ("libvpx-vp9", H264), ("libvpx", H264), ("libxvid", H264), ("", H264), ("libx265", H265), ("hevc_nvenc", H265), ("hevc_amf", H265), ("hevc_qsv", H265), (H264, H264), ("H.264", H264), ("H.265", H265), (H265, H265)] {
            assert_eq!(codec_of(old), new, "{old}");
        }
        // Settings with what is gone now still open, with everything else in them.
        let s: Settings = serde_json::from_str(r#"{"video_codec":"libx265","recorder_native":false,"record_crf":20,"record_preset":"slow","gif_stats_mode":"diff","record_fps":60}"#).unwrap();
        assert_eq!((s.video_codec.as_str(), s.record_fps), (H265, 60));
        // 0.4.7 looks for these words.
        assert_eq!((H264, H265), ("libx264", "libx265"));
    }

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
        assert_eq!(s.hotkeys, [keys]);
        // It's brought up to date as an older file is.
        assert!(!s.text_hotkey_added && !s.lossless_default_applied);
        file["hotkeys"] = serde_json::json!([own]);
        file["saved_themes"] = serde_json::json!([]);
        let s = read(&file);
        assert!(s.saved_themes.is_empty());
        assert_eq!(s.hotkeys.iter().map(|h| (h.action, h.key != 0)).collect::<Vec<_>>().into_iter().filter(|h| h.1).collect::<Vec<_>>(), [(Action::Region, true)]);
    }

    #[test]
    fn a_backup_keeps_the_replay_key_and_button() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("sharecrab-replay-backup-test-{}", crate::naming::random_u64()));
        let (file, zipped) = (dir.join("settings.json"), dir.join("backup.zip"));
        let mut s = Settings { hotkeys: default_hotkeys(), ..Default::default() };
        s.hotkeys.insert(2, replay_hotkey());
        s.toolbar_actions.insert(1, Action::SaveReplay);
        assert!(s.write(&file));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zipped).unwrap());
        zip.start_file("settings.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&std::fs::read(&file).unwrap()).unwrap();
        zip.finish().unwrap();
        // Opened, then saved as the settings and read at the next start.
        let text = crate::backup::read(&zipped).unwrap().unwrap().settings.unwrap();
        let restored = Settings::restored(&text, &Settings::default()).unwrap().0;
        assert!(restored.write(&file));
        let (again, _) = Settings::read(&file).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((again.hotkeys, again.toolbar_actions), (s.hotkeys, s.toolbar_actions));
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
        s.uploader.request_url = "https://theirs.example".into();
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
        let on = |s: &Settings| [s.upload_image, s.share_url, s.run_actions, s.print_image, s.analyze_image, s.delete_after_upload, s.shorten_url, s.replay, s.replay_mic, s.webcam, !s.record_mic.is_empty(), s.record_desktop_audio, s.backup_cleanup, !s.screenshots_folder.is_empty()];
        let all = Settings {
            upload_image: true,
            share_url: true,
            run_actions: true,
            print_image: true,
            analyze_image: true,
            delete_after_upload: true,
            shorten_url: true,
            replay: true,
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
        assert!(off.is_empty() && on(&own) == [true; 14], "{off:?}");
        let here = Settings { autostart_listed: true, print_screen_claimed: true, record_desktop_audio: false, ..Default::default() };
        let (theirs, off) = Settings::restored(&text, &here).unwrap();
        assert_eq!(on(&theirs), [false; 14]);
        // (The microphone is one line, for recordings and replay.)
        assert_eq!(off.len(), 12 + crate::sys::shows("Print") as usize, "{off:?}");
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
        let mut local = Settings { screenshots_folder: "/pictures".into(), ..Default::default() };
        assert!(local.only_as_in(&here).is_empty() && local.screenshots_folder == "/pictures");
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
            let mut old = read(r#"{"gradients": true}"#);
            old.keep_from(&here);
            assert!(old.gradients == on && !old.turn_gradients_off());
            let mut newer = Settings { gradients: !on, ..Default::default() };
            newer.keep_from(&here);
            assert_eq!(newer.gradients, !on);
        }
    }

    #[test]
    fn older_settings_become_lossless() {
        let old: Settings = serde_json::from_str(r#"{"auto_jpeg": true}"#).unwrap();
        assert!(!old.lossless_default_applied);
        assert!(Settings::default().lossless_default_applied);
        assert!(!Settings::default().auto_jpeg);
    }
}
//! The names that the settings file holds for actions, upload destinations and share services. What each of them is
//! and does is in the tables of action.rs, hosts.rs and shares.rs.

use serde::{Deserialize, Serialize};

crate::every::every! {
    /// (The names are in the settings file: one that is there keeps its name.)
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub enum Action {
        Region,
        DrawRegion,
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
}

crate::every::every! {
    /// In the order they are shown. (The names are in the settings file: one that is there keeps its name.)
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
    pub enum Service {
        #[default]
        Catbox,
        Litterbox,
        Imgur,
        Uguu,
        Vgyme,
        Dropbox,
        OneDrive,
        GoogleDrive,
        Custom,
    }
}

crate::every::every! {
    /// The link-sharing services. Adapted from ShareX (URLSharingServices), changed for Rust.
    /// (The names are in the settings file: one that is there keeps its name. They are ShareX's too.)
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
}

/// What the image editor draws with.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditorStyle {
    /// Red, green, blue, opacity.
    pub color: [u8; 4],
    pub line: f32,
    pub text: f32,
    /// Texts have a background.
    #[serde(default)]
    pub back: bool,
}

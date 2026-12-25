//! The settings, steps and tools that not every system or desktop can have: each is one name in the
//! list and one row in the table below it. What can't be had isn't shown anywhere.

crate::every::every! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Depends {
        TextLanguage,
        HdrScreens,
        VideoKind,
        Ffmpeg,
        BackgroundOnCard,
        StartsWithSystem,
        TestVersions,
        Updates,
        UpdateFound,
        ShowPointer,
        HighlightPointer,
        NetworkMonitor,
        Print,
        SeeThroughWindows,
        WindowList,
        WindowInspector,
        KeepFullscreen,
        Pin,
        ScrollingCapture,
        ActionsToolbar,
        ToolbarButtons,
        RecordingBar,
        QuickTaskMenu,
        GlassEffect,
        BorderlessWindows,
    }
}

impl Depends {
    /// What it's called wherever it's shown, and why some don't have it.
    pub const fn info(self) -> (&'static str, &'static str) {
        const NO_LAYERS: &str = "a Wayland desktop with neither layers nor an X server lets no window lie over the others";
        const PACKED: &str = "a distribution updates the copy that it packed";
        match self {
            Depends::TextLanguage => ("Language", "the text reader on Linux knows the letters of all its languages at once"),
            Depends::HdrScreens => ("HDR screens", "no Linux desktop gives a program the full light of an HDR screen"),
            Depends::VideoKind => ("Video", "H.265 is off in every release, so there is one kind of video to record on Linux"),
            Depends::Ffmpeg => ("ffmpeg", "Sharecrab makes AV1 itself on Linux"),
            Depends::BackgroundOnCard => ("Use the graphics card", "the model for backgrounds runs on the processor on Linux"),
            Depends::StartsWithSystem => (super::words::STARTS, "a copy that isn't installed can't be started by the desktop"),
            Depends::TestVersions => ("Take test versions too", PACKED),
            Depends::Updates => ("Updates", PACKED),
            Depends::UpdateFound => ("When an update is found", PACKED),
            Depends::ShowPointer => ("Show the mouse pointer", "there are no recordings on a desktop that lets nobody film its screens"),
            Depends::HighlightPointer => ("Highlight the mouse pointer", "not every desktop tells where the pointer is"),
            Depends::NetworkMonitor => ("Network monitor", "a system can forbid programs to ping"),
            Depends::Print => ("Print", "there is no printing without a print service"),
            Depends::SeeThroughWindows => ("Capture windows see-through, with their shadow", "it needs a compositor on X11, and Wayland lets no program do it"),
            Depends::WindowList => ("Window", "GNOME on Wayland tells which windows there are only through Sharecrab's extension, which the person switches on"),
            Depends::WindowInspector => ("Window inspector", "GNOME on Wayland tells it only through that extension"),
            Depends::KeepFullscreen => ("Never take me out of fullscreen games", "GNOME on Wayland tells what is in front only through that extension"),
            Depends::Pin => ("Pin to screen", NO_LAYERS),
            Depends::ScrollingCapture => ("Scrolling capture", "not every desktop lets a program see and turn the page"),
            Depends::ActionsToolbar => ("Actions toolbar", NO_LAYERS),
            Depends::ToolbarButtons => ("Buttons on the toolbar", NO_LAYERS),
            Depends::RecordingBar => ("Recording bar", NO_LAYERS),
            Depends::QuickTaskMenu => ("Show the quick task menu (choose each time)", NO_LAYERS),
            Depends::GlassEffect => ("Glass effect", "a desktop must show or blur what is behind a window"),
            Depends::BorderlessWindows => ("Borderless windows", "only X11 lets a program change the windows of others"),
        }
    }

    pub const fn name(self) -> &'static str {
        self.info().0
    }
}

/// Whether a card, a step or a tool with this name is shown here.
pub fn shows(name: &str) -> bool {
    Depends::ALL.into_iter().find(|d| d.name() == name).is_none_or(super::can_have)
}

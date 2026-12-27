//! Every tool of the page, each in one entry. The page asks nothing about a tool that isn't here,
//! so a new tool is a new entry, and one that leaves something open doesn't build.

use super::choices::{self, Choices};
use super::work::{self, Job};
use super::{here, Outcome, ToolPage};
use crate::sys::Depends;
use crate::imgtools as it;
use crate::settings::Settings;
use crate::ui::App;
use gpui::{Context, Div};
use std::path::Path;

/// What the page and the work need to know about a tool.
pub(super) struct Facts {
    pub label: &'static str,
    /// One line on what it does.
    pub about: &'static str,
    pub takes: Takes,
    pub choices: Cards,
    pub does: Does,
    pub saves: Saves,
}

/// The files that a tool works on.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Takes {
    Nothing,
    /// As many as there are, with these endings.
    Pictures(&'static [&'static str]),
    Video,
    Gif,
    File,
    Folder,
}

/// The cards with a tool's own choices.
#[derive(Clone, Copy)]
pub(super) enum Cards {
    None,
    /// Its title, what's said under it, and the controls.
    One(&'static str, &'static str, fn(&mut ToolPage, &Settings, &Context<App>) -> Div),
    Several(fn(&mut ToolPage, &Settings, &crate::icons::Wake, &Context<App>) -> Vec<Div>),
}

/// How a tool does its work.
#[derive(Clone, Copy)]
pub(super) enum Does {
    /// On a thread of its own, once the button with this word is pressed.
    Run(&'static str, fn(&Job, &mut Outcome) -> Result<(), String>),
    /// On the page, in a card of its own.
    Here(fn(&mut ToolPage, &crate::icons::Wake, &mut Context<App>) -> Div),
    /// On the page too, with an answer below it.
    Answers(fn(&mut ToolPage, &crate::icons::Wake, &mut Context<App>) -> Div),
}

/// What it leaves beside the originals.
#[derive(Clone, Copy)]
pub(super) enum Saves {
    Nothing,
    Files,
    /// One file: what its name says in brackets, and its ending.
    One(&'static str, Ending),
}

#[derive(Clone, Copy)]
pub(super) enum Ending {
    Always(&'static str),
    /// Of the kind that a part of the original is saved as.
    Part,
    Chosen(fn(&Choices) -> &'static str),
}

macro_rules! tools {
    ($($name:ident { $($facts:tt)* })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Tool {
            $($name,)*
        }

        impl Tool {
            /// In the order of the list on the page.
            pub const ALL: &'static [Tool] = &[$(Tool::$name),*];

            pub(super) fn facts(self) -> &'static Facts {
                match self {
                    $(Tool::$name => {
                        const FACTS: Facts = Facts { $($facts)* };
                        &FACTS
                    })*
                }
            }
        }
    };
}

tools! {
    Resize {
        label: "Resize pictures",
        about: "Saves copies in another size.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Size", "0 keeps the shape.", choices::size),
        does: Does::Run("Resize", work::resize),
        saves: Saves::Files,
    }
    Thumbnail {
        label: "Make thumbnails",
        about: "Saves small copies of pictures.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Size", "0 keeps the shape.", choices::small_size),
        does: Does::Run("Make thumbnails", work::thumbnail),
        saves: Saves::Files,
    }
    Convert {
        label: "Convert pictures",
        about: "Saves copies as PNG, JPG, WebP, BMP or GIF.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Format", "What the copies are saved as.", choices::format),
        does: Does::Run("Convert", work::convert),
        saves: Saves::Files,
    }
    Combine {
        label: "Combine pictures",
        about: "Joins pictures into one.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Layout", "How the pictures are joined.", choices::layout),
        does: Does::Run("Combine", work::combine),
        saves: Saves::Files,
    }
    Split {
        label: "Split a picture",
        about: "Cuts a picture into equal parts.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Grid", "How many across and down.", choices::parts),
        does: Does::Run("Split", work::split),
        saves: Saves::Files,
    }
    Watermark {
        label: "Add a watermark",
        about: "Writes your text on copies of pictures.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Text", "What to write, how large and how strong.", choices::watermark),
        does: Does::Run("Add watermark", work::watermark),
        saves: Saves::Files,
    }
    Effects {
        label: "Picture effects",
        about: "Saves copies with an effect on them.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Effect", "What to do to the pictures.", choices::effect),
        does: Does::Run("Apply effect", work::effect),
        saves: Saves::Files,
    }
    Beautify {
        label: "Beautify (background, corners, shadow)",
        about: "Puts a picture on a background with round corners and a shadow.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Look", "The room around the picture, its corners and the background colours.", choices::beautify),
        does: Does::Run("Beautify", work::beautify),
        saves: Saves::Files,
    }
    Compare {
        label: "Compare two pictures",
        about: "Shows where two pictures differ. Choose two of the same size.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::None,
        does: Does::Run("Compare", work::compare),
        saves: Saves::Nothing,
    }
    Icon {
        label: "Make an icon (.ico)",
        about: "Saves a picture as a Windows icon.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::None,
        does: Does::Run("Make icon", work::icon),
        saves: Saves::Files,
    }
    Metadata {
        label: "Show a file's details",
        about: "Shows what a file says about itself.",
        takes: Takes::File,
        choices: Cards::None,
        does: Does::Run("Show details", work::metadata),
        saves: Saves::Nothing,
    }
    Strip {
        label: "Remove personal details (metadata)",
        about: "Saves copies without the hidden details of a picture.",
        takes: Takes::Pictures(it::STRIPPED),
        choices: Cards::None,
        does: Does::Run("Remove details", work::strip),
        saves: Saves::Files,
    }
    Hash {
        label: "Check a file's fingerprint (hash)",
        about: "Shows a file's fingerprint and checks it against one you have.",
        takes: Takes::File,
        choices: Cards::One("Expected fingerprint", "Optional: paste one to check the file against it.", choices::fingerprint),
        does: Does::Run("Check fingerprint", work::hash),
        saves: Saves::Nothing,
    }
    FolderList {
        label: "List a folder's contents",
        about: "Writes out what a folder holds.",
        takes: Takes::Folder,
        choices: Cards::None,
        does: Does::Run("List contents", work::folder_list),
        saves: Saves::Nothing,
    }
    VideoTrim {
        label: "Trim a video (no quality lost)",
        about: "Keeps one part of a video, without making it again.",
        takes: Takes::Video,
        choices: Cards::One("Part to keep", "In seconds.", choices::part),
        does: Does::Run("Trim", work::video_trim),
        saves: Saves::One("trimmed", Ending::Part),
    }
    VideoGif {
        label: "Make a GIF from a video",
        about: "Saves a part of a video as a GIF.",
        takes: Takes::Video,
        choices: Cards::One("Part and size", "Width 0 keeps the size.", choices::gif),
        does: Does::Run("Make GIF", work::video_gif),
        saves: Saves::One("GIF", Ending::Always("gif")),
    }
    VideoSheet {
        label: "Pictures from across a video (sheet)",
        about: "Puts pictures from across a video on one sheet.",
        takes: Takes::Video,
        choices: Cards::One("Grid", "How many across and down.", choices::sheet),
        does: Does::Run("Make sheet", work::video_sheet),
        saves: Saves::One("sheet", Ending::Always("png")),
    }
    GifTrim {
        label: "Trim a GIF",
        about: "Keeps one part of a GIF.",
        takes: Takes::Gif,
        choices: Cards::One("Part to keep", "In seconds.", choices::part),
        does: Does::Run("Trim", work::gif_trim),
        saves: Saves::One("trimmed", Ending::Always("gif")),
    }
    Clipboard {
        label: "Clipboard viewer",
        about: "Shows what is on the clipboard.",
        takes: Takes::Nothing,
        choices: Cards::None,
        does: Does::Run("Show clipboard", work::clipboard),
        saves: Saves::Nothing,
    }
    Window {
        label: Depends::WindowInspector.name(),
        about: "Shows the facts of a window.",
        takes: Takes::Nothing,
        choices: Cards::One("What to look at", "One window, or all of them.", choices::windows),
        does: Does::Run("Inspect", work::window),
        saves: Saves::Nothing,
    }
    Background {
        label: "Remove the background",
        about: "Cuts the subject out of a picture.",
        takes: Takes::Pictures(crate::history::PICTURES_AND_GIFS),
        choices: Cards::One("Model", "The file that finds the subject.", choices::model),
        does: Does::Run("Remove background", work::background),
        saves: Saves::Files,
    }
    Network {
        label: Depends::NetworkMonitor.name(),
        about: "Watches how your network answers.",
        takes: Takes::Nothing,
        choices: Cards::None,
        does: Does::Here(here::network),
        saves: Saves::Nothing,
    }
    Colour {
        label: "Colour picker",
        about: "Picks a colour and shows its values.",
        takes: Takes::Nothing,
        choices: Cards::None,
        does: Does::Here(here::colour),
        saves: Saves::Nothing,
    }
    Shorten {
        label: "Shorten a link",
        about: "Makes a long link short.",
        takes: Takes::Nothing,
        choices: Cards::None,
        does: Does::Answers(here::shorten),
        saves: Saves::Nothing,
    }
    VideoConvert {
        label: "Convert a video",
        about: if cfg!(windows) { "Saves a copy as MP4, WMV, GIF, WebP, PNG, WebM or AV1." } else { "Saves a copy as MP4, GIF, WebP, PNG, WebM or AV1." },
        takes: Takes::Video,
        choices: Cards::Several(choices::video),
        does: Does::Run("Convert", work::video_convert),
        saves: Saves::One("converted", Ending::Chosen(|c| c.video_format().ext())),
    }
    Borderless {
        label: Depends::BorderlessWindows.name(),
        about: "Takes the title bar and edges off a window.",
        takes: Takes::Nothing,
        choices: Cards::None,
        does: Does::Here(here::borderless),
        saves: Saves::Nothing,
    }
}

impl Tool {
    pub fn label(self) -> &'static str {
        self.facts().label
    }

    pub(crate) fn one_file(self) -> bool {
        matches!(self.facts().takes, Takes::Video | Takes::Gif | Takes::File | Takes::Folder)
    }

    /// Works without choosing files.
    pub(super) fn no_files(self) -> bool {
        self.facts().takes == Takes::Nothing
    }

    /// The endings of the files it takes; none: any file.
    pub(crate) fn takes(self) -> &'static [&'static str] {
        match self.facts().takes {
            Takes::Pictures(endings) => endings,
            Takes::Video => &crate::videothumb::EXTENSIONS,
            Takes::Gif => &["gif"],
            Takes::File | Takes::Folder | Takes::Nothing => &[],
        }
    }

    /// Whether it can work on this file (or folder).
    pub(super) fn fits(self, file: &Path) -> bool {
        let takes = self.takes();
        file.is_dir() == (self.facts().takes == Takes::Folder) && (takes.is_empty() || file.extension().is_some_and(|e| takes.iter().any(|t| e.eq_ignore_ascii_case(t))))
    }

    /// What it works on, as in "Pick a video".
    pub(crate) fn takes_name(self) -> &'static str {
        match self.facts().takes {
            Takes::Pictures(_) | Takes::Nothing => "pictures",
            Takes::Video => "a video",
            Takes::Gif => "a GIF",
            Takes::File => "a file",
            Takes::Folder => "a folder",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self.facts().takes {
            Takes::Video | Takes::Gif => "\u{E714}",
            Takes::File | Takes::Folder => "\u{E8A5}",
            Takes::Nothing => "\u{E90F}",
            Takes::Pictures(_) => "\u{EB9F}",
        }
    }
}

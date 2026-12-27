//! Every fault code, in one table.
//!
//! A code is the area and a number, short enough to read aloud. It never changes its meaning, and a code
//! that isn't used any more isn't given to another case.

macro_rules! codes {
    ($($(#[$about:meta])* $name:ident $text:literal: $what:literal, $help:literal;)+) => {
        crate::every::every! {
            /// A fault, as the person and the log know it.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum Code {
                $($(#[$about])* $name,)+
            }
        }

        impl Code {
            /// As it's shown and logged: "UPLOAD-01".
            pub const fn text(self) -> &'static str {
                match self { $(Code::$name => $text,)+ }
            }

            /// What failed, for the person.
            pub const fn what(self) -> &'static str {
                match self { $(Code::$name => $what,)+ }
            }

            /// What the person can do.
            pub const fn help(self) -> &'static str {
                match self { $(Code::$name => $help,)+ }
            }
        }
    };
}

codes! {
    /// The window's thread or the hotkeys' thread broke off: the program ended, and started again.
    Program "MAIN-01": "Sharecrab had to start again", "What was saved before is still there. If it happens again, send the log along with the code.";
    /// A thread without a code of its own broke off.
    Background "MAIN-02": "Something in the background stopped", "Everything else goes on. If something doesn't react any more, start Sharecrab again.";
    /// An action (a hotkey, a button, the tray menu) broke off.
    Action "MAIN-03": "That didn't work", "It was stopped, and nothing was changed. Try it again.";

    Capture "SAVE-01": "The capture wasn't saved", "Take it again. If it fails again, choose another picture format in Settings.";
    Full "SAVE-02": "There's no room to save", "Make room on the drive, or choose another folder in Settings.";
    Folder "SAVE-03": "The folder couldn't take the file", "Check that its drive is connected and that you may write there, or choose another folder in Settings.";
    Thumbnail "SAVE-04": "The small picture wasn't saved", "The capture itself is saved. Check the name for small pictures in Settings.";
    Lists "SAVE-05": "The settings or the history weren't saved", "Sharecrab tries again, at the next change at the latest. Check that there's room on the drive.";
    Format "SAVE-06": "The capture was saved as a PNG", "The picture format from Settings couldn't take it: it may be too large for that.";
    Effects "SAVE-07": "An effect wasn't added", "The capture is there without it.";
    SaveAs "SAVE-08": "The file wasn't saved", "Check that the folder is there and has room, or choose another one.";

    Screen "SCREEN-01": "The screen couldn't be read", "Try it again. If it fails again, lock the screen and unlock it, or start the computer again.";

    RecordStart "RECORD-01": "The recording didn't start", "Try it again. If it fails again, close other programs that record the screen, or change the frame rate in Settings.";
    Record "RECORD-02": "The recording stopped early", "What was recorded up to there is saved if it can be played. Check the room on the drive, then record again.";
    RecordSound "RECORD-03": "A sound is missing in the recording", "Check the microphone and the sound sources in Settings.";
    RecordCamera "RECORD-04": "The webcam is missing in the recording", "The recording goes on without it. Check that no other program uses the webcam.";
    Replay "RECORD-05": "Replay didn't work", "Try it again. If it fails again, check the room on the drive. Switching replay off and on starts it anew, without what it has kept.";
    RecordCopy "RECORD-06": "The exact copy wasn't made", "The recording itself is saved. An exact copy can need many gigabytes: check the room on the drive.";
    RecordCard "RECORD-07": "The graphics card stopped during the recording", "What was recorded until then is saved. You can start a new recording.";

    Delete "DELETE-01": "Deleting didn't work", "What wasn't deleted is still in its folder. Check that no other program uses it, and that you may change that folder.";

    CopyPicture "COPY-01": "The picture wasn't copied", "Another program may be using the clipboard. Try it again.";
    CopyText "COPY-02": "Nothing was copied", "Another program may be using the clipboard. Try it again.";

    Print "PRINT-01": "The picture wasn't printed", "Check that the printer is on and connected, then print it again.";
    External "ACTION-01": "A program didn't start", "Check its path in Settings, After capture.";

    Upload "UPLOAD-01": "The upload didn't work", "The file is still on this PC. Check your connection, then upload it again from the gallery.";
    Shorten "UPLOAD-02": "The link wasn't shortened", "The long link is still there to use. Try it again later.";
    Share "UPLOAD-03": "The link wasn't shared", "The upload worked. Check the sharing service in Settings, then share the link again.";
    AfterUpload "UPLOAD-04": "The file wasn't deleted after its upload", "The upload worked, and the file is still on this PC. Another program may be using it.";
    DeleteOnline "UPLOAD-05": "The online copy wasn't deleted", "It may still open with its link. Try it again later.";
    Fetch "UPLOAD-06": "The link couldn't be fetched", "Check that it opens in your browser. Files over 200 MB aren't taken.";
    Pack "UPLOAD-07": "The folder wasn't packed", "Nothing was uploaded. Check that there's room on the drive and that no file in it is in use.";
    TestUpload "UPLOAD-08": "The test upload didn't work", "Check the destination's settings and your connection.";
    SignIn "UPLOAD-09": "Signing in didn't work", "Try it again, and allow Sharecrab in your browser.";

    Tool "TOOL-01": "The tool stopped", "Your own files weren't changed. Check that they open, and that there's room for the new ones.";
    Convert "TOOL-02": "The video wasn't made", "The video you chose wasn't changed. Try another format, or make room on the drive.";

    ReadText "READ-01": "The text couldn't be read", "Try it again with a larger or sharper area.";
    Analyse "READ-02": "The picture wasn't analysed", "Check the key of the AI service in Settings, and your connection.";

    Download "UPDATE-01": "The update wasn't downloaded", "Sharecrab keeps the version it has. Check your connection and the room on the drive.";
    Update "UPDATE-02": "The update wasn't installed", "Sharecrab keeps the version it has. Try it again in Settings, About.";

    Import "IMPORT-01": "The import stopped", "Nothing in the settings or the history was changed. Files that were moved already are in Sharecrab's folder. Try it again.";
    MoveFiles "MOVE-01": "The pictures weren't all moved", "Every picture is still there, in the old folder or the new one. Choose the folder again to go on.";
}

impl Code {
    /// A folder couldn't take a file.
    pub fn unsaved(full: bool) -> Code {
        if full { Code::Full } else { Code::Folder }
    }

    /// A recording ended before it was asked to.
    pub fn cut_short(why: &str) -> Code {
        if why.starts_with(crate::os::CARD_STOPPED) { Code::RecordCard } else { Code::Record }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_code_is_there_once_and_can_be_read_aloud() {
        for (i, code) in Code::ALL.iter().enumerate() {
            let text = code.text();
            assert!(!Code::ALL[..i].iter().any(|c| c.text() == text), "{text} is there twice");
            let (area, number) = text.split_once('-').unwrap();
            assert!((2..=6).contains(&area.len()) && area.bytes().all(|b| b.is_ascii_uppercase()), "{text}");
            assert!(number.len() == 2 && number != "00" && number.bytes().all(|b| b.is_ascii_digit()), "{text}");
        }
    }

    /// What failed is a line, what to do whole sentences, and neither names a system.
    #[test]
    fn each_code_says_what_failed_and_what_to_do() {
        for code in Code::ALL {
            let (what, help) = (code.what(), code.help());
            assert!(!what.is_empty() && what.len() < 60 && !what.ends_with('.'), "{what}");
            assert!(help.ends_with('.') && help.len() < 160, "{help}");
            assert!(!["Windows", "Linux", "error", "panic"].iter().any(|w| what.contains(w) || help.contains(w)), "{what} {help}");
        }
    }

    #[test]
    fn a_lost_graphics_card_has_its_own_code() {
        assert_eq!(Code::cut_short(&format!("{}: 0x887A0006", crate::os::CARD_STOPPED)), Code::RecordCard);
        assert_eq!(Code::cut_short("the drive is almost full"), Code::Record);
    }

    /// The numbers of an area go up without a hole, in the table's order.
    #[test]
    fn no_number_is_left_out() {
        let mut last = std::collections::BTreeMap::new();
        for code in Code::ALL {
            let (area, number) = code.text().split_once('-').unwrap();
            let before = last.insert(area, number.parse::<u32>().unwrap()).unwrap_or(0);
            assert_eq!(before + 1, number.parse::<u32>().unwrap(), "{}", code.text());
        }
    }
}

//! Dragging files out of the window. On a Wayland desktop GPUI's own drag hands the file to the desktop
//! once the pointer leaves the window. GPUI starts no such drag on X11: the system module does.

use crate::icons::{pal, text};
use crate::style::*;
use gpui::{div, prelude::*, px, Context, Div, ExternalDragPayload, FileDragPaths, SharedString, Stateful, Window};
use sharecrab_linux::{drag, Can};
use std::path::{Path, PathBuf};

/// What happened to a drag.
pub enum Outcome {
    Copied,
    Linked,
    OnItself,
    Cancelled,
}

/// Dropped back on Sharecrab itself, a file of ours arrives as ours, not as one to upload.
pub fn take_own_drop() -> bool {
    false
}

/// The drag on X11, until the button is let go. (On Wayland it starts from what `source` set up.)
pub async fn files(_: isize, paths: &[PathBuf]) -> Result<Outcome, String> {
    if drag::can() != Can::Yes {
        return Ok(Outcome::Cancelled);
    }
    let (tell, told) = async_channel::bounded(1);
    let paths = paths.to_vec();
    let _ = std::thread::Builder::new().name("drag".into()).spawn(move || tell.send_blocking(drag::offer(&paths)));
    match told.recv().await {
        Ok(Ok(true)) => Ok(Outcome::Copied),
        Ok(Ok(false)) | Err(_) => Ok(Outcome::Cancelled),
        Ok(Err(e)) => Err(format!("{e:#}")),
    }
}

/// `face` can be dragged out of the window: the file at `path` is copied where it's dropped.
pub fn source(face: Stateful<Div>, path: &Path) -> Stateful<Div> {
    face.on_drag(path.to_path_buf(), |path: &PathBuf, _, _, cx| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        cx.new(|_| Dragged(name.into()))
    })
    .external_drag_payload(|path: &PathBuf, _, _| Some(ExternalDragPayload::Files(FileDragPaths::new([(path.clone(), false)]))))
}

/// What is under the pointer while the file is still over Sharecrab: its name.
struct Dragged(SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        div().px(px(SPACE_M)).py(px(SPACE_S)).rounded(px(ROUND_SMALL)).bg(p.tile).text_color(p.text).child(text(self.0.clone()))
    }
}

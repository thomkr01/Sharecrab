//! Drawing on the frozen screen: the picker's own window stays and shows it.

use crate::actions::Draws;
use crate::capture::Rect;
use crate::frozen;
use crate::icons::Pic;
use crate::tasks::Shared;
use gpui::AsyncApp;
use sharecrab_picker::Picked;
use std::sync::Arc;

/// Lets the person draw on the area if they want to, in the picker's windows. The area and its picture are
/// then what they made of it. None: called off.
pub async fn drawn_on(mut picked: Picked, shared: Arc<Shared>, cx: &mut AsyncApp) -> Result<Option<(Picked, Draws)>, sharecrab_linux::Error> {
    let Some(mut staying) = picked.stays.take() else {
        let draws = if picked.draws { Draws::InEditor } else { Draws::No };
        return Ok(Some((picked, draws)));
    };
    let rect = |r: sharecrab_picker::desk::Rect| Rect { x: r.x, y: r.y, w: r.width, h: r.height };
    let (picture, area) = (std::mem::take(&mut picked.image), rect(staying.part));
    let pic = staying.frame.take().map_or_else(|| Pic::exact(&picture), Pic::shown);
    let (screen, screens) = (frozen::Screen { picture, pic, area }, staying.screens.iter().copied().map(rect).collect());
    let mut answer = None;
    let shown = staying.show(
        |corner, window, cx| {
            let (view, told) = frozen::show(screen, frozen::On::new(corner.at, corner.finer, screens), shared, window, cx);
            answer = Some(told);
            view
        },
        cx,
    );
    if let Some(answer) = answer {
        answer.wait().await;
    }
    staying.close(cx);
    shown?;
    Ok(frozen::made().map(|d| {
        let part = &mut picked.area.part;
        (part.x, part.y) = (part.x + d.area.x - area.x, part.y + d.area.y - area.y);
        (part.width, part.height) = (d.area.w, d.area.h);
        picked.image = d.picture;
        (picked, Draws::Done(d.end))
    }))
}

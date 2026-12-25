//! Questions about moving files and about captures that wait.

use super::*;

impl App {
    pub(super) fn leave_pictures(&mut self) {
        self.move_asked = None;
        self.move_from.clear();
    }

    pub(super) fn move_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (from, to, found) = self.move_asked.as_ref()?;
        let says = format!("{} file{}, {}, from {} to {}", found.files, s_of(found.files), human_size(found.bytes), from.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(" and "), to.display());
        let answer = App::with(cx, |app, k: usize, _, _| match app.move_asked.as_ref().filter(|_| k == 1).map(|(from, to, _)| (from.clone(), to.clone())) {
            Some((from, to)) => app.start_move(from, to),
            None => app.leave_pictures(),
        });
        let body = col().child(ask_head("\u{E8B7}", "Move your old pictures too?", says)).child(ask_buttons(&[("Leave", false), ("Move", true)], answer));
        Some(over("move-pictures", 480.0, |_, _| {}, body).into_any_element())
    }

    /// No room for a capture or a recording: where to make some, another folder, or let it go.
    pub(super) fn waiting_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.waiting.as_ref().filter(|w| w.open)?;
        let when = if w.full { "there's room" } else { "the folder works again" };
        let says = match w.captures.len() {
            0 => w.says.clone(),
            1 => format!("{} Your capture waits here, and is saved as soon as {when}.", w.says),
            n => format!("{} Your {n} captures wait here, and are saved as soon as {when}.", w.says),
        };
        let folder = w.folder.clone();
        let change = App::on(cx, |_, _, cx| {
            ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, cx| app.change_folder(d.display().to_string(), cx))
        });
        let held = w.captures.len() + w.files.len();
        let discard = (held > 0).then(|| {
            let label = if held == 1 { "Discard".into() } else { format!("Discard all {held}") };
            btn(label).id("discard").large().click(App::on(cx, |app, _, cx| app.discard_waiting(cx)))
        });
        let buttons = row()
            .justify_between()
            .mt(px(SPACE_XL))
            .child(row().gap(px(SPACE_L)).child(btn("Open folder").large().click(move |_, _| tasks::open_path(&folder))).child(btn("Change folder").main().large().click(change)))
            .children(discard);
        let title = if w.full { "The drive is full" } else { "Not saved yet" };
        Some(dialog("not-saved", title, 520.0, App::on(cx, |app, _, cx| app.close_waiting(cx)), col().child(text(says)).child(small(format!("Error code: {}", Code::unsaved(w.full).text())).mt(px(SPACE_S))).child(buttons)).into_any_element())
    }
}

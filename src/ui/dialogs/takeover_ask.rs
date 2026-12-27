//! The question about taking hotkeys back.

use super::*;

impl App {
    // ------------------------------------------------------------- hotkeys taken by another program

    /// Hotkeys are held by another program; offer to take them over.
    pub(super) fn takeover_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = self.takeover.clone()?;
        let p = pal();
        let mut who = Vec::new();
        if t.snipping {
            who.push("the Windows Snipping Tool (Print Screen key)");
        }
        if t.sharex {
            who.push("ShareX, which is still running");
        }
        let why = if !CAN_TAKE {
            "The desktop or another program uses them. Pick other keys, or free these in the desktop's settings.".to_string()
        } else if who.is_empty() {
            "Another program is using them. Sharecrab can try to take them back, or you can pick other keys.".to_string()
        } else {
            format!("They're held by {}. Sharecrab can take them over for you.", who.join(" and "))
        };
        let settings = |_: &mut Window, _: &mut Cx| tasks::open_url_any(PRINT_SCREEN_SETTING_PAGE);
        let mut body = col()
            .items_center()
            .text_center()
            .child(strong("Hotkeys taken by another program").text_size(px(HEADING_SIZE)))
            .child(icon("\u{E765}", 34.0, p.accent).my(px(SPACE_XS)))
            .child(strong("These shortcuts can't be used right now:"))
            .children(self.hotkey_problems.iter().map(|s| text(s.clone()).text_color(p.accent)))
            .child(weak(why).max_w_full().mt(px(SPACE_S)));
        // (Only Print Screen has a setting of Windows.)
        let print_screen = t.tried && self.hotkey_problems.iter().any(|p| p.starts_with("Print Screen"));
        if t.tried && !print_screen {
            body = body.child(text("Some keys are still taken. Close the program that has them, or pick other keys.").max_w_full().text_color(pal().red).mt(px(SPACE_XS)));
        }
        if print_screen {
            body = body
                .child(text("Some keys are still taken. Windows may only free Print Screen after you sign out once, or switch this setting off:").max_w_full().text_color(pal().red).mt(px(SPACE_XS)))
                .child(reach(div().id("setting").relative()).max_w_full().text_color(p.accent).cursor_pointer().hover(|d| d.underline()).child(PRINT_SCREEN_SETTING).on_click(move |_, w, cx| settings(w, cx)).tip("Opens this page in Windows Settings"));
        }
        let wide = if print_screen { 104.0 } else { 130.0 };
        let take = App::on(cx, move |app, _, _| {
            if let Some(t) = app.takeover.as_mut() {
                t.asked = true;
            }
            app.toast("Taking the hotkeys over…", false);
            take_over_hotkeys(t.snipping, t.sharex);
        });
        let pick = App::on(cx, |app, _, _| {
            app.go(Page::Hotkeys);
            app.takeover = None;
        });
        let mut buttons = row().justify_center().mt(px(SPACE_L)).children(CAN_TAKE.then(|| btn("Take them over").main().size(wide, 30.0).click(take)));
        if print_screen {
            buttons = buttons.child(btn("Windows settings").size(wide, 30.0).tip(format!("Opens {PRINT_SCREEN_SETTING}.\nSwitch it off so Print Screen is free for Sharecrab.")).click(settings));
        }
        buttons = buttons.child(btn("Pick other keys").size(wide, 30.0).click(pick)).child(btn("Not now").size(wide, 30.0).click(App::on(cx, |app, _, _| app.takeover = None)));
        Some(over("takeover", if print_screen { 500.0 } else { 440.0 }, |_, _| {}, body.child(buttons)).into_any_element())
    }
}

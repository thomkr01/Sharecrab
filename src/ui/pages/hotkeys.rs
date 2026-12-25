//! The hotkey settings.

use super::*;

// ------------------------------------------------------------- hotkeys, uploads, About

pub(super) const KEYS: &[u32] = &[
    0x2C, 0x13, 0x91, 0x2D, 0x24, 0x23, 0x21, 0x22, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A,
    0x7B, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
];

/// The least width for the names of the actions.
const NAMES: f32 = 200.0;
/// The least width of the page: a whole row, up to its remove button.
pub(super) const HOTKEYS_LEAST: f32 = 660.0;

/// The actions that work on this system.
fn offered() -> Vec<Action> {
    Action::ALL.into_iter().filter(|a| crate::sys::offers(*a)).collect()
}

/// For each row, the earlier row with the same keys: only the first one works.
pub(super) fn repeats(all: &[Hotkey]) -> Vec<Option<usize>> {
    all.iter().enumerate().map(|(i, hk)| (hk.key != 0).then(|| all[..i].iter().position(|o| o.key != 0 && o.combo() == hk.combo())).flatten()).collect()
}

/// Print Screen for Sharecrab instead of Windows' Snipping Tool, read live: it's the same
/// switch as in Windows Settings.
#[cfg(windows)]
pub(super) fn print_screen_card(cx: &Context<App>) -> Div {
    let set = App::with(cx, |_, free, _, _| {
        crate::autostart::set_print_screen_free(free);
        crate::native::reload_hotkeys();
    });
    let sub = format!("Instead of Windows' Snipping Tool: the same switch as {PRINT_SCREEN_SETTING} in Windows Settings.");
    card_switch("print-screen", "\u{E765}", "Print Screen opens Sharecrab", &sub, crate::autostart::print_screen_is_free(), set)
}

pub(super) fn hotkey_settings(s: &Settings, problems: &[String], cx: &mut Context<App>) -> Div {
    #[cfg(target_os = "linux")]
    if let Some((why, commands)) = crate::sys::key_commands() {
        return commands_panel(why, &commands);
    }
    let taken = (!problems.is_empty()).then(|| {
        col()
            .mb(px(SPACE_M))
            .child(label(&format!("⚠ Taken by another program: {}", problems.join(", ")), pal().red))
    });
    /// Changes one row (it's still there when the change comes).
    fn at<T: 'static>(cx: &Context<App>, i: usize, f: impl Fn(&mut Hotkey, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
        App::put(cx, move |s, v| {
            if let Some(h) = s.hotkeys.get_mut(i) {
                f(h, v);
            }
        })
    }
    let actions = offered();
    let keys: Vec<u32> = std::iter::once(0).chain(KEYS.iter().copied()).collect();
    let key_names: Vec<SharedString> = keys.iter().map(|k| if *k == 0 { "None".into() } else { settings::key_name(*k).into() }).collect();
    // Drawn as columns, each as wide as its widest. Only the names give way when there is less room.
    let mut columns: [Div; 7] = std::array::from_fn(|i| if i == 0 { col().min_w(px(NAMES)) } else { col().flex_none() });
    for (i, (hk, same)) in s.hotkeys.iter().zip(repeats(&s.hotkeys)).enumerate() {
        let action = dropdown(format!("hotkey-action-{i}"), actions.iter().map(|a| a.label()), actions.iter().position(|a| *a == hk.action), at(cx, i, |h, k: usize| h.action = offered()[k])).width(NAMES).says(hk.action.label());
        let values = keys.clone();
        let named = if hk.key == 0 { "None".into() } else { settings::key_name(hk.key) };
        let key = dropdown(format!("hotkey-key-{i}"), key_names.clone(), keys.iter().position(|k| *k == hk.key), at(cx, i, move |h, k: usize| h.key = values[k])).width(110.0).says(named);
        let remove = btn("✖").id(("hotkey-remove", i)).tip("Remove").click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < s.hotkeys.len() { s.hotkeys.remove(i); })));
        let clash = same.map(|first| format!("⚠ Same keys as \"{}\"", s.hotkeys[first].action.label()));
        let cells = [
            setsearch::setting(hk.action.label(), "", div().relative().child(action)).into_any_element(),
            check(("ctrl", i), hk.ctrl, "Ctrl", at(cx, i, |h, v| h.ctrl = v)).into_any_element(),
            check(("alt", i), hk.alt, "Alt", at(cx, i, |h, v| h.alt = v)).into_any_element(),
            check(("shift", i), hk.shift, "Shift", at(cx, i, |h, v| h.shift = v)).into_any_element(),
            check(("win", i), hk.win, words::SUPER, at(cx, i, |h, v| h.win = v)).into_any_element(),
            key.into_any_element(),
            remove.into_any_element(),
        ];
        columns = std::array::from_fn({
            let mut pairs = columns.into_iter().zip(cells);
            move |_| pairs.next().map(|(c, cell)| c.child(div().h(px(26.0)).flex().flex_col().justify_center().child(cell))).unwrap_or_else(div)
        });
        // Under the row, over all its columns.
        if let Some(clash) = clash {
            let mut says = Some(label(&clash, pal().red).absolute().left_0().whitespace_nowrap());
            columns = columns.map(|c| c.child(div().relative().h(px(13.0)).text_size(px(NOTE_SIZE)).line_height(px(13.0)).children(says.take())));
        }
    }
    // A new row starts without keys, so it never clashes with one that already works.
    let add = App::on(cx, |app, _, cx| app.edit(cx, |s| s.hotkeys.push(Hotkey { action: Action::ActiveMonitor, ctrl: false, alt: false, shift: false, win: false, key: 0 })));
    let reset = App::on(cx, |app, _, cx| app.edit(cx, |s| s.hotkeys = settings::default_hotkeys()));
    let rows = div()
        .children(taken)
        .child(div().flex().gap(px(SPACE_S)).children(columns))
        .child(row().mt(px(SPACE_S)).child(btn("➕ Add").click(add)).child(btn("Reset to defaults").click(reset)));
    // The test build changes nothing in Windows.
    #[cfg(windows)]
    let print_screen = (!cfg!(debug_assertions)).then(|| print_screen_card(cx));
    #[cfg(not(windows))]
    let print_screen = None::<Div>;
    div()
        .child(panel("\u{E765}", "Your hotkeys", "What each key combination does.", rows))
        .children(print_screen)
        .children(crate::native::adminkeys::possible().then(|| {
            toggle(
                cx,
                "admin-keys",
                "\u{E7EF}",
                "Hotkeys over administrator programs",
                "For Print Screen and other hotkeys without Ctrl or Alt, when Task Manager or another administrator program is in front. A small helper runs only then. Windows asks for permission once, to set it up.",
                s.admin_keys,
                |s, v| s.admin_keys = v,
            )
        }))
}

/// Where Sharecrab gets no hotkeys: the commands to bind keys to, in its own settings.
#[cfg(target_os = "linux")]
fn commands_panel(why: &str, commands: &[(&'static str, &'static str)]) -> Div {
    let rows = div()
        .flex()
        .gap(px(SPACE_XXL))
        .child(col().flex_none().gap(px(SPACE_M)).children(commands.iter().map(|c| strong(c.0).whitespace_nowrap())))
        .child(col().min_w_0().gap(px(SPACE_M)).children(commands.iter().map(|c| text(c.1).truncate())));
    div().child(panel("\u{E765}", "Your hotkeys", why, rows))
}

//! What happens at and after a capture.

use super::*;

/// The analysis service's key while it's typed.
pub(super) static AI_KEY: crate::locks::Mutex<String> = crate::locks::Mutex::new(String::new());

/// The action that `was` in this row, wherever it stands by now. (Two new ones are equal.)
fn same_action<'a>(all: &'a mut [settings::ExternalAction], row: usize, was: &settings::ExternalAction) -> Option<&'a mut settings::ExternalAction> {
    let at = if all.get(row) == Some(was) { Some(row) } else { all.iter().position(|a| a == was) };
    all.get_mut(at?)
}

/// How captures are taken.
pub(super) fn capture_part(s: &Settings, here: &crate::hardware::Here, cx: &mut Context<App>) -> Div {
    let delay = num("delay", s.capture_delay_secs as f64, 0.0..=60.0, App::put(cx, |s, v: f64| s.capture_delay_secs = v as f32)).step(0.1).suffix(" s").boxed();
    let fixed_sub = match s.custom_region {
        Some([x, y, w, h]) => format!("Used by the fixed-region hotkeys: {w}×{h} at ({x}, {y})."),
        None => "Used by the fixed-region hotkeys; picked on screen the first time.".to_string(),
    };
    let place = s.custom_region.map(|r| {
        let parts = ["x ", "y ", "width ", "height "].into_iter().enumerate().map(|(i, t)| {
            let set = App::put(cx, move |s, v: f64| {
                if let Some(r) = s.custom_region.as_mut() {
                    r[i] = v as i32;
                }
            });
            num(format!("fixed-{i}"), r[i] as f64, if i > 1 { 2.0 } else { -20_000.0 }..=20_000.0, set).fmt(move |v| format!("{t}{v:.0}")).boxed()
        });
        let last = s.last_region.map(|_| btn("Use the last region").small().click(App::on(cx, |app, _, cx| app.edit(cx, |s| s.custom_region = s.last_region))));
        card_below("\u{E70F}", "Fixed region's place and size", "In screen pixels.", wrap().children(parts).children(last))
    });
    let auto_sub = format!("A capture every {} s{}.", s.auto_capture_secs, if s.auto_capture_last_region { " of the last region" } else { " of the whole screen" });
    let every = num("auto-secs", s.auto_capture_secs as f64, 1.0..=86_400.0, App::put(cx, |s, v: f64| s.auto_capture_secs = v as u32)).suffix(" s").boxed();
    let last = check("auto-last", s.auto_capture_last_region, "last region", App::put(cx, |s, v| s.auto_capture_last_region = v));
    let sees = crate::sys::sees_windows().map(|(on, says)| {
        // (GNOME can take a moment for it.)
        let set = App::with(cx, |_, on, _, cx| {
            let done = faults::background(cx.background_executor(), Code::Background, move || crate::sys::see_windows(on));
            cx.spawn(async move |app, cx| {
                let done = done.await;
                app.update(cx, |app, cx| {
                    if let Some(Err(e)) = done {
                        app.toast(e, true);
                    }
                    cx.notify();
                })
            })
            .detach_and_log_err(cx);
        });
        card_switch("sees-windows", "\u{E737}", words::SEES_WINDOWS, says, on, set)
    });
    div()
        .children(sees)
        .child(toggle(cx, "show-cursor", "\u{E962}", crate::sys::Depends::ShowPointer.name(), "In screenshots, but not in a fullscreen game or a region you select on the still screen.", s.show_cursor, |s, v| s.show_cursor = v))
        .child(toggle(
            cx,
            "stay-fullscreen",
            "\u{E740}",
            crate::sys::Depends::KeepFullscreen.name(),
            words::IN_GAMES,
            s.never_leave_fullscreen,
            |s, v| s.never_leave_fullscreen = v,
        ))
        .child(card("\u{E916}", "Delay before capture", "Time to get the screen ready after the hotkey.", delay))
        .child(toggle(
            cx,
            "see-through",
            "\u{E73F}",
            crate::sys::Depends::SeeThroughWindows.name(),
            "Active-window captures keep round corners see-through and the shadow around them (PNG). A plain backdrop shows behind the window a moment while it's taken.",
            s.window_transparent,
            |s, v| s.window_transparent = v,
        ))
        .child(toggle(cx, "fixed-region", "\u{E71E}", "Fixed region", &fixed_sub, s.custom_region.is_some(), |s, on| s.custom_region = on.then(|| s.last_region.unwrap_or([0, 0, 800, 600]))).children(super::super::connected::instead(crate::hardware::Hardware::RegionScreen, s, here)))
        .children(place)
        .child(card(
            "\u{E8FD}",
            crate::sys::Depends::ScrollingCapture.name(),
            "Who scrolls the page; its bar can switch either way while it runs.",
            row().child(pick(cx, "Sharecrab scrolls", !s.scroll_yourself, |s| s.scroll_yourself = false)).child(pick(cx, "I scroll myself", s.scroll_yourself, |s| s.scroll_yourself = true)),
        ))
        .child(card("\u{E72C}", "Auto capture", &auto_sub, row().child(every).child(last)))
}

/// What happens to a capture: Beautify, an effect, other programs.
pub(super) fn after_part(s: &Settings, cx: &mut Context<App>) -> Div {
    let pad_sub = format!("Space ({} px), round corners and a colour background around each saved capture, when Beautify is on in After capture tasks. Pins stay as they are.", s.beautify_pad);
    let space = num("beautify-pad", s.beautify_pad as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.beautify_pad = v as u32)).suffix(" px").boxed();
    let corners = num("beautify-corners", s.beautify_radius as f64, 0.0..=200.0, App::put(cx, |s, v: f64| s.beautify_radius = v as f32)).boxed();
    let colours = [0, 1].map(|i| colour(("beautify-colour", i), s.beautify_colours[i], App::put(cx, move |s, c| s.beautify_colours[i] = c)));
    let beautify = wrap().child("Space around").child(space).child("Corners").child(corners).child("Colours").children(colours);
    let effects = crate::imgtools::Effect::ALL;
    let at = s.effect.min(effects.len() - 1);
    let strength = effects[at].strengths().map(|most| {
        let n = num("effect-strength", f64::from(s.effect_strength).max(*most.start()), most, App::put(cx, |s, v: f64| s.effect_strength = v as f32));
        card("\u{E9D2}", "Effect strength", "How strong the image effect is.", side(n))
    });
    let actions = s.actions.iter().enumerate().map(|(i, a)| {
        // Changes this action (it's still there when the change comes).
        fn at<T: 'static>(cx: &Context<App>, i: usize, f: impl Fn(&mut settings::ExternalAction, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
            App::put(cx, move |s, v| {
                if let Some(a) = s.actions.get_mut(i) {
                    f(a, v);
                }
            })
        }
        let was = a.clone();
        let choose = App::on(cx, move |_, _, cx| {
            let question = || crate::sys::files::programs(rfd::FileDialog::new()).pick_file();
            // (Another one can stand in its place by the answer.)
            let was = was.clone();
            ask(cx, question, move |app, f, cx| {
                app.edit(cx, |s| {
                    if let Some(a) = same_action(&mut s.actions, i, &was) {
                        a.program = f.display().to_string();
                    }
                });
            });
        });
        wrap()
            .child(check(("action-on", i), a.enabled, "", at(cx, i, |a, v| a.enabled = v)))
            .child(field(format!("action-name-{i}"), a.name.clone(), at(cx, i, |a, v| a.name = v)).hint("name").width(100.0))
            .child(field(format!("action-program-{i}"), a.program.clone(), at(cx, i, |a, v| a.program = v)).hint("program").width(210.0))
            .child(btn("Choose…").id(("action-choose", i)).small().click(choose))
            .child(field(format!("action-args-{i}"), a.args.clone(), at(cx, i, |a, v| a.args = v)).hint("\"%input\"").width(100.0))
            .child(check(("action-hidden", i), a.hidden, "hidden", at(cx, i, |a, v| a.hidden = v)))
            .child(btn("Remove").id(("action-remove", i)).small().click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < s.actions.len() { s.actions.remove(i); }))))
    });
    let add = App::on(cx, |app, _, cx| {
        app.edit(cx, |s| s.actions.push(settings::ExternalAction { name: String::new(), program: String::new(), args: "\"%input\"".into(), enabled: true, hidden: false }));
    });
    div()
        .child(card_below("\u{E790}", "Beautify", &pad_sub, beautify))
        .child(card(
            "\u{E91B}",
            "Image effect",
            "Applied to each capture when Image effect is on in After capture tasks.",
            dropdown("capture-effect", effects.iter().map(|e| e.label()), Some(at), App::put(cx, |s, i| s.effect = i)),
        ))
        .children(strength)
        .child(card_below("\u{E768}", "Actions", "Other programs run on each capture; %input is the file. Tick one to use it.", col().children(actions).child(row().child(btn("Add an action").click(add)))))
}

/// A colour on a button that opens a small picker: red, green and blue, the hue, and the
/// saturation and brightness together.
pub(super) fn colour(id: impl Into<ElementId>, c: [u8; 3], set: impl Fn([u8; 3], &mut Window, &mut Cx) + 'static) -> Popup {
    let now = Color32::from_rgb(c[0], c[1], c[2]);
    let face = div().w(px(40.0)).h(px(22.0)).rounded(px(ROUND_SMALL)).border_1().border_color(pal().weak).bg(now).cursor_pointer();
    popup(id, face, move |window, cx| {
        const W: f32 = 220.0;
        let set = std::rc::Rc::new(set);
        // The hue is kept here: a grey or a black has none of its own.
        let kept = window.use_keyed_state("hsva", cx, |_, _| crate::colorpick::to_hsva(now));
        if crate::colorpick::from_hsva(*kept.read(cx)) != now {
            kept.update(cx, |k, _| *k = crate::colorpick::to_hsva(now));
        }
        let hsva = *kept.read(cx);
        let [h, s, v, _] = hsva;
        // A press or drag over an area changes what `f` says of where it is there (0..1 both ways).
        let slide = |id: &'static str, spot: (f32, f32), f: fn([f32; 4], f32, f32) -> [f32; 4]| {
            let (kept, set) = (kept.clone(), set.clone());
            pad(
                id,
                move |b, r, _| {
                    let at = pos2(r.left() + r.width() * spot.0, r.top() + r.height() * spot.1);
                    b.ring(at, 6.0, 3.0, Color32::BLACK);
                    b.ring(at, 6.0, 1.5, Color32::WHITE);
                },
                move |t, w, cx| {
                    if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left {
                        let x = ((t.at.x - t.rect.left()) / t.rect.width()).clamp(0.0, 1.0);
                        let y = ((t.at.y - t.rect.top()) / t.rect.height()).clamp(0.0, 1.0);
                        let new = f(*kept.read(cx), x, y);
                        kept.update(cx, |k, _| *k = new);
                        let c = crate::colorpick::from_hsva(new);
                        set([c.r(), c.g(), c.b()], w, cx);
                    }
                },
            )
        };
        let fade = |angle: f32, a: Color32, b: Color32| gpui::linear_gradient(angle, gpui::linear_color_stop(a, 0.0), gpui::linear_color_stop(b, 1.0));
        let hue = |k: f32| crate::colorpick::from_hsva([k, 1.0, 1.0, 1.0]);
        let parts = ["R ", "G ", "B "].into_iter().enumerate().map(|(i, t)| {
            let set = set.clone();
            let change = move |v: f64, w: &mut Window, cx: &mut Cx| {
                let mut c = c;
                c[i] = v as u8;
                set(c, w, cx);
            };
            num(format!("part-{i}"), c[i] as f64, 0.0..=255.0, change).fmt(move |v| format!("{t}{v:.0}")).boxed()
        });
        let rainbow = (0..6).map(|i| div().flex_1().h_full().bg(fade(90.0, hue(i as f32 / 6.0), hue((i + 1) as f32 / 6.0))));
        col()
            .w(px(W))
            .child(row().gap(px(SPACE_XS)).children(parts).child(btn("📋").small().tip("Click to copy color values").click(move |_, _| { tasks::copy_text(&format!("{}, {}, {}", c[0], c[1], c[2])); })))
            .child(div().h(px(20.0)).rounded(px(ROUND_BAR)).bg(now))
            .child(div().relative().h(px(18.0)).flex().children(rainbow).child(div().absolute().inset_0().child(slide("hue", (h, 0.5), |[_, s, v, a], x, _| [x, s, v, a]))))
            .child(
                div()
                    .relative()
                    .h(px(W * 0.8))
                    .bg(fade(90.0, Color32::WHITE, hue(h)))
                    .child(div().absolute().inset_0().bg(fade(180.0, Color32::TRANSPARENT, Color32::BLACK)))
                    .child(div().absolute().inset_0().child(slide("shade", (s, 1.0 - v), |[h, _, _, a], x, y| [h, x, 1.0 - y, a]))),
            )
            .into_any_element()
    })
}

impl App {
    pub(super) fn task_part(&mut self, part: usize, s: &Settings, cx: &mut Context<Self>) -> Div {
        match part {
            0 => capture_part(s, &self.here, cx),
            1 => after_part(s, cx),
            2 => {
                let formats = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP];
                let format = dropdown("format", formats.map(|f| f.label()), formats.iter().position(|f| *f == s.image_format), App::put(cx, move |s, i: usize| s.image_format = formats[i]));
                let quality = num("jpeg-quality", s.jpeg_quality as f64, 10.0..=100.0, App::put(cx, |s, v: f64| s.jpeg_quality = v as u8));
                let jpeg_sub = format!("Off: every screenshot stays a lossless PNG. On: ones bigger than {} KB become a smaller JPEG (ShareX's default, for small uploads).", s.auto_jpeg_kb);
                let big = num("jpeg-kb", s.auto_jpeg_kb as f64, 64.0..=65536.0, App::put(cx, |s, v: f64| s.auto_jpeg_kb = v as u32)).suffix(" KB").boxed();
                div()
                    .child(card("\u{E91B}", "Picture format", "PNG and WebP are lossless: every pixel exactly as on the screen.", format))
                    .child(toggle(cx, "shrink-png", "\u{E74E}", "Make saved PNGs smaller in the background", "With oxipng, same pixels: about 19 % smaller here. Squeezed a few seconds later, checked pixel by pixel, then swapped in.", s.shrink_png, |s, v| s.shrink_png = v))
                    .child(toggle(cx, "fast-png", "\u{E945}", "Save PNGs faster", "The same picture in about a third of the time. The files are 10 to 60 % bigger. (Captures that are made smaller after they are saved, and not uploaded, are saved this way first anyway.)", s.fast_png, |s, v| s.fast_png = v))
                    .child(card("\u{E790}", "JPEG quality", "For JPEG pictures; higher keeps more detail.", side(quality)))
                    .child(card("\u{E8B7}", "Big screenshots as JPEG", &jpeg_sub, row().child(big).child(switch("auto-jpeg", s.auto_jpeg, App::put(cx, |s, v| s.auto_jpeg = v)))))
                    .children(s.auto_jpeg.then(|| toggle(cx, "auto-jpeg-quality", "\u{E9D2}", "Pick the JPEG quality that fits", "Tries 100 down to 70 to stay under the size.", s.auto_jpeg_quality, |s, v| s.auto_jpeg_quality = v)))
            }
            3 => {
                let info = crate::naming::NameInfo { process: "firefox".into(), title: "Example".into(), width: 1920, height: 1080, ..Default::default() };
                let named = |pattern: &str| {
                    let number = if crate::naming::has_number(pattern) { crate::namecount::shown() } else { 0 };
                    crate::naming::expand(pattern, &info, number)
                };
                let name_sub = format!("Now: {}.png", named(&s.name_pattern));
                let window_sub = format!("For active-window captures. Now: {}.png", named(&s.name_pattern_window));
                let codes = [
                    "%ra{n}  random letters      %rn{n}  random digits",
                    "%y %mo %d  date      %h %mi %s %ms  time      %unix  seconds since 1970",
                    "%pn  program      %t  window title      %width %height  size",
                ];
                div()
                    .child(card("\u{E8AC}", "File name", &name_sub, field("name-pattern", s.name_pattern.clone(), App::put(cx, |s, v| s.name_pattern = v)).width(180.0)))
                    .child(card("\u{E737}", "Window capture's file name", &window_sub, field("window-pattern", s.name_pattern_window.clone(), App::put(cx, |s, v| s.name_pattern_window = v)).width(180.0)))
                    .child(card_below("\u{E946}", "Codes for names", "Put these in a name; they're filled in when the file is saved.", col().children(codes.map(small))))
            }
            4 => {
                let typed = AI_KEY.lock().map(|k| k.clone()).unwrap_or_default();
                let has = Self::has_secret(crate::analyze::KEY_NAME, cx);
                let key = row()
                    .child(
                        field("ai-key", typed, |v, _, _| {
                            if let Ok(mut k) = AI_KEY.lock() {
                                *k = v;
                            }
                        })
                        .password()
                        .hint(if has { "kept (type to replace)" } else { "none" })
                        .width(160.0),
                    )
                    .child(btn("Keep").small().click(App::on(cx, |_, _, cx| {
                        // Nothing typed: the key that's kept stays ("Forget" removes it).
                        let Some(typed) = AI_KEY.lock().ok().map(|k| k.clone()).filter(|k| !k.trim().is_empty()) else { return };
                        let keep = move || Some(crate::analyze::set_key(&typed).map(|()| typed));
                        in_background(cx, keep, |app, kept, _| match (kept, AI_KEY.lock()) {
                            (Err(e), _) => app.toast(format!("Couldn't keep the key: {e}"), true),
                            // (Another can have been typed meanwhile.)
                            (Ok(kept), Ok(mut k)) if *k == kept => k.clear(),
                            _ => {}
                        });
                    })))
                    .children(has.then(|| {
                        btn("Forget").small().click(App::on(cx, |_, _, cx| {
                            in_background(cx, || Some(crate::analyze::set_key("")), |app, done, _| {
                                if let Err(e) = done {
                                    app.toast(format!("Couldn't remove the key: {e}"), true);
                                }
                            });
                        }))
                    }))
                    .child(Self::ask_again());
                div()
                    .child(card(
                        "\u{E909}",
                        "Service address",
                        "Any OpenAI-style service: OpenAI, OpenRouter, or one on this PC such as Ollama (http://localhost:11434/v1/chat/completions, no key), so nothing leaves the computer.",
                        field("ai-endpoint", s.ai_endpoint.clone(), App::put(cx, |s, v| s.ai_endpoint = v)).width(230.0),
                    ))
                    .child(card("\u{E945}", "Model", "Which of the service's models answers.", field("ai-model", s.ai_model.clone(), App::put(cx, |s, v| s.ai_model = v)).width(180.0)))
                    .child(card("\u{E8BD}", "Question", "What the \"Analyse a part of the screen\" hotkey asks about that part.", field("ai-prompt", s.ai_prompt.clone(), App::put(cx, |s, v| s.ai_prompt = v)).width(230.0)))
                    .child(card("\u{E8D7}", "Key", words::KEYS_KEPT, key))
            }
            5 => {
                let (n, all) = self.read;
                let read = if s.search_pictures && n < all { format!(" {n} of {all} read.") } else { String::new() };
                let search = format!("Read and kept on this PC, with the title of a new capture's window. Nothing is sent.{read}");
                let scale = num("ocr-scale", s.ocr_scale as f64, 1.0..=4.0, App::put(cx, |s, v: f64| s.ocr_scale = v as f32)).step(0.5).suffix("×");
                div()
                    .child(card("\u{E8D2}", crate::sys::Depends::TextLanguage.name(), words::OWN_LANGUAGE, field("ocr-language", s.ocr_language.clone(), App::put(cx, |s, v| s.ocr_language = v)).width(90.0)))
                    .child(card("\u{E71E}", "Enlarge first", "Small text is read better from a bigger picture.", side(scale)))
                    .child(toggle(cx, "ocr-one-line", "\u{E8FD}", "Put all text on one line", "Lines joined with spaces.", s.ocr_single_line, |s, v| s.ocr_single_line = v))
                    .child(toggle(cx, "ocr-copy", "\u{E8C8}", "Copy the text right away", "Straight to the clipboard when it's read.", s.ocr_auto_copy, |s, v| s.ocr_auto_copy = v))
                    .child(toggle(cx, "search-pictures", "\u{E721}", "Search text in pictures", &search, s.search_pictures, |s, v| s.search_pictures = v))
            }
            // Pictures of this part show the webcam's and the sound's options too.
            _ if self.shot.is_some() && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("recording") => recording_part(&Settings { webcam: true, record_desktop_audio: true, ..s.clone() }, &self.here, &self.shared.wake, cx),
            _ => recording_part(s, &self.here, &self.shared.wake, cx),
        }
    }
}

#[test]
fn the_right_one_of_two_equal_actions_changes() {
    let same = settings::ExternalAction { name: String::new(), program: String::new(), args: "\"%input\"".into(), enabled: true, hidden: false };
    let mut all = [same.clone(), same.clone()];
    same_action(&mut all, 1, &same).unwrap().name = "second".into();
    assert_eq!(all.each_ref().map(|a| a.name.as_str()), ["", "second"]);
    // (One before it went meanwhile.)
    all.swap(0, 1);
    let second = all[0].clone();
    assert_eq!(same_action(&mut all, 1, &second), Some(&mut second.clone()));
}

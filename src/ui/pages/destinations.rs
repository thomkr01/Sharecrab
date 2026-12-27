//! Upload destinations and the custom uploader.

use super::*;
use crate::hosts::{Account, Ask, Sends, Typed};

/// Names with values (headers, form fields), under a title that opens and closes them.
pub(super) fn kv_list(title: &'static str, list: &[(String, String)], of: fn(&mut Settings) -> &mut Vec<(String, String)>, window: &mut Window, cx: &mut Context<App>) -> Div {
    let open = window.use_keyed_state(title, cx, |_, _| false);
    let shown = *open.read(cx);
    let head = reach(row().id(title).relative()).min_h(px(ROW_H)).cursor_pointer().child(icon(if shown { "\u{E70D}" } else { "\u{E76C}" }, 10.0, pal().weak)).child(title).on_click(move |_, _, cx| {
        open.update(cx, |o, cx| {
            *o = !*o;
            cx.notify();
        })
    });
    let rows = list.iter().enumerate().map(|(i, (k, v))| {
        let name = App::put(cx, move |s, t| {
            if let Some(e) = of(s).get_mut(i) {
                e.0 = t;
            }
        });
        let value = App::put(cx, move |s, t| {
            if let Some(e) = of(s).get_mut(i) {
                e.1 = t;
            }
        });
        row()
            .gap(px(SPACE_S))
            .child(field(format!("{title}-name-{i}"), k.clone(), name).hint("name").width(160.0))
            .child(field(format!("{title}-value-{i}"), v.clone(), value).hint("value").width(250.0))
            .child(btn("✖").id(SharedString::from(format!("{title}-remove-{i}"))).click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < of(s).len() { of(s).remove(i); }))))
    });
    let body = shown.then(|| {
        let add = btn("➕ Add").id(SharedString::from(format!("{title}-add"))).small().click(App::on(cx, move |app, _, cx| app.edit(cx, |s| of(s).push((String::new(), String::new())))));
        col().pl(px(18.0)).gap(px(SPACE_XS)).children(rows).child(row().child(add))
    });
    col().child(head).children(body)
}

/// What the test upload said, and of which place.
pub(in crate::ui) struct Tested {
    place: Place,
    says: String,
}

/// Where uploads go: the service, and which uploader when it's an own one.
type Place = (settings::Service, Option<settings::Uploader>);

fn place(s: &Settings) -> Place {
    (s.service, (s.service == settings::Service::Custom).then(|| s.uploader.clone()))
}

impl Tested {
    /// Beside the button: only while the tested place is still the chosen one.
    fn beside(&self, s: &Settings) -> Option<String> {
        (self.place == place(s)).then(|| self.says.clone())
    }
}

impl App {
    pub(super) fn destinations(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let at = settings::Service::ALL.iter().position(|v| *v == s.service);
        let choose = App::put(cx, |s, i: usize| s.service = settings::Service::ALL[i]);
        let choice = dropdown("service", settings::Service::ALL.iter().map(|v| v.short()), at, choose).notes(settings::Service::ALL.iter().map(|v| v.info().note)).width(220.0);
        let info = s.service.info();
        let more = match info.sends {
            Sends::Form(form) => (!form.asks.is_empty()).then(|| col().children(form.asks.iter().map(|a| Self::asked(a, s, cx)))),
            Sends::Account(k) => Some(self.cloud_part(s.service, k, s, cx)),
        };
        let head = row().gap(px(CARD_GAP)).child(card_head("\u{E774}", "Where to upload", info.about)).child(row().flex_none().child(choice));
        let mut card = card_box().child(head).children(more.map(|m| div().mt(px(SPACE_M)).pl(px(CARD_INDENT)).child(m)));
        // Settings search finds each place by its name.
        for svc in settings::Service::ALL {
            card = setsearch::setting(svc.label(), "", card);
        }
        col()
            .gap(px(0.0))
            .child(toggle(cx, "upload-all", "\u{E898}", "Upload every capture after it's taken", "Each screenshot and recording goes to the place chosen below.", s.upload_image, |s, v| s.upload_image = v))
            .child(setsearch::setting("Where to upload", "Where captures and files go when they're uploaded.", card))
            .child(self.test_button(s, cx))
    }

    /// One of the settings of a destination.
    fn asked(ask: &Ask, s: &Settings, cx: &Context<Self>) -> AnyElement {
        match *ask {
            Ask::Typed(t) => Self::typed(t, s, cx).into_any_element(),
            Ask::Check { id, text, get, set } => check(id, get(s), text, App::put(cx, set)).into_any_element(),
            Ask::OneOf { name, of, get, set } => wrap().child(name).children(of.iter().map(|t| pick(cx, *t, get(s) == *t, move |s| set(s, t.to_string())))).into_any_element(),
            Ask::Says(text) => small(text).into_any_element(),
            Ask::OwnUploader => row().child(btn("Custom uploader settings…").click(App::on(cx, |app, _, _| app.go(Page::CustomUploader)))).into_any_element(),
        }
    }

    fn typed(t: Typed, s: &Settings, cx: &Context<Self>) -> Div {
        row().child(t.name).child(Self::typed_field(t, s, cx))
    }

    pub(in crate::ui) fn typed_field(t: Typed, s: &Settings, cx: &Context<Self>) -> Field {
        let field = field(t.id, (t.get)(s), App::put(cx, t.set)).hint(t.hint).width(t.width);
        if t.hidden { field.password() } else { field }
    }

    /// Whether a secret is kept. The page is drawn again when a slow store has answered.
    pub(super) fn has_secret(name: &str, cx: &mut Context<Self>) -> bool {
        crate::cloud::has(name, |ask| {
            let ask = move || {
                ask();
                Some(())
            };
            in_background(cx, ask, |_, (), _| {});
        })
    }

    /// Beside what `has_secret` says: when its page is opened, what wasn't there is asked for once more.
    pub(super) fn ask_again() -> impl IntoElement {
        let opened = |_, window: &mut Window, cx: &mut Cx| {
            // (Kept for as long as the page is drawn.)
            window.use_keyed_state("secrets", cx, |window, _| {
                if crate::cloud::ask_again() {
                    window.request_animation_frame();
                }
            });
        };
        gpui::canvas(opened, |_, _, _, _| {}).absolute().size_0()
    }

    /// Google Drive, Dropbox, OneDrive: the person's own registration, and signing in.
    pub(super) fn cloud_part(&self, svc: settings::Service, k: Account, s: &Settings, cx: &mut Context<Self>) -> Div {
        let name = svc.short();
        let register = k.register;
        let help = format!("Files go into your own {} and get a link anyone with it can open. {} wants each program registered once, free: ", name, name) + k.how;
        let account = if Self::has_secret(name, cx) {
            row().child(label(&format!("✔ Signed in to {}", name), pal().accent)).child(btn("Sign out").small().click(App::on(cx, move |_, _, cx| in_background(cx, move || crate::cloud::sign_out(svc).err(), move |app, e, _| app.toast(format!("Couldn't sign out of {}: {e}", svc.short()), true)))))
        } else {
            let sign_in = App::on(cx, move |app, _, _| {
                let (shared, s) = (app.shared.clone(), app.shared.settings());
                app.toast(format!("Sign in to {} in your browser…", name), false);
                faults::spawn(Code::SignIn, move || {
                    shared.send(match crate::cloud::sign_in(&s, svc, &k, tasks::open_url) {
                        Ok(None) => return,
                        Ok(Some(said)) => Event::Status(said),
                        Err(e) => return faults::report(Code::SignIn, e),
                    });
                });
            });
            row().child(btn(format!("Sign in to {}…", name)).tip("Opens the sign-in page in your browser; come back here when it says you're signed in.").click(sign_in))
        };
        col()
            .child(small(help))
            .child(
                row()
                    .child(btn(format!("Open the {} page", name)).small().click(move |_, _| tasks::open_url(register)))
                    .child(btn("Copy the redirect address").small().click(App::on(cx, |app, _, _| { app.copy(crate::cloud::REDIRECT, "Address copied"); }))),
            )
            .child(Self::typed(k.app, s, cx))
            .children(k.secret.map(|t| Self::typed(t, s, cx)))
            .child(account)
            .child(Self::ask_again())
    }

    /// Upload a tiny picture to the chosen destination and show the link.
    pub(super) fn test_button(&self, s: &Settings, cx: &Context<Self>) -> Div {
        let test = App::on(cx, |app, _, cx| {
            let s = app.shared.settings();
            let tested = place(&s);
            if let Err(says) = crate::upload::ready(s.service, &s) {
                app.upload_test = Some(Tested { place: tested, says });
                return;
            }
            app.upload_test = Some(Tested { place: tested.clone(), says: "Testing…".into() });
            let work = move || {
                let way = crate::outgoing::Way::new();
                let p = test_picture();
                let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([79, 195, 247, 255]));
                let sent = img.save(&p).map_err(|e| e.to_string()).and_then(|_| crate::upload::send(&s, &crate::outgoing::Outgoing::open(&p, &way)?));
                let _ = std::fs::remove_file(&p);
                match sent {
                    Ok(sent) => {
                        // The tiny picture goes again where that can be done from here.
                        let after = match sent.key {
                            Some(k) if crate::upload::delete_page(&k).is_some() => "The test picture stays online: its host deletes only on a web page.".to_string(),
                            Some(k) => match crate::upload::remove(&s, &k) {
                                Ok(()) => "The test picture is deleted again.".to_string(),
                                Err(e) => format!("The test picture couldn't be deleted: {e}"),
                            },
                            None => format!("{}.", crate::upload::why_kept(&sent.link)),
                        };
                        Ok(format!("Test worked: {} {after} {}", sent.link, sent.note.unwrap_or_default()).trim_end().to_string())
                    }
                    // ("Stop uploads" was clicked.)
                    Err(_) if way.stopped() => Ok("The test was stopped.".into()),
                    Err(e) => Err(e),
                }
            };
            in_background_as(cx, Code::TestUpload, work, move |app, done: Option<Result<String, String>>, _| {
                // Beside the button, unless the page was left or another place tested meanwhile, and as a message.
                if let Some(t) = app.upload_test.as_mut().filter(|t| t.place == tested) {
                    t.says = match &done {
                        Some(Ok(says)) => says.clone(),
                        Some(Err(e)) => format!("Test failed: {e}"),
                        None => "Test failed.".into(),
                    };
                }
                match done {
                    Some(Ok(says)) => app.toast(says, false),
                    Some(Err(e)) => faults::report(Code::TestUpload, e),
                    None => {}
                }
            });
        });
        action_row(btn(format!("Test {} with a tiny picture", s.service.short())).id("test-upload").main().large().click(test), self.upload_test.as_ref().and_then(|t| t.beside(s)))
    }

    pub(super) fn uploader_part(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let import = App::on(cx, |_, _, cx| {
            ask(cx, || rfd::FileDialog::new().add_filter("Custom uploader", &crate::sys::files::kinds(&["sxcu", "json"])).pick_file(), |app, f, cx| {
                match crate::upload::uploader_file(&f) {
                    Ok(u) => {
                        app.toast(format!("Imported \"{}\"", u.name), false);
                        app.edit(cx, |s| {
                            s.custom_uploaders.retain(|x| x.name != u.name);
                            s.custom_uploaders.push(u.clone());
                            s.uploader = u;
                            s.service = settings::Service::Custom;
                        });
                    }
                    Err(e) => app.toast(format!("Couldn't import: {e}"), true),
                }
            });
        });
        let now = &s.uploader;
        let saved = (s.custom_uploaders.len() > 1).then(|| {
            let at = s.custom_uploaders.iter().position(|u| u.name == now.name && u.request_url == now.request_url);
            let pick = App::put(cx, |s, i: usize| {
                if let Some(u) = s.custom_uploaders.get(i) {
                    s.uploader = u.clone();
                }
            });
            dropdown("custom-list", s.custom_uploaders.iter().map(|u| u.name.clone()), at, pick).width(160.0).says(now.name.clone())
        });
        let url = App::put(cx, |s, v: String| {
            s.uploader.request_url = v;
        });
        let wide = 130.0;
        let usable = (s.service != settings::Service::Custom && !now.request_url.is_empty())
            .then(|| btn("Use this uploader for uploads").main().large().click(App::on(cx, |app, _, cx| app.edit(cx, |s| s.service = settings::Service::Custom))));
        let top = wrap()
            .child(div().flex_1().min_w(px(230.0)).child(card_head("\u{E753}", "Saved uploaders", "Send captures to your own server or any service that accepts a file upload (HTTP POST).")))
            .children(saved)
            .child(btn("📂 Import a ShareX uploader file (.sxcu)…").click(import));
        let request = col()
            .child(line("Name", wide, field("up-name", now.name.clone(), App::put(cx, |s, v| s.uploader.name = v)).width(310.0)))
            .child(line("Request URL", wide, field("up-url", now.request_url.clone(), url).hint("https://example.com/upload").width(310.0)))
            .child(line("File form name", wide, field("up-form", now.file_form_name.clone(), App::put(cx, |s, v| s.uploader.file_form_name = v)).width(130.0)));
        let answer = col()
            .child(line("Link from answer", wide, field("up-link", now.url_template.clone(), App::put(cx, |s, v| s.uploader.url_template = v)).width(310.0)))
            .child(line("Delete link", wide, field("up-delete", now.delete_template.clone(), App::put(cx, |s, v| s.uploader.delete_template = v)).hint("optional").width(310.0)));
        let extra = col()
            .child(kv_list("Headers", &now.headers, |s| &mut s.uploader.headers, window, cx))
            .child(kv_list("Extra form fields", &now.arguments, |s| &mut s.uploader.arguments, window, cx));
        col()
            .gap(px(0.0))
            .child(setsearch::setting("Saved uploaders", "Send captures to your own server or any service that accepts a file upload (HTTP POST).", card_box().child(top)))
            .child(card_below("\u{E774}", "Request", "Where the file is sent.", request))
            .child(card_below("\u{E71B}", "Answer", "Use {response} for the whole answer, or {json:data.link} to read a field of a JSON answer. The delete link is the page that deletes the upload, for servers that give one.", answer))
            .child(card_below("\u{E8FD}", "Headers and extra fields", "", extra))
            .children(usable.map(|b| action_row(b, None)))
            .children((s.service == settings::Service::Custom).then(|| self.test_button(s, cx)))
    }
}

/// A name of its own for each test: the file of one that still goes up must not change.
fn test_picture() -> std::path::PathBuf {
    crate::sys::files::working_folder().join(format!("sharecrab-test-{:x}.png", crate::naming::random_u64()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_tests_at_once_have_a_picture_each() {
        assert_ne!(test_picture(), test_picture());
    }

    #[test]
    fn a_test_stands_only_beside_its_own_place() {
        let mut s = Settings { service: settings::Service::Litterbox, ..Default::default() };
        let failed = Tested { place: place(&s), says: "Test failed".into() };
        assert_eq!(failed.beside(&s).as_deref(), Some("Test failed"));
        s.uploader.name = "Mine".into();
        assert!(failed.beside(&s).is_some(), "the own uploader isn't used");
        s.service = settings::Service::Catbox;
        assert_eq!(failed.beside(&s), None);
        s.service = settings::Service::Custom;
        let mine = Tested { place: place(&s), says: String::new() };
        s.uploader.request_url = "https://example.com".into();
        assert_eq!(mine.beside(&s), None, "another uploader");
    }
}

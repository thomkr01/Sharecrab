//! The glass on the Appearance page: on or off, which one, how solid, and one's own.

use super::*;
use crate::glass::{self, Glass, Kind, Look, MARKS, Sample, State, OWN, READY, ROUNDEST, WIDEST};
use serde_json::Value;
use std::collections::HashMap;

/// The small pictures of the glasses, made when they are first shown.
#[derive(Default)]
pub struct GlassSamples {
    /// None inside: this PC can't draw them.
    drawn_by: Option<Option<Sample>>,
    made: HashMap<String, (Look, Arc<gpui::RenderImage>)>,
    /// No longer shown, but still on the graphics card.
    old: Vec<Arc<gpui::RenderImage>>,
}

/// Bright shapes as a desktop may have, to see the glass on.
fn backdrop(w: u32, h: u32) -> image::RgbaImage {
    let (fw, fh) = (w as f32, h as f32);
    let blobs = [((0.12, 0.2), 0.34, [255, 120, 60]), ((0.62, 0.1), 0.3, [255, 208, 70]), ((0.95, 0.75), 0.36, [60, 150, 255]), ((0.42, 0.95), 0.32, [225, 70, 170]), ((0.3, 0.55), 0.12, [250, 250, 250])];
    image::RgbaImage::from_fn(w, h, |x, y| {
        let mut c = [28.0, 92.0, 120.0].map(|v: f32| v * (1.15 - 0.6 * y as f32 / fh));
        for ((bx, by), r, colour) in blobs {
            let d = ((x as f32 - bx * fw).hypot(y as f32 - by * fh) - r * fh).clamp(-1.0, 1.0);
            let on = (1.0 - d) / 2.0;
            c = std::array::from_fn(|i| c[i] + (colour[i] as f32 - c[i]) * on);
        }
        // Lines, as of text.
        if (y / (h / 14).max(1)) % 2 == 1 && x > w * 3 / 5 && x < w * 9 / 10 {
            c = [245.0; 3];
        }
        image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
    })
}

/// The size of a small picture, and how wide the menu is in it.
const SMALL_SIZE: (f32, f32) = (114.0, 66.0);
const LARGE_SIZE: (f32, f32) = (260.0, 150.0);

impl GlassSamples {
    /// Before each frame: what is no longer needed goes, and all of it when no glass is on the page.
    pub fn tidy(&mut self, shown: bool, cx: &mut Cx) {
        if !shown && self.drawn_by.take().is_some() {
            self.old.extend(self.made.drain().map(|m| m.1 .1));
        }
        for old in self.old.drain(..) {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }

    /// A small window of this glass, in the colours it has there.
    fn show(&mut self, id: &str, g: &Glass, own: &Palette, (w, h): (f32, f32), window: &Window) -> Div {
        let scale = window.scale_factor();
        let menu = w * 0.36;
        let mut dress = glass::dress(&g.drawn(), own, scale);
        // As the window, but smaller: so are the blur and the edges.
        let k = w / 520.0;
        let smaller = |blur: f32| (blur + k.log2()).max(0.0);
        dress.look.blur = smaller(dress.look.blur);
        dress.look.clearer = if g.kind == Kind::Layered { smaller(dress.look.clearer) } else { glass::halved_once(dress.look.blur) };
        let u = w / 132.0;
        // The first row is the open page's.
        dress.look.panes.extend(dress.lens.map(|lens| glass::Pane { area: [4.0 * u, 5.0 * u, menu - 4.0 * u, 18.0 * u].map(|v| (v * scale).round()), ..lens }));
        for p in &mut dress.look.panes {
            (p.corners, p.edge, p.glow, p.bend) = (p.corners * k * 1.6, (p.edge * k * 1.6).max(1.0), p.glow * k * 1.6, p.bend * k * 1.6);
        }
        let size = [w, h].map(|v| (v * scale).round() as u32);
        let known = self.made.get(id).filter(|m| m.0 == dress.look).map(|m| m.1.clone());
        let picture = known.or_else(|| {
            let sample = self.drawn_by.get_or_insert_with(|| glass::sample(window, &backdrop((LARGE_SIZE.0 * scale) as u32, (LARGE_SIZE.1 * scale) as u32)).map_err(|e| crate::applog::line(&format!("The glasses can't be shown: {e}"))).ok());
            let made = render_image(sample.as_mut()?.picture(&dress.look, (size[0], size[1])).ok()?);
            self.old.extend(self.made.insert(id.to_string(), (dress.look.clone(), made.clone())).map(|m| m.1));
            Some(made)
        });
        let c = dress.palette;
        let line = |wide: f32, colour: Color32| div().flex_none().w(px(wide * u)).h(px(3.0 * u)).rounded(px(ROUND_MARK * u)).bg(colour);
        let row_of = |wide: f32, at: f32| row().gap(px(4.0 * u)).child(div().flex_none().size(px(5.0 * u)).rounded(px(ROUND_MARK * u)).bg(c.icon_at(at))).child(line(wide, c.text));
        div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .rounded(px(ROUND_PREVIEW))
            .overflow_hidden()
            .bg(own.panel)
            .children(picture.map(|i| gpui::img(i).absolute().inset_0().size_full().rounded(px(ROUND_PREVIEW))))
            .children(glass::panes(&dress.look, 5.0))
            .child(col().absolute().left(px(8.0 * u)).top(px(9.0 * u)).gap(px(7.0 * u)).child(row_of(16.0, 0.0)).child(row_of(20.0, 0.4)).child(row_of(13.0, 0.8)))
            .child(
                col()
                    .absolute()
                    .left(px(menu))
                    .right(px(4.0 * u))
                    .top(px(4.0 * u))
                    .bottom(px(4.0 * u))
                    .p(px(5.0 * u))
                    .gap(px(5.0 * u))
                    .rounded(px(dress.round * k * 1.6))
                    .border_1()
                    .border_color(c.edge)
                    .bg(c.panel)
                    .child(line(34.0, c.text))
                    .child(col().w_full().p(px(5.0 * u)).gap(px(4.0 * u)).rounded(px(ROUND_BAR * u)).bg(c.tile).child(line(40.0, c.text)).child(line(28.0, c.weak)))
                    .child(line(22.0, c.accent)),
            )
    }
}

/// How solid a glass is. Layered glass has marks to go by, and says their names.
fn opacity(g: &Glass, set: impl Fn(f64, &mut Window, &mut Cx) + 'static) -> Num {
    let n = num("glass-opacity", g.opacity as f64, 0.0..=100.0, set).suffix(" %");
    if g.drawn().kind != Kind::Layered {
        return n;
    }
    n.marks(MARKS.map(|m| m.0 as f64)).fmt(|v| MARKS.iter().find(|m| m.0 as f64 == v).map_or_else(|| format!("{v:.0} %"), |m| m.1.to_string()))
}

/// The own glass's file, to be changed.
fn own_file(s: &Settings) -> Value {
    serde_json::from_str(&s.own_glass).ok().filter(Value::is_object).unwrap_or_default()
}

/// A change to the own glass, which is used at once.
fn own_put<T: 'static>(cx: &Context<App>, f: impl Fn(&mut Glass, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
    App::put(cx, move |s, v| {
        let mut g = glass::in_use(s);
        f(&mut g, v);
        s.own_glass = with_glass(&own_file(s), g).to_string();
    })
}

/// The same file with another glass in it.
fn with_glass(file: &Value, g: Glass) -> Value {
    let mut new = g.to_file(&file_name(file));
    if let Some(from) = file.get("from") {
        new["from"] = from.clone();
    }
    new
}

/// The ready-made glass that the own one started from.
fn started_from(file: &Value) -> Option<&'static (&'static str, &'static str, Glass)> {
    READY.iter().find(|r| file["from"].as_str() == Some(r.0))
}

fn same_glass(a: &Value, b: &Value) -> bool {
    file_name(a) == file_name(b) && Glass::of_file(a) == Glass::of_file(b)
}

/// The own glass goes into the list before another takes its place. (It's in the list already when
/// it was saved, and there is nothing to keep of a copy with no change. The saved one of the same name
/// stays beside it.) False: the list is full.
fn keep_own(s: &mut Settings) -> bool {
    let mut file = own_file(s);
    let Some(g) = Glass::of_file(&file) else { return true };
    let saved = s.saved_glasses.iter().any(|f| serde_json::from_str(f).is_ok_and(|f| same_glass(&f, &file)));
    if saved || started_from(&file).is_some_and(|r| r.2 == g) {
        return true;
    }
    file["name"] = new_name(&s.saved_glasses, &file_name(&file)).into();
    keep_file(&mut s.saved_glasses, &file)
}

/// A kept glass is deleted, also as the own one: the window has the glass it started from again.
fn delete_kept(s: &mut Settings, name: &str) {
    let Some(n) = kept_at(&s.saved_glasses, name) else { return };
    let gone: Value = serde_json::from_str(&s.saved_glasses.remove(n)).unwrap_or_default();
    if same_glass(&gone, &own_file(s)) {
        s.own_glass.clear();
        if s.glass_kind == OWN {
            s.glass_kind = started_from(&gone).unwrap_or(&READY[0]).0.into();
        }
    }
}

impl App {
    /// Another glass becomes the own one.
    fn replace_own(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        if !keep_own(&mut self.shared.settings()) {
            return self.toast(format!("Your own glass isn't saved, and the list holds {MOST_KEPT} glasses. Delete one first."), true);
        }
        self.edit(cx, |s| {
            keep_own(s);
            f(s);
        });
    }

    /// Glass on or off, and all that belongs to it.
    pub(super) fn glass_card(&mut self, s: &Settings, window: &Window, cx: &mut Context<Self>) -> Div {
        if !crate::sys::can_have(crate::sys::Depends::GlassEffect) {
            return div();
        }
        let failed = match self.glass.as_ref().map(|g| g.state()) {
            Some(State::Failed(why)) => Some(format!("There is no picture of what is behind the window: {why}")),
            _ => None,
        };
        let why = self.no_glass.map(String::from).or(failed);
        // (On before: it comes back by itself.)
        let why = why.map(|why| if s.glass { crate::hardware::kept(why) } else { why });
        let says = why.unwrap_or_else(|| "The window is glass: what is behind it shows through, blurred.".into());
        let on = s.glass && self.no_glass.is_none();
        let right = match self.no_glass {
            Some(_) => small("Not available").into_any_element(),
            None => switch("glass", s.glass, App::put(cx, |s, v| s.glass = v)).into_any_element(),
        };
        let top = row().gap(px(SPACE_XXL)).child(card_head("\u{E727}", crate::sys::Depends::GlassEffect.name(), &says)).child(row().flex_none().child(right));
        let body = on.then(|| {
            let g = glass::in_use(s);
            let only = with_theme(theme(), |t| t.only);
            let tone = |id: &'static str, label: &str, on: bool| pick(cx, label.to_string(), on, move |s| s.glass_tone = id.into()).enabled(only.is_none());
            let known = ["light", "dark"].contains(&s.glass_tone.as_str());
            let tones = row().gap(px(SPACE_S)).child(tone("", "Same as Sharecrab", !known)).child(tone("light", "Light", s.glass_tone == "light")).child(tone("dark", "Dark", s.glass_tone == "dark"));
            let solid = App::put(cx, |s, v: f64| {
                if s.glass_kind == OWN {
                    s.own_glass = with_glass(&own_file(s), Glass { opacity: v as u32, ..glass::in_use(s) }).to_string();
                } else {
                    s.glass_solid = Some(v as u32);
                }
            });
            let line = |label: &str, right: AnyElement| row().justify_between().child(text(label.to_string())).child(right);
            col()
                .mt(px(SPACE_XL))
                .pl(px(CARD_INDENT))
                .gap(px(14.0))
                .child(self.glass_list(s, window, cx))
                .children((s.glass_kind == OWN).then(|| self.own_glass(s, &g, window, cx)))
                .child(line("Light or dark", tones.into_any_element()))
                .child(line("Opacity", side(opacity(&g, solid)).into_any_element()))
        });
        setsearch::setting(crate::sys::Depends::GlassEffect.name(), &says, card_box().child(top).children(body))
    }

    /// The ready-made glasses, the kept own ones, and a new one.
    fn glass_list(&mut self, s: &Settings, window: &Window, cx: &mut Context<Self>) -> Div {
        let own = palette(glass::dark(s), theme());
        let weak = pal().weak;
        let tall = |id: String, on: bool| tile(SharedString::from(id), on).w_auto().flex_col().items_start().gap(px(SPACE_S)).p(px(SPACE_S));
        let chosen = if READY.iter().any(|r| r.0 == s.glass_kind) || s.glass_kind == OWN { s.glass_kind.as_str() } else { READY[0].0 };
        let ready: Vec<_> = READY
            .iter()
            .filter(|r| r.2.fits())
            .map(|(id, name, g)| {
                let set = App::put(cx, move |s, ()| (s.glass_kind, s.glass_solid) = (id.to_string(), None));
                let picture = self.glass_samples.show(id, g, &own, SMALL_SIZE, window);
                reach(tall(format!("glass-{id}"), chosen == *id).child(picture).child(col().child(small(*name)).children((*id == "hyperglass").then(|| small("After RustyFiles"))))).on_click(move |_, w, cx| set((), w, cx))
            })
            .collect();
        let open = own_file(s);
        let kept: Vec<_> = s
            .saved_glasses
            .iter()
            .enumerate()
            .filter_map(|(n, file)| {
                let file: Value = serde_json::from_str(file).ok()?;
                let g = Glass::of_file(&file)?;
                let name = file_name(&file);
                let set = App::on(cx, {
                    let text = file.to_string();
                    move |app, _, cx| app.replace_own(cx, |s| (s.glass_kind, s.own_glass) = (OWN.into(), text.clone()))
                });
                let delete = App::on(cx, {
                    let name = name.clone();
                    move |app, _, cx| {
                        app.edit(cx, |s| delete_kept(s, &name));
                        app.toast(format!("\u{201C}{name}\u{201D} is deleted from your glasses."), false);
                    }
                });
                let picture = self.glass_samples.show(&format!("kept-{n}"), &g, &own, SMALL_SIZE, window);
                let under = row().w(px(SMALL_SIZE.0)).child(small(name.clone()).flex_1().min_w_0().truncate()).child(cross(format!("delete-glass-{n}"), format!("Delete \u{201C}{name}\u{201D}"), delete));
                Some(reach(tall(format!("glass-kept-{n}"), chosen == OWN && file_name(&open) == name).child(picture).child(under)).on_click(move |_, w, cx| set(w, cx)))
            })
            .collect();
        // A new one starts as a copy of the one in use.
        let make = App::on(cx, |app, _, cx| {
            app.replace_own(cx, |s| {
                let from = if s.glass_kind == OWN { own_file(s)["from"].as_str().unwrap_or(READY[0].0).to_string() } else { s.glass_kind.clone() };
                let mut file = glass::in_use(s).to_file(&new_name(&s.saved_glasses, "My glass"));
                file["from"] = from.into();
                (s.own_glass, s.glass_kind) = (file.to_string(), OWN.into());
            })
        });
        let new = chosen == OWN && kept_at(&s.saved_glasses, &file_name(&open)).is_none();
        let inside = if new {
            self.glass_samples.show("new", &glass::in_use(s), &own, SMALL_SIZE, window)
        } else {
            div().flex().items_center().justify_center().w(px(SMALL_SIZE.0)).h(px(SMALL_SIZE.1)).child(icon("\u{E710}", 20.0, weak))
        };
        let custom = reach(tall("glass-own".into(), new).child(inside).child(small("Custom"))).on_click(move |_, w, cx| if !new { make(w, cx) });
        div().flex().flex_wrap().gap(px(SPACE_M)).children(ready).children(kept).child(custom)
    }

    /// The own glass: its name, its values beside a picture of it, and files.
    fn own_glass(&mut self, s: &Settings, g: &Glass, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = pal();
        let file = own_file(s);
        // (As it is stored: the box can be empty or end with a space while it is typed.)
        let name = file["name"].as_str().unwrap_or_default().to_string();
        let rename = App::put(cx, |s, v: String| {
            let mut f = own_file(s);
            f["name"] = v.chars().filter(|c| !c.is_control()).take(40).collect::<String>().into();
            s.own_glass = f.to_string();
        });
        let save = App::on(cx, |app, _, cx| {
            let s = app.shared.settings();
            let (file, mut kept) = (own_file(&s), s.saved_glasses.clone());
            if keep_file(&mut kept, &file) {
                app.edit(cx, |s| s.saved_glasses = kept);
                app.toast(format!("\u{201C}{}\u{201D} is saved.", file_name(&file)), false);
            } else {
                app.toast(format!("The list holds {MOST_KEPT} glasses. Delete one first."), true);
            }
        });
        let reset = App::put(cx, |s, ()| {
            let file = own_file(s);
            let first = started_from(&file).unwrap_or(&READY[0]).2;
            s.own_glass = with_glass(&file, first).to_string();
        });
        // (Where only the tone is Sharecrab's, the values of the blur and the bend change nothing.)
        let whole = !glass::only_tone();
        let slider = |id: &'static str, label: &str, v: u32, most: u32, unit: &'static str, set: fn(&mut Glass, u32)| {
            row().justify_between().gap(px(SPACE_XL)).child(text(label.to_string())).child(side(num(id, v as f64, 0.0..=most as f64, own_put(cx, move |g, v: f64| set(g, v as u32))).suffix(unit)))
        };
        let colour = row()
            .gap(px(SPACE_M))
            .child(btn("Theme's accent").choice(g.tint.is_none()).click({
                let set = own_put(cx, |g, ()| g.tint = None);
                move |w, cx| set((), w, cx)
            }))
            .child(colour_square("glass-tint".into(), g.tint.unwrap_or(p.accent), s, cx, own_put(cx, |g, c: Color32| g.tint = Some(Color32::from_rgb(c.r(), c.g(), c.b())))));
        let values = col()
            .flex_1()
            .min_w(px(280.0))
            .gap(px(SPACE_M))
            .children(whole.then(|| slider("glass-blur", "Blur", g.blur, 100, " %", |g, v| g.blur = v)))
            .child(row().justify_between().child(text("Tint colour")).child(colour))
            .child(slider("glass-strength", "Tint strength", g.strength, 100, " %", |g, v| g.strength = v))
            .children(whole.then(|| slider("glass-bend", "Edge bend", g.bend, 100, " %", |g, v| g.bend = v)))
            .children(whole.then(|| slider("glass-edge", "Edge width", g.edge, WIDEST, " px", |g, v| g.edge = v)))
            .child(slider("glass-rim", "Rim brightness", g.rim, 100, " %", |g, v| g.rim = v))
            .child(slider("glass-corners", "Corner roundness", g.corners, ROUNDEST, " px", |g, v| g.corners = v))
            .children(whole.then(|| slider("glass-saturation", "Colour strength", g.saturation, 100, " %", |g, v| g.saturation = v)))
            // (Layered glass has its own tones.)
            .children((whole && g.kind != Kind::Layered).then(|| slider("glass-even", "Even brightness", g.even, 100, " %", |g, v| g.even = v)))
            .children(whole.then(|| slider("glass-grain", "Grain", g.grain, 100, " %", |g, v| g.grain = v)));
        let picture = self.glass_samples.show("own", g, &palette(glass::dark(s), theme()), LARGE_SIZE, window);
        let open = App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().set_title("Open a glass file").add_filter("Sharecrab glass", &crate::sys::files::kinds(&["json"])).pick_file().map(|f| read_file(&f, "glass")), |app, f, cx| app.open_glass(f, cx)));
        let share = App::on(cx, |app, _, cx| write_file(cx, "glass", &own_file(&app.shared.settings())));
        col()
            .gap(px(SPACE_XL))
            .p(px(SPACE_XL))
            .rounded(px(CARD_ROUND))
            .border_1()
            .border_color(p.sep)
            .child(
                row()
                    .gap(px(SPACE_M))
                    .child(field("glass-name", name, rename).hint("Name").width(170.0))
                    .child(btn("Save").tip("Keeps it under its name, in place of one of the same name").click(save))
                    .child(btn("Reset").tip("Back to the glass it started from").click(move |w, cx| reset((), w, cx))),
            )
            .child(div().flex().flex_wrap().items_start().gap(px(SPACE_WIDE)).child(values).child(picture))
            .child(row().gap(px(SPACE_M)).child(weak("Share it as a file:")).child(btn("Save as a glass file\u{2026}").click(share)).child(btn("Open a glass file\u{2026}").click(open)))
    }

    /// A glass file becomes the own glass, when it can be read.
    fn open_glass(&mut self, file: Result<serde_json::Value, String>, cx: &mut Context<Self>) {
        match file.and_then(|f| Glass::of_file(&f).map(|g| (file_name(&f), g)).ok_or_else(|| "It has no glass in it.".to_string())) {
            // (By another name when that is kept already: it isn't to take its place.)
            Ok((name, g)) => self.replace_own(cx, |s| (s.glass_kind, s.own_glass) = (OWN.into(), g.to_file(&new_name(&s.saved_glasses, &name)).to_string())),
            Err(e) => self.toast(format!("Couldn't open the glass file. {e}"), true),
        }
        cx.notify();
    }
}

/// An own glass that was changed and not saved isn't lost when another one takes its place.
#[test]
fn an_own_glass_is_kept_before_another_takes_its_place() {
    let own = |name: &str, blur: u32| {
        let mut file = Glass { blur, ..READY[0].2 }.to_file(name);
        file["from"] = READY[0].0.into();
        file.to_string()
    };
    let mut s = Settings { own_glass: own("Mine", READY[0].2.blur), ..Default::default() };
    // Nothing was changed yet.
    assert!(keep_own(&mut s) && s.saved_glasses.is_empty());
    s.own_glass = own("Mine", 11);
    assert!(keep_own(&mut s) && keep_own(&mut s));
    assert_eq!(s.saved_glasses, [own("Mine", 11)]);
    // A saved one of that name stays as it was.
    s.own_glass = own("Mine", 22);
    assert!(keep_own(&mut s));
    assert_eq!(s.saved_glasses, [own("Mine", 11), own("Mine 2", 22)]);
    // The list is full, and none in it is replaced.
    s.saved_glasses = (0..MOST_KEPT).map(|n| own(&format!("Kept {n}"), 12)).collect();
    let full = s.saved_glasses.clone();
    assert!(!keep_own(&mut s) && s.saved_glasses == full);
    // A deleted one doesn't come back.
    (s.own_glass, s.glass_kind) = (full[3].clone(), OWN.into());
    delete_kept(&mut s, "Kept 3");
    assert!(keep_own(&mut s) && s.saved_glasses.len() == MOST_KEPT - 1 && s.glass_kind == READY[0].0);
}

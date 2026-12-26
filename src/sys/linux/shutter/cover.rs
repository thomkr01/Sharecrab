//! The window over the card and Sharecrab's window, and what it shows from the card to the open shutter.

use super::blades::{Blades, Drawn};
use super::place::{around_all, card_in, free, is_told, lies_in, look, is_sure, stands, Found, Goal, Old, SHADOW};
use super::{ToCard, Told};
use crate::capture::Rect;
use crate::icons::{banner, banner_c, titled_top, untitled_top, Banner, Turn};
use crate::os::once::Held;
use crate::shutter::{ease, is_over, pose, Start};
use crate::sys::cardpicture::UPDATE_CARD;
use crate::sys::linux::{live, over, window as own};
use crate::sys::under::Under;
use gpui::{div, prelude::*, px, App, AsyncApp, BoxShadow, Context, Window};
use gpui_platform_linux::gpui_renderer_wgpu::{Overlay, WgpuRenderer};
use sharecrab_linux::Screen;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the card is there for.
pub enum What {
    /// An update to this version.
    Update(String),
    /// The installation of this version over a Sharecrab that runs.
    Install(String),
    /// A first start.
    Start,
}

/// Seconds: how long the card takes to come where none was, and to go where it can't become the window; and how
/// long its shadow and the frame of an older card take to give way.
const FADES: f32 = 0.25;
/// Seconds: how long the card goes to the middle of the window, if it's elsewhere.
const GOES: f32 = 0.45;
/// Seconds: how long the C turns on the card of a first start, and at which of its pictures the shutter takes over:
/// it begins where the C swings back before its turn, and ends where it is fastest.
const TURNS: f32 = 0.7;
const TAKEN: f32 = 66.0;
/// How long the closed shutter waits for Sharecrab. Then it opens on the card.
const PATIENCE: Duration = Duration::from_secs(10);
/// Seconds: how long the shutter stays closed over Sharecrab's window at least. (The blades turn over first, so nothing
/// of the window is seen for a tenth of a second more: the desktop needs that to bring it up.)
const SETTLES: f32 = 0.02;
/// Seconds: how long the card's shadow takes to go, once the window has its own.
const GIVES_WAY: f32 = 0.12;
/// How long the card says why nothing was installed.
const FAILED_HOLD: Duration = Duration::from_secs(6);
/// How long the card stays at most until the window of the Sharecrab from before is back.
const BACK: Duration = Duration::from_secs(5);
/// How round the card's corners are, at 100 %.
const CORNER: f32 = 8.0;

/// Shows the card while `work` goes on on its own thread, and the shutter to the Sharecrab that it starts. `was`: where
/// its window was (`native::place_of`). It returns once all is done and nothing is left on the screen.
pub fn play(what: What, was: Option<Vec<f32>>, work: impl FnOnce(ToCard) -> Option<String> + Send + 'static) {
    crate::sys::run(move |cx: &mut App| {
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        let settings = crate::settings::Settings::load();
        crate::icons::set_theme(settings.dark_theme);
        crate::icons::set_colours(&settings.colour_theme, &settings.custom_theme);
        crate::icons::set_gradients(settings.gradients);
        let (tell, told) = async_channel::unbounded();
        let (shown, is_shown) = sync_channel(1);
        let to_card = ToCard { tell: tell.clone(), shown: Arc::new(crate::locks::Mutex::new(Some(is_shown))) };
        // (Whatever becomes of the card, the work is done.)
        crate::faults::spawn(crate::faults::Code::Update, move || {
            let why = work(to_card);
            let _ = tell.try_send(Told::Done(why));
        });
        cx.spawn(async move |cx| {
            let for_update = matches!(what, What::Update(_));
            let exe = sharecrab_linux::install::program();
            let looked = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, move || exe.map(|exe| look(&exe, for_update)).unwrap_or_default());
            let found = looked.await.unwrap_or_default();
            match open(what, found, was, shown, cx).await {
                Ok(card) => {
                    while let Ok(told) = told.recv().await {
                        let done = matches!(told, Told::Done(_));
                        // (It's gone once the shutter is open.)
                        let _ = card.update(cx, |card, _, cx| card.hear(told, cx));
                        if done {
                            break;
                        }
                    }
                    while card.update(cx, |_, _, _| ()).is_ok() {
                        cx.background_executor().timer(Duration::from_millis(30)).await;
                    }
                }
                Err(e) => {
                    crate::applog::line(&format!("Error: the update's card couldn't be shown: {e:#}"));
                    while told.recv().await.is_ok_and(|told| !matches!(told, Told::Done(_))) {}
                }
            }
            Under { setup: std::process::id(), at: [0; 4], full: false }.forget();
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn open(what: What, found: Found, was: Option<Vec<f32>>, shown: SyncSender<()>, cx: &mut AsyncApp) -> gpui::Result<gpui::WindowHandle<Card>> {
    let near = found.near();
    over::open_over(
        crate::titlebar::UPDATE_TITLE,
        near,
        cx,
        move |window, cx| {
            // (It isn't closed while the work goes on.)
            window.on_window_should_close(cx, |_, _| false);
            cx.new(|_| Card { shown: Some(shown), ..Card::new(what) })
        },
        move |screen, window, cx| {
            let (scene, all) = Scene::new(screen, found, was.as_deref(), window);
            if let Some(card) = window.root::<Card>().flatten() {
                card.update(cx, |card, _| {
                    // (Only for the way to the window, a first start needs no card.)
                    if !scene.grows && matches!(card.what, What::Start) {
                        return window.remove_window();
                    }
                    if scene.grows {
                        set(window, Box::new(Blades::new(card.draws.clone())));
                    }
                    card.scene = Some(Rc::new(scene));
                });
            }
            // (Sharecrab's window comes under it.)
            let kept = own::x11_number(window).map_or(Ok(()), sharecrab_linux::windows::keep_above);
            kept.unwrap_or_else(|e| crate::applog::line(&format!("Error: the update's card may not stay on top: {e:#}")));
            window.refresh();
            all
        },
    )
    .await
}

fn set(window: &Window, overlay: Box<dyn Overlay>) -> Option<()> {
    window.with_renderer(|r| r.downcast_mut::<WgpuRenderer>().map(|r| r.set_overlay(Some(overlay)))).flatten()
}

/// Where all of it is. The places count from the window's corner, in the pixels it's drawn with.
struct Scene {
    /// How many of them one of the card is at 100 %.
    k: f32,
    /// The window's corner in the desktop's units, and how many pixels one of these is.
    corner: (i32, i32),
    fine: f32,
    /// The window's size.
    size: (f32, f32),
    /// The card at first, and where it goes.
    card: [Area; 2],
    goal: Area,
    under: Under,
    /// Whether the card becomes the window. If not, it goes once that is there.
    grows: bool,
    /// Whether a shadow around it can be seen through.
    clear: bool,
    /// Whether the person wants things to move and to fade.
    moves: bool,
    old: Option<(Arc<gpui::RenderImage>, Area)>,
    /// When the C and the waves of the older card began to move.
    began: Option<[Instant; 2]>,
    over_old: bool,
    /// Whether the older card has the place and the size of this one. If not, they fade into each other.
    shaped: bool,
}

/// Left, top, width and height.
type Area = [f32; 4];

impl Scene {
    /// With the area of the window, in the desktop's units.
    fn new(screen: &Screen, found: Found, was: Option<&[f32]>, window: &Window) -> (Scene, Rect) {
        let k = over::units(window);
        let fine = window.scale_factor() / k;
        let p = &screen.place;
        let screen = Rect { x: p.x, y: p.y, w: p.width as i32, h: p.height as i32 };
        let free = free(screen);
        let Goal { outer, at, full } = found.goal(was, free, k);
        let clear = live();
        // (Without a graphics card, the processor would take too long for each picture.)
        let quick = window.gpu_specs().is_some_and(|card| !card.is_software_emulated);
        let moves = crate::sys::pc::moves();
        let grows = clear && quick && moves && is_told();
        let card = found.old.as_ref().map_or_else(|| card_in(&outer, k), |old| if old.shaped { old.at } else { card_in(&old.at, k) });
        let shaped = found.old.as_ref().is_none_or(|old| old.shaped);
        let to = if grows && !lies_in(&card, &outer) { card_in(&outer, k) } else { card };
        let far = if clear { (SHADOW * k).round() as i32 } else { 0 };
        // (As large as a whole screen, a window can be taken for a game.)
        let within = if over::on_x11() && !over::knows_pointer() { free.0 } else { screen };
        let shadowed = |r: Rect| Rect { x: r.x - far, y: r.y - far, w: r.w + 2 * far, h: r.h + 2 * far }.intersect(&within).unwrap_or(r);
        let mut all = vec![card, shadowed(card)];
        if grows {
            all.extend([to, shadowed(to), outer, shadowed(outer)]);
            // (The shutter has to reach the window wherever the desktop puts it.)
            all.extend(Some(free.0).filter(|_| !is_sure()));
        }
        let old = found.old.and_then(|Old { around, .. }| around).filter(|_| clear);
        all.extend(old.as_ref().map(|old| old.1));
        let all = around_all(&all);
        let area = |r: &Rect| [(r.x - all.x) as f32 * fine, (r.y - all.y) as f32 * fine, r.w as f32 * fine, r.h as f32 * fine].map(f32::round);
        let scene = Scene {
            k: k * fine,
            corner: (all.x, all.y),
            fine,
            size: (all.w as f32 * fine, all.h as f32 * fine),
            card: [area(&card), area(&to)],
            goal: area(&outer),
            under: Under { setup: std::process::id(), at, full },
            grows,
            clear,
            moves,
            over_old: old.is_some(),
            shaped,
            old: old.map(|(picture, at)| (picture, area(&at))),
            began: found.began,
        };
        (scene, all)
    }

    fn area(&self, r: &Rect) -> Area {
        [(r.x - self.corner.0) as f32, (r.y - self.corner.1) as f32, r.w as f32, r.h as f32].map(|v| (v * self.fine).round())
    }
}

fn between(a: &Area, b: &Area, part: f32) -> Area {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// The shutter on its way.
struct Shut {
    began: Instant,
    start: Start,
    /// (While it's there, a Sharecrab that starts keeps its window back until the shutter is closed.)
    _plays: Option<Held>,
    told: bool,
    /// Sharecrab's window: since when it is drawn, and where it stands.
    drawn: Option<Instant>,
    stands: Option<(Instant, Option<Area>)>,
    /// Seconds after it began, and whether that is on Sharecrab's window.
    opens: Option<(f32, bool)>,
}

struct Card {
    what: What,
    /// (Until it has its place, it shows nothing.)
    scene: Option<Rc<Scene>>,
    draws: Rc<Cell<Option<Drawn>>>,
    turn: Rc<Cell<Turn>>,
    /// When it was drawn first, when the Sharecrab from before was gone, and since when the card goes.
    came: Option<Instant>,
    /// (Told once all of it is there: what is under it may go then.)
    shown: Option<SyncSender<()>>,
    closed: Option<Instant>,
    goes: Option<Instant>,
    /// (It played already, or won't.)
    shut: Option<Shut>,
    played: bool,
    app: Option<u32>,
    gone: bool,
    skipped: bool,
    failed: Option<String>,
    keys: Option<own::Keys>,
}

impl Card {
    fn new(what: What) -> Card {
        Card { what, scene: None, draws: Rc::new(Cell::new(None)), turn: Rc::new(Cell::new(Turn { at: 0.0, then: Instant::now() })), came: None, shown: None, closed: None, goes: None, shut: None, played: false, app: None, gone: false, skipped: false, failed: None, keys: None }
    }

    fn hear(&mut self, told: Told, cx: &mut Context<Self>) {
        match told {
            Told::Closed => self.closed = Some(Instant::now()),
            Told::Starts(answer) => {
                let Some(scene) = self.scene.clone() else { return drop(answer.send(Vec::new())) };
                let plays = scene.grows.then(|| Held::new(&scene.under.plays()));
                // (Asked too long ago, it started without the shutter.)
                if answer.send(scene.under.arguments().to_vec()).is_ok() {
                    if let Some(plays) = plays {
                        self.shut_soon(plays, cx);
                    }
                }
            }
            Told::Started(process) => {
                self.app = Some(process);
                if let (What::Start, Some(scene)) = (&self.what, &self.scene) {
                    let plays = Held::new(&scene.under.plays());
                    self.shut_soon(plays, cx);
                }
            }
            // It's up before its window shows. The card stays until then.
            Told::Up => {
                if !self.played {
                    self.leave_with(self.app, Duration::from_millis(300), cx);
                }
            }
            Told::Failed => self.gone = true,
            Told::Done(why) => {
                let failed = why.is_some();
                self.failed = why;
                if failed {
                    // (An older card of another shape gives way to what this one says.)
                    self.closed.get_or_insert_with(Instant::now);
                }
                if failed && !self.gone {
                    // Nothing was installed.
                    cx.spawn(async move |card, cx| {
                        cx.background_executor().timer(FAILED_HOLD).await;
                        card.update(cx, |card, _| card.goes = Some(Instant::now()))
                    })
                    .detach();
                } else if !self.played && self.goes.is_none() {
                    // (The one from before comes back.)
                    self.leave_with(None, Duration::ZERO, cx);
                }
            }
        }
        cx.notify();
    }

    /// The card goes once the main window is there: of this process, or of the installed program.
    fn leave_with(&mut self, app: Option<u32>, more: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |card, cx| {
            let looked = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, move || {
                let since = Instant::now();
                let is_there = || match app {
                    Some(app) => stands(app).is_some(),
                    None => sharecrab_linux::install::program().is_ok_and(|exe| look(&exe, false).is_open()),
                };
                while sharecrab_linux::around::can() == sharecrab_linux::Can::Yes && since.elapsed() < BACK && !is_there() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::thread::sleep(more);
            });
            looked.await;
            card.update(cx, |card, cx| {
                card.goes.get_or_insert_with(Instant::now);
                cx.notify();
            })
        })
        .detach();
    }

    /// The shutter begins as soon as the card is where it goes.
    fn shut_soon(&mut self, plays: Held, cx: &mut Context<Self>) {
        self.played = true;
        let mut plays = Some(plays);
        cx.spawn(async move |card, cx| loop {
            let begun = card.update(cx, |card, cx| {
                let (Some(scene), Some(came)) = (card.scene.clone(), card.came) else { return false };
                let goes = if scene.card[0] == scene.card[1] { 0.0 } else { GOES };
                let waits = if let What::Start = card.what { TURNS } else { goes };
                let fades = !scene.shaped && card.closed.is_none_or(|at| at.elapsed().as_secs_f32() < FADES);
                if fades || came.elapsed().as_secs_f32() < waits {
                    return false;
                }
                let turn = card.turn.get();
                let (at, half) = card.c();
                let side = (half * 2.0 * scene.k).round();
                let ([left, top, w, h], goal) = (scene.card[1], scene.goal);
                let middle = (goal[0] + goal[2] / 2.0, goal[1] + goal[3] / 2.0);
                // (The card shows the C's picture on whole pixels.)
                let place = |from: f32, at: f32, middle: f32| from + ((at - half) * scene.k).round() + side / 2.0 - middle;
                let start = Start {
                    at: (place(left, at.0, middle.0), place(top, at.1, middle.1)),
                    half: side / 2.0,
                    frame: turn.at,
                    card: [left - middle.0, top - middle.1, left + w - middle.0, top + h - middle.1],
                };
                card.shut = Some(Shut { began: turn.then, start, _plays: plays.take(), told: false, drawn: None, stands: None, opens: None });
                cx.notify();
                true
            });
            if begun.unwrap_or(true) {
                return;
            }
            cx.background_executor().timer(Duration::from_millis(5)).await;
        })
        .detach();
    }

    /// The C on the card, at 100 %.
    fn c(&self) -> ((f32, f32), f32) {
        banner_c(UPDATE_CARD.0, if let What::Start = self.what { untitled_top(UPDATE_CARD) } else { titled_top(UPDATE_CARD.1) })
    }
}

/// What is drawn of the card, besides the shutter.
struct Look {
    /// The card with its letters, if it's seen.
    card: Option<Area>,
    /// What throws a shadow, how round it is and how strong the shadow is.
    shadow: (Area, f32, f32),
    /// How much is there of all, and of the older card.
    all: f32,
    old: f32,
    /// How much of the card is there.
    comes: f32,
}

impl Card {
    /// How it looks now. None: it's gone.
    fn look(&mut self, scene: &Scene, cx: &mut Context<Self>) -> Option<Look> {
        let now = Instant::now();
        let since = |at: Option<Instant>| at.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32());
        let came = since(self.came);
        let fade = |at: Option<Instant>| if scene.moves { ease(since(at), 0.0, FADES) } else { f32::from(at.is_some()) };
        let old = if scene.over_old { 1.0 - fade(self.closed) } else { 0.0 };
        // (Before an update there always is a card, also where nobody tells it. This one looks the same.)
        let had = scene.over_old || scene.began.is_some() || matches!(self.what, What::Update(_));
        // (Where nothing can be seen through it, it would go through black.)
        let comes = if had || !scene.clear { 1.0 } else { fade(self.came) };
        let shade = if had && !scene.over_old { fade(self.came) } else { 1.0 - old };
        let goes = if scene.clear { fade(self.goes) } else { f32::from(self.goes.is_some()) };
        let all = comes * (1.0 - goes);
        if self.goes.is_some() && all <= 0.0 {
            return None;
        }
        let corner = CORNER * scene.k;
        // (An older card has corners of its own.)
        let round = if scene.over_old && scene.shaped && self.closed.is_none() { 0.0 } else { corner };
        let card = between(&scene.card[0], &scene.card[1], ease(came, 0.0, GOES)).map(f32::round);
        let mut look = Look { card: Some(card), shadow: (card, round, shade), all, old, comes: if scene.shaped { 1.0 } else { 1.0 - old } };
        self.draws.set(None);
        let Some(mut shut) = self.shut.take() else { return Some(look) };
        let t = now.saturating_duration_since(shut.began).as_secs_f32();
        if self.gone && shut.start.grown(t) <= 0.0 {
            // (The new Sharecrab failed at once: the card is still a card, and goes as one.)
            self.leave_with(None, Duration::ZERO, cx);
            return Some(look);
        }
        if !shut.told && (t >= shut.start.closes() || self.skipped) {
            shut.told = true;
            self.keys = None;
            crate::updates::only_setup(&scene.under.closed());
        }
        if shut.told && shut.drawn.is_none() && crate::updates::held(&scene.under.name()) {
            shut.drawn = Some(now);
            self.find(cx);
        }
        self.skipped |= shut.drawn.is_some() && crate::updates::held(&scene.under.skipped());
        // The closed shutter goes to where the desktop put the window, before it opens there.
        let mut goal = scene.goal;
        let mut there = false;
        if let Some((found, Some(at))) = shut.stands {
            let part = if at == goal { 1.0 } else { ease(since(Some(found)), 0.0, FADES) };
            goal = between(&goal, &at, part);
            there = part >= 1.0;
        } else if shut.stands.is_some() {
            there = true;
        }
        if shut.opens.is_none() && t >= shut.start.closes() {
            if there && since(shut.drawn) >= SETTLES && !self.gone {
                shut.opens = Some((t, true));
            } else if self.gone || shut.drawn.is_none() && t >= PATIENCE.as_secs_f32() {
                shut.opens = Some((t, false));
            }
        }
        let opens = shut.opens.map(|o| o.0);
        let on_app = shut.opens.is_some_and(|o| o.1);
        if self.skipped && shut.drawn.is_some() || on_app && is_over(t, opens) {
            return None;
        }
        if is_over(t, opens) {
            // (It opened on the card: the new Sharecrab failed, or takes too long.)
            self.leave_with(self.app.filter(|_| !self.gone), Duration::ZERO, cx);
            return Some(look);
        }
        let (size, corner) = ((goal[2].round() as u32, goal[3].round() as u32), corner * (1.0 - shut.start.grown(t)));
        let mut pose = pose(size, corner, &shut.start, t, opens);
        // From the window's middle and its corner to the ones of this window.
        pose.frame[..2].copy_from_slice(&[scene.size.0, scene.size.1]);
        pose.place[0] += goal[0] + goal[2] / 2.0 - scene.size.0 / 2.0;
        pose.place[1] += goal[1] + goal[3] / 2.0 - scene.size.1 / 2.0;
        for (i, side) in pose.card.iter_mut().enumerate() {
            *side += goal[i % 2];
        }
        let picture = shut.start.loads(t).then(|| (shut.start.picture(t), shut.start.pixels()));
        self.draws.set(Some(Drawn { pose, picture }));
        let [left, top, right, bottom] = pose.card;
        if opens.is_none_or(|_| on_app) {
            // The window has a shadow of its own, once it's there.
            look.shadow = ([left, top, right - left, bottom - top], corner, shade * (1.0 - ease(since(shut.drawn), 0.0, GIVES_WAY)));
            look.card = look.card.filter(|_| pose.place[3] < 1.0 && opens.is_none());
        }
        self.shut = Some(shut);
        Some(look)
    }

    /// Where the desktop put Sharecrab's window.
    fn find(&self, cx: &mut Context<Self>) {
        let Some(app) = self.app else { return };
        cx.spawn(async move |card, cx| {
            let at = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, move || stands(app)).await.flatten();
            card.update(cx, |card, _| {
                let at = at.and_then(|at| Some(card.scene.as_ref()?.area(&at)));
                if let Some(shut) = &mut card.shut {
                    shut.stands = Some((Instant::now(), at));
                }
            })
        })
        .detach();
    }

    /// The card's letters: what goes on, and why nothing was installed.
    fn says(&self) -> (Option<&'static str>, Option<String>, Option<f32>) {
        let (title, line) = match (&self.what, &self.failed) {
            (_, Some(why)) => ("The update needs attention", why.clone()),
            (What::Update(version), None) => ("Update in progress", format!("Installing {version}\u{2026}")),
            (What::Install(version), None) => ("Installation in progress", format!("Installing {version}\u{2026}")),
            (What::Start, None) => return (None, None, None),
        };
        (Some(title), Some(line), Some(1.0))
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(scene) = self.scene.clone() else { return div() };
        if self.came.is_none() {
            self.came = Some(Instant::now());
            own::take_keys(&mut self.keys, window);
        }
        let Some(look) = self.look(&scene, cx) else {
            self.shut = None;
            window.defer(cx, |window, _| window.remove_window());
            return div();
        };
        window.request_animation_frame();
        if let Some(shown) = self.shown.take_if(|_| look.all >= 1.0) {
            window.on_next_frame(move |window, _| window.on_next_frame(move |_, _| _ = shown.try_send(())));
        }
        let fine = window.scale_factor();
        let at = |a: &Area| div().absolute().left(px(a[0] / fine)).top(px(a[1] / fine)).w(px(a[2] / fine)).h(px(a[3] / fine));
        let (thrown, round, strong) = look.shadow;
        let shadow = |down: f32, far: f32, dark: f32| BoxShadow::new(px(0.0), px(down * scene.k / fine), gpui::hsla(0.0, 0.0, 0.0, dark)).blur_radius(px(far * scene.k / fine));
        let ((title, line, progress), corner) = (self.says(), if scene.clear { round / fine } else { 0.0 });
        let card = look.card.map(|a| {
            // (Until the older one is gone, its C and waves are this card's too.)
            let began = scene.began.or_else(|| self.started());
            at(&a).opacity(look.comes).child(banner(Banner { key: "update-banner", width: a[2] / fine, height: a[3] / fine, corner, title, line, progress, done: self.failed.is_some(), began, turn: Some(self.turn.clone()), ..Default::default() }, window, cx))
        });
        let skip = cx.listener(|card, _: &gpui::MouseDownEvent, _, _| card.skipped |= card.shut.is_some());
        // (A key that is held since before was meant for something else.)
        let pressed = cx.listener(|card, key: &gpui::KeyDownEvent, _, _| card.skipped |= !key.is_held && card.shut.is_some());
        div()
            .size_full()
            .relative()
            .opacity(look.all)
            .on_any_mouse_down(skip)
            .capture_key_down(pressed)
            .children(scene.old.as_ref().filter(|_| look.old > 0.0).map(|(picture, a)| at(a).opacity(look.old).child(gpui::img(picture.clone()).size_full())))
            .children(scene.clear.then(|| at(&thrown).opacity(strong).rounded(px(round / fine)).shadow(vec![shadow(10.0, 30.0, 0.42), shadow(2.0, 6.0, 0.18)])))
            .children(card)
    }
}

impl Card {
    /// When the C and the waves of the first card began, so that the shutter takes the C over where it is fastest.
    fn started(&self) -> Option<[Instant; 2]> {
        let ahead = Duration::from_secs_f32(TAKEN / 60.0 - TURNS);
        let began = self.came.filter(|_| matches!(self.what, What::Start))?.checked_sub(ahead)?;
        Some([began; 2])
    }
}

#[test]
fn a_first_card_turns_to_where_the_shutter_takes_over() {
    let mut card = Card::new(What::Start);
    let came = Instant::now();
    card.came = Some(came);
    let turned = (came + Duration::from_secs_f32(TURNS) - card.started().unwrap()[0]).as_secs_f32() * 60.0;
    assert!((turned - TAKEN).abs() < 0.1);
}

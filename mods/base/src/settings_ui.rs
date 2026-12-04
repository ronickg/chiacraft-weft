//! The Graphics screens (Graphics, Fantasy, DLSS, Developer) in the menus' own window: the
//! engine's style 1 (`menu_panel`, its title at 3x, everything else at 2x, Done at the bottom), so
//! they look like Display, Controls and Sound beside them (settings-menu round 2, 12-02: the
//! small tabbed window with 1x text read as another game's menu). A mod's text has one size
//! (no fallback as the engine's `fit`), so the whole window drops to 1x where 2x has no room
//! (`text_scale`).

use std::sync::atomic::{AtomicU32, Ordering};

use weft_sdk::*;

/// The screen in GUI pixels, as the last frame saw it (`register`): a screen's build has no
/// client state of its own (`client_state` reads zeros there, so the first try drew 1x).
static GUI_W: AtomicU32 = AtomicU32::new(0);
static GUI_H: AtomicU32 = AtomicU32::new(0);

fn gui_size(_ui: &Ui) -> [f32; 2] {
    let [w, h] = [GUI_W.load(Ordering::Relaxed), GUI_H.load(Ordering::Relaxed)];
    if w == 0 || h == 0 {
        // Before a frame: 1920x1080 at GUI scale 2.
        return [960.0, 540.0];
    }
    [f32::from_bits(w), f32::from_bits(h)]
}

/// Keeps the screen's size in GUI pixels for the windows' builds.
pub fn register(r: &mut Registry) {
    r.client_frame(|c| {
        let st = c.state();
        let g = st.gui_scale.max(1.0);
        if st.window[0] > 0 && st.window[1] > 0 {
            GUI_W.store((st.window[0] as f32 / g).to_bits(), Ordering::Relaxed);
            GUI_H.store((st.window[1] as f32 / g).to_bits(), Ordering::Relaxed);
        }
    });
}

/// The window's text size: 2x as the engine's menus where the rows fit (1280x720 at GUI scale 2,
/// 640x360, the smallest), else 1x (GUI scale 4 and up at 1080p).
pub fn text_scale(ui: &Ui) -> f32 {
    let [w, h] = gui_size(ui);
    if w >= 600.0 && h >= 330.0 { 2.0 } else { 1.0 }
}

/// A row's columns at text size `t`, GUI pixels: the name (two lines where long), the value
/// between its arrows, what it costs.
pub const NAME_W: f32 = 64.0;
pub const VALUE_W: f32 = 58.0;
pub const COST_W: f32 = 96.0;
const ARROW: f32 = 10.0;
const GAP: f32 = 2.0;

/// Header rows every tab has room for (the presets and the GPU line), so every tab's window is
/// the same size and none moves when another opens.
const HEADER_ROWS: f32 = 2.0;

/// The window: `title` at 3x (2x at 1x text), the tabs in their fixed order with `here` pressed,
/// then `body` with the text size and the height its scrolled rows get, then Done.
pub fn settings_window(ui: &mut Ui, here: &str, tabs: &[crate::window::Tab], body: impl FnOnce(&mut Ui, f32, f32)) {
    let t = text_scale(ui);
    let [_, gh] = gui_size(ui);
    // As tall as the screen leaves (the engine's windows: 12 of margin above and below), and the
    // same height on every tab.
    let tall = (gh - 24.0).max(120.0);
    let row = 12.0 * t + 4.0;
    let fixed = 38.0 + 9.0 * (t + 1.0) + 6.0 + (row + 6.0) * (2.0 + HEADER_ROWS) + 6.0 * 2.0;
    let scroll = (tall - fixed).max(row * 3.0);
    let mut s = S::column().center().gap(6.0).pad_xy(20.0, 19.0).min_h(tall);
    s = s.min_w((NAME_W + VALUE_W + COST_W + 2.0 * ARROW + 4.0 * GAP + 8.0) * t + 40.0);
    ui.panel("menu_panel", s, |ui| {
        ui.text_styled(S::default().class("title").scale(t + 1.0).no_wrap(), here, &[]);
        ui.row(S::row().gap(3.0 * t).center(), |ui| {
            if !tabs.iter().any(|tab| tab.0 == here) {
                button(ui, t, here, S::default().selected(true), |_| {});
            }
            for &(key, open) in tabs {
                let on = key == here;
                button(ui, t, key, S::default().selected(on), move |c| {
                    if !on {
                        open(c)
                    }
                });
            }
        });
        ui.column(S::column().gap(4.0).stretch(), |ui| body(ui, t, scroll));
        ui.spacer();
        button(ui, t, "menu.done", S::default().min_w(100.0 * t).closes(), |c| c.client().menu_close());
    });
}

/// A button with its label at `t`, in the menus' button type.
pub fn button(ui: &mut Ui, t: f32, key: &str, s: S, f: impl Fn(&ClientView) + Send + Sync + 'static) {
    let key = key.to_string();
    ui.button_content(
        s,
        0,
        move |c, _| f(c),
        |ui| {
            ui.text_styled(S::column().class("menu_button").scale(t).no_wrap(), &key, &[]);
        },
    );
}

/// A heading over a group of rows, as the engine's (`settings.group.*`): left, at `t`.
pub fn heading(ui: &mut Ui, t: f32, key: &str) {
    ui.text_styled(S::default().class("title").scale(t).no_wrap(), key, &[]);
}

/// Rows built inside `f` are greyed (`dimmed`): what only the shader pack draws, while it is off.
/// They still step, so a value picked meanwhile holds for when it is back.
static DIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn dimmed(on: bool, f: impl FnOnce()) {
    let was = DIM.swap(on, Ordering::Relaxed);
    f();
    DIM.store(was, Ordering::Relaxed);
}

/// The text class of a row's name and value: dim inside `dimmed`.
fn row_class() -> &'static str {
    if DIM.load(Ordering::Relaxed) { "dim" } else { "" }
}

/// A row: `name` (what it does in its tooltip, `tip`), the value `value` writes between its less
/// and more arrows, then `after` (its cost).
#[allow(clippy::too_many_arguments)]
pub fn row(
    ui: &mut Ui,
    t: f32,
    name: &str,
    tip: &str,
    value: impl Fn(&ClientView, &mut TextOut) + Send + Sync + 'static,
    less: impl Fn(&ClientView) + Send + Sync + 'static,
    more: impl Fn(&ClientView) + Send + Sync + 'static,
    after: impl FnOnce(&mut Ui),
) {
    let (name, tip) = (name.to_string(), tip.to_string());
    ui.row(S::row().gap(GAP * t), move |ui| {
        let class = row_class();
        ui.text_styled(
            S::default()
                .class(class)
                .w(NAME_W * t)
                .scale(t)
                .tooltip(&tip),
            &name,
            &[],
        );
        arrow(ui, t, "video.base.less", less);
        ui.row(S::row().w(VALUE_W * t).center(), move |ui| {
            ui.text_bind_styled(S::default().class(class).scale(t), value);
        });
        arrow(ui, t, "video.base.more", more);
        after(ui);
    });
}

/// A row without arrows: `name`, then what `value` writes (frame generation where it can't run).
pub fn note_row(ui: &mut Ui, t: f32, name: &str, value: impl Fn(&ClientView, &mut TextOut) + Send + Sync + 'static) {
    let name = name.to_string();
    ui.row(S::row().gap(GAP * t), move |ui| {
        ui.text_styled(S::default().w(NAME_W * t).scale(t), &name, &[]);
        ui.text_bind_styled(
            S::default()
                .class("dim")
                .scale(t)
                .max_w((VALUE_W + COST_W + 2.0 * ARROW + 2.0 * GAP) * t),
            value,
        );
    });
}

/// A line of text (`key`, wrapping) with a button over the cost column (`button`): a note the
/// player can act on at once (the shader pack off, and "Turn on").
pub fn line_button(ui: &mut Ui, t: f32, key: &str, button_key: &str, f: impl Fn(&ClientView) + Send + Sync + 'static) {
    ui.row(S::row().gap(gap(t)), |ui| {
        ui.text_styled(S::default().scale(t).w(before_cost_w(t) - 8.0 * t), key, &[]);
        ui.row(S::row().w(8.0 * t - gap(t)), |_| {});
        button(ui, t, button_key, S::default(), f);
    });
}

/// A line of text across the rows, dim, at `t` (a note under a group).
pub fn note(ui: &mut Ui, t: f32, key: &str) {
    ui.text_styled(S::default().class("dim").scale(t).max_w(row_w(t)), key, &[]);
}

fn arrow(ui: &mut Ui, t: f32, key: &str, f: impl Fn(&ClientView) + Send + Sync + 'static) {
    let key = key.to_string();
    ui.button_content(
        S::default().size(ARROW * t + 2.0, ARROW * t + 2.0).pad(0.5),
        0,
        move |c, _| f(c),
        |ui| {
            ui.text_styled(S::column().class("button").scale(t).no_wrap(), &key, &[]);
        },
    );
}

/// A whole row's width at `t` (a note across the rows).
pub fn row_w(t: f32) -> f32 {
    (NAME_W + VALUE_W + COST_W + 2.0 * ARROW + 4.0 * GAP) * t
}

/// Where the cost column starts in a row at `t`: a line without arrows (the measuring line) puts
/// its button there, so it lines up with the costs under it.
pub fn before_cost_w(t: f32) -> f32 {
    (NAME_W + VALUE_W + 2.0 * ARROW + 3.0 * GAP) * t + 4.0
}

/// The gap between a row's columns at `t`.
pub fn gap(t: f32) -> f32 {
    GAP * t
}

/// The cost column's width at `t`.
pub fn cost_w(t: f32) -> f32 {
    COST_W * t
}

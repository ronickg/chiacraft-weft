//! Fingers on a touch screen, turned into what a mouse and keys give. Over a screen a finger is
//! the mouse where it touches, its left button down while it stays. In the world the touch
//! buttons (a list the player edits, `buttons`) press their action's keys; a finger on the
//! joystick (`STICK`, or near it) steers from its middle, as Bedrock's (pushed past its edge
//! forward it sprints); one on the hotbar picks that slot; one anywhere else turns the view, aimed
//! at the crosshair: a tap attacks what is there if it is a creature and uses it otherwise
//! (placing, opening; an item used by holding only opens what opens, or swings in the air), holding still
//! breaks the block there, or uses the item in hand where there is none or the item is one used
//! by holding (a bow, food).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use glam::Vec2;
use weft_abi::hud_anchor as a;
use winit::event::TouchPhase;
use winit::keyboard::KeyCode;

use crate::input::{Input, Key, PLACEMENT_MODE};
use crate::ui::Rect;

/// A touch button's action that is no bind: Escape, what pauses and closes.
pub const ESCAPE: &str = "escape";

/// One touch button: the action it presses, its side in GUI pixels, and whether a tap switches
/// it on and the next off instead of holding it.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub action: String,
    pub size: f32,
    pub toggle: bool,
}

/// chiacraft (phone-controls, 12-04): sizes are density-independent pixels (Android's dp), so a
/// button is as big under the thumb on the Pixel 10 (420 dpi) as on the Infinix (280 dpi); the
/// HUD turns them into GUI pixels (`gui`). A new button's side, the joystick ring's, and how far
/// from its middle the knob goes, as a part of the ring.
/// Research: `notes/research/phone-controls-2026-12-04.md` (48 dp the least a finger hits, Bedrock's
/// and Genshin's thumb buttons 64-80 dp, their sticks about a third of the screen's height).
pub const BUTTON_SIZE: f32 = 56.0;
pub const STICK_SIZE: f32 = 120.0;
pub const KNOB_REACH: f32 = 0.3;
/// Sizes the HUD editor lets a touch element take, dp.
pub const SIZES: (f32, f32) = (32.0, 320.0);

/// The joystick's HUD element.
pub const STICK: &str = "core:touch.move";
const PREFIX: &str = "core:touch.";

/// The buttons a phone starts with.
const DEFAULTS: [(&str, bool); 6] =
    [(ESCAPE, false), ("core:chat", false), ("core:inventory", false), ("core:sneak", true), ("core:jump", false), (PLACEMENT_MODE, false)];

/// chiacraft (android-hud-fit 12-03, dp since phone-controls 12-04): a new button's side by what it
/// does. Jump is the thumb's main button and biggest; the menu buttons along the top are smaller,
/// as on Bedrock, and still 48 dp, Android's least touch target.
pub fn default_size(action: &str) -> f32 {
    match action {
        "core:jump" => 72.0,
        "core:sneak" | "core:inventory" => 56.0,
        ESCAPE | "core:chat" | PLACEMENT_MODE => 48.0,
        _ => BUTTON_SIZE,
    }
}

/// GUI pixels per dp at the GUI scale in use, set with each HUD update (`set_gui_scale`).
static GUI_PER_DP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Physical pixels per dp: the phone's (`set_px_per_dp`), `--phone-dp` on a computer, else 2 (a
/// computer's touch screen: at GUI scale 2, a GUI pixel a dp).
fn px_per_dp() -> f32 {
    let dp = f32::from_bits(PX_PER_DP.load(std::sync::atomic::Ordering::Relaxed));
    if dp > 0.0 {
        return dp;
    }
    crate::app::api::launch_options()
        .get("phone-dp")
        .and_then(|v| v.parse().ok())
        .filter(|v: &f32| *v > 0.0)
        .unwrap_or(2.0)
}

/// The GUI scale the HUD is drawn at, for `gui` and `icon_side`.
static GUI_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_gui_scale(scale: f32) {
    let g = if scale > 0.0 { px_per_dp() / scale } else { 1.0 };
    GUI_PER_DP.store(g.to_bits(), std::sync::atomic::Ordering::Relaxed);
    GUI_SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The side of a button's 16-pixel icon, GUI pixels: about half the button, at a whole number of
/// screen pixels per icon pixel (Ronald, 12-04: "pixel art is fine but pixels gotta be clean and
/// smooth"), so every icon pixel is the same size and sharp. The UI's rects sit on whole screen
/// pixels (`Ui::text_unit`), and a picture enlarged that way is drawn crisp (`ui.wgsl` `sharp_uv`).
pub fn icon_side(button: f32) -> f32 {
    const ICON: f32 = 16.0;
    let scale = f32::from_bits(GUI_SCALE.load(std::sync::atomic::Ordering::Relaxed));
    if scale <= 0.0 {
        return (button * 0.5).round().max(8.0);
    }
    let times = (button * scale * 0.5 / ICON).round().max(1.0);
    times * ICON / scale
}

/// GUI pixels per dp now.
pub fn gui_per_dp() -> f32 {
    let g = f32::from_bits(GUI_PER_DP.load(std::sync::atomic::Ordering::Relaxed));
    if g > 0.0 { g } else { 1.0 }
}

/// `dp` in GUI pixels, whole ones (the textures' pixels stay even).
pub fn gui(dp: f32) -> f32 {
    (dp * gui_per_dp()).round().max(1.0)
}

/// The edges of the screen the controls keep clear of, as density-independent pixels: left, top,
/// right, bottom. Only the gesture bar along the bottom (its home pill sat on the hotbar's
/// slots); the world and the rest of the HUD use the whole screen, the camera's cut-out included
/// (Ronald, 12-03: "I would not respect the camera insets because I want to use the full
/// width"). Only on a phone (`set_px_per_dp`). The navigation bar's own insets add to it
/// (`set_nav_bar`).
const SAFE_DP: [f32; 4] = [0.0, 0.0, 0.0, 20.0];

/// chiacraft (phone-controls, 12-04): the navigation bar's insets, physical pixels (left, top,
/// right, bottom), from Android (`haptics::nav_bar_insets`). On the Galaxy A22 in landscape the
/// three buttons stand on the right, 90 px wide and see-through over the game: they covered a
/// third of jump, and a tap there opened Recents.
static NAV_BAR: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];

pub fn set_nav_bar(px: [i32; 4]) {
    for (a, v) in NAV_BAR.iter().zip(px) {
        a.store(v.clamp(0, 4096) as u32, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Asks Android for the navigation bar's insets again, at most once a second (turning the phone
/// moves the bar), into `set_nav_bar`.
pub fn refresh_nav_bar() {
    #[cfg(target_os = "android")]
    {
        static LAST: parking_lot::Mutex<Option<std::time::Instant>> = parking_lot::Mutex::new(None);
        let mut last = LAST.lock();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
        if let Some(px) = crate::haptics::nav_bar_insets() {
            set_nav_bar(px);
        }
    }
}

/// Physical pixels per density-independent pixel (Android's `density / 160`), 0 off a phone.
static PX_PER_DP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The screen's density, from Android's configuration at the start.
pub fn set_px_per_dp(v: f32) {
    let v = if v.is_finite() { v.clamp(0.0, 8.0) } else { 0.0 };
    PX_PER_DP.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The safe area's insets in GUI pixels at GUI scale `scale` (`SAFE_DP`, or the navigation bar
/// where it is wider), rounded up; zero off a phone. The HUD keeps its edges this far in (Pixel 10, 12-03: the hotbar sat under the
/// gesture bar's pill).
pub fn safe_area(scale: f32) -> [f32; 4] {
    let mut dp = f32::from_bits(PX_PER_DP.load(std::sync::atomic::Ordering::Relaxed));
    // A computer passes for a phone in tests: `--phone-dp 2.625` (the Pixel 10's 420 dpi).
    if dp <= 0.0 {
        dp = crate::app::api::launch_options()
            .get("phone-dp")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
    }
    if dp <= 0.0 || scale <= 0.0 {
        return [0.0; 4];
    }
    let mut out = [0.0; 4];
    for (i, o) in out.iter_mut().enumerate() {
        let bar = NAV_BAR[i].load(std::sync::atomic::Ordering::Relaxed) as f32;
        *o = ((SAFE_DP[i] * dp).max(bar) / scale).ceil();
    }
    out
}

/// GUI pixels from the safe area's edge.
const MARGIN: f32 = 6.0;
/// Density-independent pixels between two buttons in a row: chiacraft (phone-controls, 12-04), 6
/// GUI pixels let the top row's rims read as one on the Galaxy A22.
const GAP_DP: f32 = 12.0;
/// GUI pixels the top row keeps clear at the top right: the clock, the position and the minimap
/// stand there (base's `top_right` elements).
const TOP_RIGHT_CLEAR: f32 = 76.0;

/// Where a touch control goes until the player moves it (chiacraft, android-hud-fit 12-03), as a
/// HUD element's free spot `[ax, ay, x, y]`, inside the safe area `safe` (`safe_area`): the
/// joystick in the bottom left corner; jump in the bottom right corner with sneak and the
/// inventory in a row to its left, under the minimap; pause, chat and the grid in a row along the
/// top, left of the clock and the minimap. On the Pixel 10 the stacked column of key squares
/// covered the minimap. Another action the player added: `None`, in a flow (`place`). `size` is
/// each button's side, `None` for one the player removed (the row closes up).
pub fn default_at(action: &str, safe: [f32; 4], size: &dyn Fn(&str) -> Option<f32>) -> Option<[f32; 4]> {
    let [l, t, r, b] = safe;
    let bottom = -(MARGIN + b);
    // Right edges, from the window's right, of the bottom row and the top row.
    let mut x = -(MARGIN + r);
    let bottom_row = ["core:jump", "core:sneak", "core:inventory"];
    let top_row = [ESCAPE, "core:chat", PLACEMENT_MODE];
    if let Some(i) = bottom_row.iter().position(|a| *a == action) {
        for a in &bottom_row[..i] {
            x -= size(a).map_or(0.0, |s| s + gui(GAP_DP));
        }
        return Some([1.0, 1.0, x, bottom]);
    }
    if let Some(i) = top_row.iter().position(|a| *a == action) {
        x -= TOP_RIGHT_CLEAR;
        for a in &top_row[..i] {
            x -= size(a).map_or(0.0, |s| s + gui(GAP_DP));
        }
        return Some([1.0, 0.0, x, MARGIN + t]);
    }
    if action == STICK_ACTION {
        return Some([0.0, 1.0, MARGIN + l + 4.0, bottom]);
    }
    None
}

/// `default_at`'s name for the joystick (it has no action).
pub const STICK_ACTION: &str = "";

/// The buttons, the joystick's side, where they are kept, and a count of changes for the HUD.
struct Layout {
    buttons: Vec<Button>,
    stick: f32,
    file: PathBuf,
    generation: u64,
}

static LAYOUT: parking_lot::RwLock<Option<Layout>> = parking_lot::RwLock::new(None);

/// Reads `config/touch.txt` (`units = dp`, `stick = 120`, then `button = <action> <size> [toggle]`
/// in order). A file from before sizes were dp (no `units`) keeps its buttons at the new sizes.
/// An automated run keeps its own, so what a test sees never depends on it.
pub fn load(run_dir: &std::path::Path) {
    let dir = if crate::config::automated() { run_dir.join("test-config") } else { crate::paths::config(run_dir) };
    let file = dir.join("touch.txt");
    let src = std::fs::read_to_string(&file).unwrap_or_default();
    let mut stick = STICK_SIZE;
    let mut buttons = Vec::new();
    let dp = crate::kv::pairs(&src).any(|(_, name, value)| name == "units" && value.trim() == "dp");
    for (_, name, value) in crate::kv::pairs(&src) {
        let words: Vec<&str> = value.split_whitespace().collect();
        match (name, words.as_slice()) {
            ("stick", [size]) => stick = size.parse().unwrap_or(STICK_SIZE),
            ("button", [action, size, rest @ ..]) => buttons.push(Button {
                action: action.to_string(),
                size: size.parse().unwrap_or_else(|_| default_size(action)),
                toggle: rest.first() == Some(&"toggle"),
            }),
            _ => {}
        }
    }
    if src.trim().is_empty() {
        buttons = defaults();
    }
    if !dp {
        stick = STICK_SIZE;
        buttons
            .iter_mut()
            .for_each(|b| b.size = default_size(&b.action));
    }
    let generation = LAYOUT.read().as_ref().map_or(0, |l| l.generation + 1);
    *LAYOUT.write() = Some(Layout { buttons, stick, file, generation });
}

pub fn defaults() -> Vec<Button> {
    DEFAULTS
        .iter()
        .map(|&(action, toggle)| Button { action: action.into(), size: default_size(action), toggle })
        .collect()
}

pub fn buttons() -> Vec<Button> {
    LAYOUT
        .read()
        .as_ref()
        .map_or_else(defaults, |l| l.buttons.clone())
}

/// The joystick ring's side, dp.
pub fn stick_size() -> f32 {
    LAYOUT.read().as_ref().map_or(STICK_SIZE, |l| l.stick)
}

/// Changes so far, for what is built from the layout to know it is out of date.
pub fn generation() -> u64 {
    LAYOUT.read().as_ref().map_or(0, |l| l.generation)
}

/// New buttons; written out at once.
pub fn set_buttons(buttons: Vec<Button>) {
    edit(|l| l.buttons = buttons);
    save();
}

pub fn reset_sizes() {
    edit(|l| {
        l.stick = STICK_SIZE;
        for button in &mut l.buttons {
            button.size = default_size(&button.action);
        }
    });
    save();
}

/// Each touch element with its side in GUI pixels: the joystick and the buttons.
pub fn sizes() -> Vec<(String, f32)> {
    std::iter::once((STICK.to_string(), gui(stick_size())))
        .chain(
            buttons()
                .into_iter()
                .map(|b| (element(&b.action), gui(b.size))),
        )
        .collect()
}

/// A touch element's new side in GUI pixels (the HUD editor dragging its corner); `save` once
/// let go.
pub fn set_size(element: &str, size: f32) {
    let size = (size / gui_per_dp()).clamp(SIZES.0, SIZES.1).round();
    edit(|l| {
        if element == STICK {
            l.stick = size;
        } else if let Some(b) = action_of(element).and_then(|a| l.buttons.iter_mut().find(|b| b.action == a)) {
            b.size = size;
        }
    });
}

fn edit(f: impl FnOnce(&mut Layout)) {
    if let Some(l) = LAYOUT.write().as_mut() {
        f(l);
        l.generation += 1;
    }
}

pub fn save() {
    let guard = LAYOUT.read();
    let Some(l) = guard.as_ref() else { return };
    let mut text = format!("units = dp\nstick = {}\n", l.stick);
    for b in &l.buttons {
        text += &format!("button = {} {}{}\n", b.action, b.size, if b.toggle { " toggle" } else { "" });
    }
    let _ = l.file.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&l.file, text) {
        log::error!("saving {}: {e}", l.file.display());
    }
}

/// A button's HUD element.
pub fn element(action: &str) -> String {
    format!("{PREFIX}{action}")
}

/// The action of a button's HUD element.
pub fn action_of(element: &str) -> Option<&str> {
    element.strip_prefix(PREFIX).filter(|_| element != STICK)
}

/// Whether a HUD element is one of the touch controls (resizable in the HUD editor).
pub fn is_touch(element: &str) -> bool {
    element.starts_with(PREFIX)
}

/// Where a button goes until the player moves it: movement and the inventory by the right thumb,
/// the rest along the top right.
pub fn place(action: &str, index: usize) -> (&'static str, i32) {
    match action {
        "core:jump" | "core:sneak" | "core:inventory" => (a::BOTTOM_RIGHT, -(index as i32)),
        _ => (a::TOP_RIGHT, index as i32 - 64),
    }
}

/// The keys that set `action` off, to press on the player's behalf: its first bind's key with
/// the modifiers and the key held with it (`F3+KeyG`).
pub fn keys_of(input: &Input, action: &str, for_press: bool) -> Vec<Key> {
    if action == ESCAPE {
        return vec![Key::Code(KeyCode::Escape)];
    }
    input.keys_of(action, for_press)
}

/// What an action is called, for players to read: its bind's name (`key.<action>`).
pub fn action_name(action: &str) -> crate::ui::text::Arg {
    if action == ESCAPE {
        crate::ui::text::Arg::Text(crate::input::key_name(Key::Code(KeyCode::Escape)))
    } else {
        crate::ui::text::Arg::Name(crate::ui::text::Name::Key(action.to_string()))
    }
}

/// What a button shows: an icon (`gui/<name>`) for a key whose name is long, else the name.
pub enum Label {
    Icon(&'static str),
    Text(String),
}

/// chiacraft (android-hud-fit, 12-03): the picture of what a button does, for the actions a phone
/// starts with (a phone has no keys, so "Esc", "T" or "E" told a player nothing).
pub fn action_icon(action: &str) -> Option<&'static str> {
    Some(match action {
        ESCAPE => "touch_pause",
        "core:chat" => "touch_chat",
        "core:inventory" => "touch_inventory",
        "core:jump" => "touch_jump",
        "core:sneak" => "touch_sneak",
        _ => return None,
    })
}

pub fn label(input: &Input, action: &str) -> Label {
    if let Some(icon) = action_icon(action) {
        return Label::Icon(icon);
    }
    let keys = keys_of(input, action, false);
    if let [k] = keys[..]
        && let Some(icon) = icon(k)
    {
        return Label::Icon(icon);
    }
    Label::Text(
        keys.iter()
            .map(|&k| crate::input::key_name(k))
            .collect::<Vec<_>>()
            .join("+"),
    )
}

fn icon(k: Key) -> Option<&'static str> {
    use KeyCode as C;
    Some(match k {
        Key::Code(C::Escape) => "key_escape",
        Key::Code(C::ShiftLeft | C::ShiftRight) => "key_shift",
        Key::Code(C::ControlLeft | C::ControlRight) => "key_ctrl",
        Key::Code(C::AltLeft | C::AltRight) => "key_alt",
        Key::Code(C::Space) => "key_space",
        Key::Code(C::Tab) => "key_tab",
        Key::Code(C::Enter | C::NumpadEnter) => "key_enter",
        Key::Code(C::Backspace) => "key_backspace",
        Key::Code(C::ArrowUp) => "key_up",
        Key::Code(C::ArrowDown) => "key_down",
        Key::Code(C::ArrowLeft) => "key_left",
        Key::Code(C::ArrowRight) => "key_right",
        Key::Mouse(0) => "key_mouse_left",
        Key::Mouse(1) => "key_mouse_right",
        Key::Mouse(2) => "key_mouse_middle",
        Key::Wheel(true) => "key_wheel_up",
        Key::Wheel(false) => "key_wheel_down",
        _ => return None,
    })
}

/// What the crosshair is on, for what a finger on the view does.
#[derive(Clone, Copy, Default)]
pub struct Aim {
    pub entity: bool,
    pub block: bool,
    /// The block does something of its own when used (a chest, a door).
    pub usable: bool,
    /// The item in hand is used by holding (food, a bow, a shield).
    pub holding_item: bool,
}

/// A finger still longer than this holds; let go sooner it was a tap.
const HOLD: Duration = Duration::from_millis(300);
/// GUI pixels a finger may wander and still be still.
const STILL: f32 = 6.0;
/// From the middle, as parts of the joystick's side: where steering starts, and where it
/// sprints (past the frame).
const DEAD: f32 = 0.05;
const SPRINT: f32 = 0.5;
/// Past this far from the middle (parts of the side) the ring moves after the thumb.
const FOLLOW: f32 = 0.6;
/// The view turns this much per physical pixel a finger moves, against the mouse's one.
const LOOK: f32 = 0.6;

enum Role {
    /// The mouse, over a screen.
    Mouse,
    Button {
        /// The touch button's action; `None` for a hotbar slot.
        action: Option<String>,
        keys: Vec<Key>,
        toggle: bool,
    },
    /// From the joystick's middle and its side, with the keys it holds.
    Stick { middle: Vec2, side: f32, held: Vec<Key> },
    /// Turning the view; once held still, the keys it holds.
    Look { moved: bool, held: Option<Vec<Key>> },
}

struct Finger {
    id: u64,
    /// GUI pixels.
    start: Vec2,
    last: Vec2,
    since: Instant,
    role: Role,
}

#[derive(Default)]
pub struct Touches {
    fingers: Vec<Finger>,
    /// chiacraft (phone-controls, 12-04): a tap's keys, let go at the next frame (`tick`).
    let_go: Vec<Key>,
}

/// The movement keys a finger `off` the joystick's middle holds, pressing and letting go of
/// what changed since `held`.
fn steer(input: &mut Input, off: Vec2, side: f32, held: &[Key]) -> Vec<Key> {
    let off = off / side;
    let mut want: Vec<Key> = [
        (off.y < -DEAD, "core:forward"),
        (off.y > DEAD, "core:back"),
        (off.x < -DEAD, "core:left"),
        (off.x > DEAD, "core:right"),
        (-off.y > SPRINT, "core:sprint"),
    ]
    .into_iter()
    .filter(|w| w.0)
    .flat_map(|w| keys_of(input, w.1, true))
    .collect();
    want.dedup();
    for &k in held.iter().filter(|k| !want.contains(k)) {
        input.key_up(k);
    }
    for &k in want.iter().filter(|k| !held.contains(k)) {
        input.key_down(k);
    }
    want
}

/// chiacraft (phone-controls, 12-04): a short buzz under the thumb, as Bedrock and Genshin give:
/// a touch button pressed, and a finger held still on the view starting to break or use.
#[derive(Clone, Copy)]
enum Haptic {
    Press,
    Hold,
}

fn haptic(h: Haptic) {
    if !crate::settings::touch_haptics() {
        return;
    }
    // Android's HapticFeedbackConstants: VIRTUAL_KEY a key's tick, LONG_PRESS a firmer one.
    let _constant = match h {
        Haptic::Press => 1,
        Haptic::Hold => 0,
    };
    #[cfg(target_os = "android")]
    crate::haptics::perform(_constant);
}

/// A tap's keys go down now and up at the next frame (`Touches::tick`): pressed for this frame
/// and held through it, so what reads held keys sees the tap too. chiacraft (phone-controls,
/// 12-04): down and up in one frame, no block was placed on the Galaxy A22.
fn tap(input: &mut Input, keys: &[Key], let_go: &mut Vec<Key>) {
    keys.iter().for_each(|&k| input.key_down(k));
    let_go.extend(keys.iter().rev());
}

impl Touches {
    /// chiacraft (phone-controls): the buttons that show pressed: a finger on them, or switched
    /// on (a toggle whose keys are held), and whether a finger steers.
    pub fn pressed(&self, input: &Input) -> (Vec<String>, bool) {
        let mut on: Vec<String> = self
            .fingers
            .iter()
            .filter_map(|f| match &f.role {
                Role::Button { action: Some(a), .. } => Some(a.clone()),
                _ => None,
            })
            .collect();
        let toggles: Vec<Button> = buttons()
            .into_iter()
            .filter(|b| b.toggle && !on.contains(&b.action))
            .collect();
        for b in toggles {
            let keys = keys_of(input, &b.action, true);
            if !keys.is_empty() && keys.iter().all(|&k| input.held_key(k)) {
                on.push(b.action);
            }
        }
        on.sort();
        let steering = self
            .fingers
            .iter()
            .any(|f| matches!(f.role, Role::Stick { .. }));
        (on, steering)
    }

    /// Where the ring sits while a finger steers (it floats), its middle in GUI pixels.
    pub fn stick_middle(&self) -> Option<Vec2> {
        self.fingers.iter().find_map(|f| match &f.role {
            Role::Stick { middle, .. } => Some(*middle),
            _ => None,
        })
    }

    /// Where the knob is from the joystick's middle, GUI pixels.
    pub fn knob(&self) -> Vec2 {
        self.fingers
            .iter()
            .find_map(|f| match &f.role {
                Role::Stick { middle, side, .. } => Some((f.last - *middle).clamp_length_max(side * KNOB_REACH)),
                _ => None,
            })
            .unwrap_or(Vec2::ZERO)
    }

    /// A finger at physical `at`. `world`: the game has the input, no screen over it. `element`
    /// finds the HUD element at a point in GUI pixels and its place, `stick` is the joystick's.
    #[allow(clippy::too_many_arguments)]
    pub fn finger(
        &mut self,
        input: &mut Input,
        id: u64,
        phase: TouchPhase,
        at: Vec2,
        scale: f32,
        world: bool,
        aim: Aim,
        element: &dyn Fn(Vec2) -> Option<(String, Rect)>,
        stick: Option<Rect>,
    ) {
        let gui = at / scale;
        match phase {
            TouchPhase::Started => {
                let hit = if world { element(gui) } else { None };
                let button = hit
                    .as_ref()
                    .and_then(|(e, _)| action_of(e))
                    .and_then(|a| buttons().into_iter().find(|b| b.action == a));
                let role = if !world {
                    input.cursor = at;
                    input.key_down(Key::Mouse(0));
                    Role::Mouse
                } else if let Some(b) = button {
                    if b.action == PLACEMENT_MODE {
                        input.press_action(PLACEMENT_MODE);
                    }
                    let keys = if b.action == PLACEMENT_MODE { Vec::new() } else { keys_of(input, &b.action, true) };
                    if b.toggle && !keys.is_empty() && keys.iter().all(|&k| input.held_key(k)) {
                        keys.iter().rev().for_each(|&k| input.key_up(k));
                    } else {
                        keys.iter().for_each(|&k| input.key_down(k));
                    }
                    haptic(Haptic::Press);
                    Role::Button { action: Some(b.action), keys, toggle: b.toggle }
                } else if let Some((_, r)) = hit.filter(|(e, _)| e == "core:hotbar") {
                    let slots = crate::content::content().game.player_layout.hotbar as usize;
                    let slot = (((gui.x - r.x) / r.w * slots as f32) as usize).min(slots.saturating_sub(1));
                    let keys = crate::input::HOTBAR
                        .get(slot)
                        .map_or(Vec::new(), |a| keys_of(input, a, true));
                    keys.iter().for_each(|&k| input.key_down(k));
                    Role::Button { action: None, keys, toggle: false }
                } else if let Some(r) = stick.filter(|r| {
                    // chiacraft (phone-controls, 12-04): it floats, as Roblox's and Bedrock's: a
                    // thumb anywhere in the bottom left (about the left third, the lower two
                    // thirds of the screen) puts the ring under it and steers from there. One
                    // finger steers at a time; a second there turns the view.
                    let steering = self
                        .fingers
                        .iter()
                        .any(|f| matches!(f.role, Role::Stick { .. }));
                    !steering && gui.x <= r.x + r.w * 2.2 && gui.y >= r.y - r.h * 0.9
                }) {
                    let side = r.w.max(1.0);
                    // Not past its own spot toward the edges, so the ring stays on the screen.
                    let home = Vec2::new(r.x + r.w / 2.0, r.y + r.h / 2.0);
                    let middle = Vec2::new(gui.x.max(home.x), gui.y.min(home.y));
                    haptic(Haptic::Press);
                    Role::Stick { middle, side, held: steer(input, gui - middle, side, &[]) }
                } else {
                    Role::Look { moved: false, held: None }
                };
                self.fingers
                    .push(Finger { id, start: gui, last: gui, since: Instant::now(), role });
            }
            TouchPhase::Moved => {
                let Some(f) = self.fingers.iter_mut().find(|f| f.id == id) else { return };
                match &mut f.role {
                    Role::Mouse => input.cursor = at,
                    Role::Button { .. } => {}
                    Role::Stick { middle, side, held } => {
                        // Dragged well past the ring, the ring follows the thumb.
                        let off = gui - *middle;
                        let reach = *side * FOLLOW;
                        if off.length() > reach {
                            *middle += off - off.clamp_length_max(reach);
                        }
                        *held = steer(input, gui - *middle, *side, held)
                    }
                    Role::Look { moved, .. } => {
                        input.mouse_delta += (gui - f.last) * scale * LOOK;
                        *moved |= gui.distance(f.start) > STILL;
                    }
                }
                f.last = gui;
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(i) = self.fingers.iter().position(|f| f.id == id) else { return };
                let f = self.fingers.remove(i);
                match f.role {
                    Role::Mouse => input.key_up(Key::Mouse(0)),
                    Role::Button { keys, toggle: false, .. } => keys.iter().rev().for_each(|&k| input.key_up(k)),
                    Role::Button { .. } => {}
                    Role::Stick { held, .. } => held.into_iter().for_each(|k| input.key_up(k)),
                    Role::Look { held: Some(keys), .. } => keys.iter().rev().for_each(|&k| input.key_up(k)),
                    // Never turned into a hold (`tick`), it was a tap, however long it stayed: a
                    // frame slower than `HOLD` (the Galaxy A22, 12-04) brought the finger's lift
                    // after it, and the tap did nothing at all.
                    Role::Look { moved: false, .. } => {
                        // An item used by holding isn't started by a tap (a bow would twitch): with
                        // one a tap opens what opens, swings in the air, and on another block does
                        // nothing (an attack would break it in creative).
                        let action = if aim.entity {
                            Some("core:attack")
                        } else if !aim.holding_item || aim.usable {
                            Some("core:use")
                        } else if !aim.block {
                            Some("core:attack")
                        } else {
                            None
                        };
                        if let Some(action) = action {
                            tap(input, &keys_of(input, action, true), &mut self.let_go);
                        }
                    }
                    Role::Look { .. } => {}
                }
            }
        }
    }

    /// Each frame: a finger held still on the view long enough starts breaking the block under
    /// the crosshair, or using the item in hand.
    pub fn tick(&mut self, input: &mut Input, aim: Aim) {
        for k in self.let_go.drain(..) {
            input.key_up(k);
        }
        for f in &mut self.fingers {
            if let Role::Look { moved: false, held: held @ None } = &mut f.role
                && f.since.elapsed() >= HOLD
            {
                let action = if aim.block && !aim.holding_item { "core:attack" } else { "core:use" };
                let keys = keys_of(input, action, true);
                keys.iter().for_each(|&k| input.key_down(k));
                *held = Some(keys);
                haptic(Haptic::Hold);
            }
        }
    }
}

/// The touch buttons as a list to edit: added for any action from the controls, removed, held or
/// switched. Where they go and their sizes are the HUD editor's.
#[derive(Default)]
pub struct TouchButtons {
    /// Picking the action of a button to add.
    choosing: bool,
}

impl TouchButtons {
    fn choose(c: &mut crate::app::Ctx, on: bool) {
        if let Some(s) = c.screen::<TouchButtons>() {
            s.choosing = on;
        }
        c.requests.push(crate::app::Request::Rebuild);
    }

    fn change(c: &mut crate::app::Ctx, f: impl FnOnce(&mut Vec<Button>)) {
        let mut all = buttons();
        f(&mut all);
        set_buttons(all);
        c.requests.push(crate::app::Request::Rebuild);
    }
}

impl crate::screens::Screen for TouchButtons {
    fn name(&self) -> &str {
        "core:touch_buttons"
    }

    fn pauses(&self) -> bool {
        true
    }

    fn build(&mut self, ui: &mut crate::ui::Ui, cx: &crate::screens::BuildCx) {
        use crate::screens::{back_button, button, frame};
        use crate::ui::{Align, Style, text};
        let choosing = self.choosing;
        let row = |ui: &mut crate::ui::Ui, action: &str| {
            ui.container(Style::row().gap(6.0).self_align(Align::Stretch), |ui| {
                ui.panel("touch_button", Style::default().size(20.0, 20.0).center(), |ui| match label(cx.input, action) {
                    Label::Icon(icon) => drop(ui.add(
                        crate::ui::Kind::Image { texture: format!("core:gui/{icon}"), color: 0xFFFFFFFF },
                        Style::default().size(12.0, 12.0),
                    )),
                    Label::Text(t) => {
                        let n = ui.text(text::plain(&t), "label");
                        if let Some(t) = ui.text_mut(n) {
                            t.wrap = false;
                        }
                    }
                });
                let name = match action_name(action) {
                    text::Arg::Name(n) => n.spans(cx.lang, Some(cx.input)),
                    text::Arg::Text(t) => text::plain(&t),
                    _ => Vec::new(),
                };
                let n = ui.text(name, "default");
                // 2x like the button beside it (style 1).
                crate::screens::field_label(ui, cx, n);
                ui.nodes[n].style.w = crate::ui::Len::Px(0.0);
                ui.nodes[n].style.grow = 1.0;
            });
        };
        frame(ui, cx, if choosing { "touch.choose" } else { "touch.title" }, |ui| {
            ui.panel(
                "panel",
                Style::default()
                    .pad(8.0)
                    .gap(3.0)
                    .stretch()
                    .w(420.0)
                    .h(0.0)
                    .grow()
                    .min_h(60.0)
                    .scroll(),
                |ui| {
                    if choosing {
                        let actions = std::iter::once(ESCAPE.to_string()).chain(cx.input.binds.iter().map(|b| b.action.clone()));
                        for action in actions {
                            let a = action.clone();
                            ui.container(Style::row().gap(6.0).self_align(Align::Stretch), |ui| {
                                ui.container(Style::default().grow(), |ui| row(ui, &action));
                                button(ui, cx, "touch.add", &[], 80.0, move |c| {
                                    let action = a.clone();
                                    let size = default_size(&action);
                                    Self::change(c, |all| all.push(Button { action, size, toggle: false }));
                                    Self::choose(c, false);
                                });
                            });
                        }
                    } else {
                        for (i, b) in buttons().into_iter().enumerate() {
                            ui.container(Style::row().gap(6.0).self_align(Align::Stretch), |ui| {
                                ui.container(Style::default().grow(), |ui| row(ui, &b.action));
                                if b.action != PLACEMENT_MODE {
                                    let mode = if b.toggle { "touch.switch" } else { "touch.hold" };
                                    button(ui, cx, mode, &[], 80.0, move |c| Self::change(c, |all| all[i].toggle = !all[i].toggle));
                                }
                                button(ui, cx, "touch.remove", &[], 80.0, move |c| Self::change(c, |all| drop(all.remove(i))));
                            });
                        }
                    }
                },
            );
            ui.container(Style::row().gap(6.0), |ui| {
                if choosing {
                    back_button(ui, cx, "menu.back", &[], 120.0, |c| Self::choose(c, false));
                } else {
                    button(ui, cx, "touch.add_button", &[], 120.0, |c| Self::choose(c, true));
                    button(ui, cx, "controls.reset", &[], 120.0, |c| Self::change(c, |all| *all = defaults()));
                    back_button(ui, cx, "menu.done", &[], 120.0, |c| c.requests.push(crate::app::Request::Close));
                }
            });
        });
    }
}

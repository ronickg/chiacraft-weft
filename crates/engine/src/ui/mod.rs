//! Retained UI: a tree rebuilt when a screen opens (or the language, the packs or the scale change), bound
//! values polled every frame, geometry regenerated only when something actually changed.
//!
//! Layout is a small flexbox: rows/columns, padding, gap, grow, alignment. Sizes are in GUI pixels
//! and multiplied by the GUI scale when drawn. Text never overflows its box: it wraps, or shrinks
//! when wrapping is off.

pub mod audit;
pub mod edit;
pub mod font;
pub mod lang;
pub mod look;
pub mod meter;
pub mod render;
pub mod slider;
pub mod text;

use std::rc::Rc;

use glam::Vec2;
use text::{Arg, Span, TextLayout};

use crate::app::Ctx;

pub type NodeId = usize;
pub type Action = Rc<dyn Fn(&mut Ctx)>;
pub type TextBind = Box<dyn Fn(&Ctx) -> (String, Vec<Arg>)>;
pub type FloatBind = Box<dyn Fn(&Ctx) -> f32>;
pub type BoolBind = Box<dyn Fn(&Ctx) -> bool>;

/// One of a row of icons' `abi::icon_effect`s, with its value this frame.
pub struct IconEffect {
    pub kind: u32,
    pub bind: Option<FloatBind>,
    pub amount: f32,
    pub value: f32,
    /// `LOOK`: the class drawn instead.
    pub class: String,
}

/// A row of icons as `abi::icon_effect::MAX` makes it: how many icons, in how many rows of
/// `count`, and the pixels from one row to the next (vanilla's hearts: closer the more there are).
pub fn icon_rows(count: u32, effects: &[IconEffect]) -> (u32, u32, f32) {
    let count = count.max(1);
    let icons = effects
        .iter()
        .find(|e| e.kind == weft_abi::icon_effect::MAX)
        .map_or(count, |e| (e.value.max(0.0) / 2.0).ceil() as u32);
    let rows = icons.div_ceil(count).max(1);
    (icons, rows, (12.0 - rows as f32).clamp(3.0, 10.0))
}
pub type ItemBind = Box<dyn Fn(&Ctx) -> (u32, u32)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Auto,
    Px(f32),
    Pct(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    Between,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub row: bool,
    pub pad: [f32; 4],
    pub gap: f32,
    pub w: Len,
    pub h: Len,
    pub min: [f32; 2],
    pub max_w: f32,
    pub max_h: f32,
    pub grow: f32,
    pub align: Align,
    pub justify: Justify,
    pub self_align: Option<Align>,
    /// Children scroll inside this node (mouse wheel) and are clipped to it.
    pub scroll: bool,
    /// Its scroll bar goes just past its right edge, taking nothing from what it holds.
    pub bar_outside: bool,
    pub bar_thin: bool,
    /// A scrolling column stops only where a row starts, so its top row is never cut in half under
    /// what is above it (chiacraft style 1, Planner 11-24): a wheel step goes on to the next row
    /// start, and the end may leave less than a row empty below the last.
    pub snap_rows: bool,
    /// A plain color behind the node, RGBA.
    pub fill: Option<u32>,
    /// Placed at a point instead of in the flow: (x, y) in GUI pixels from the parent's inner
    /// corner, and which point of the node goes there (0..1 of its width and height).
    pub at: Option<[f32; 4]>,
    /// The point of the parent's inside `at` counts from, 0..1 of its width and height (top
    /// left unless said).
    pub at_from: [f32; 2],
}

impl Default for Style {
    fn default() -> Self {
        Style {
            row: false,
            pad: [0.0; 4],
            gap: 0.0,
            w: Len::Auto,
            h: Len::Auto,
            min: [0.0; 2],
            max_w: f32::INFINITY,
            max_h: f32::INFINITY,
            grow: 0.0,
            align: Align::Start,
            justify: Justify::Start,
            self_align: None,
            scroll: false,
            bar_outside: false,
            bar_thin: false,
            snap_rows: false,
            fill: None,
            at: None,
            at_from: [0.0; 2],
        }
    }
}

impl Style {
    /// See `at`: `pivot` [0.5, 1.0] puts the node's bottom middle on (x, y).
    pub fn at(mut self, x: f32, y: f32, pivot: [f32; 2]) -> Self {
        self.at = Some([x, y, pivot[0], pivot[1]]);
        self
    }
    /// `at` from point `from` of the parent's inside ([1.0, 0.0] its top right corner).
    pub fn at_from(mut self, from: [f32; 2], x: f32, y: f32, pivot: [f32; 2]) -> Self {
        self.at_from = from;
        self.at(x, y, pivot)
    }
    pub fn row() -> Style {
        Style { row: true, align: Align::Center, ..Default::default() }
    }
    pub fn pad(mut self, p: f32) -> Self {
        self.pad = [p; 4];
        self
    }
    pub fn pad_xy(mut self, x: f32, y: f32) -> Self {
        self.pad = [x, y, x, y];
        self
    }
    pub fn gap(mut self, g: f32) -> Self {
        self.gap = g;
        self
    }
    pub fn w(mut self, w: f32) -> Self {
        self.w = Len::Px(w);
        self
    }
    pub fn h(mut self, h: f32) -> Self {
        self.h = Len::Px(h);
        self
    }
    pub fn size(self, w: f32, h: f32) -> Self {
        self.w(w).h(h)
    }
    pub fn min_w(mut self, w: f32) -> Self {
        self.min[0] = w;
        self
    }
    pub fn min_h(mut self, h: f32) -> Self {
        self.min[1] = h;
        self
    }
    pub fn grow(mut self) -> Self {
        self.grow = 1.0;
        self
    }
    pub fn center(mut self) -> Self {
        self.align = Align::Center;
        self.justify = Justify::Center;
        self
    }
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    pub fn justify(mut self, j: Justify) -> Self {
        self.justify = j;
        self
    }
    pub fn scroll(mut self) -> Self {
        self.scroll = true;
        self
    }
    /// Whether a scrolling column stops at whole rows (`Style::snap_rows`).
    pub fn snap_rows(mut self, on: bool) -> Self {
        self.snap_rows = on;
        self
    }
    /// `scroll` with the bar just past the right edge (in the gap beside it).
    pub fn scroll_outside(mut self) -> Self {
        self.scroll = true;
        self.bar_outside = true;
        self
    }
    pub fn stretch(mut self) -> Self {
        self.align = Align::Stretch;
        self
    }
    pub fn self_align(mut self, a: Align) -> Self {
        self.self_align = Some(a);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Edges rounded to the nearest multiple of `unit` (sizes follow from the rounded edges, so
    /// neighbours stay touching). A unit of 0 leaves it as it is.
    pub fn snapped(&self, unit: f32) -> Rect {
        if unit <= 0.0 {
            return *self;
        }
        let r = |v: f32| (v / unit).round() * unit;
        let (x0, y0, x1, y1) = (r(self.x), r(self.y), r(self.x + self.w), r(self.y + self.h));
        Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
    }

    pub fn intersect(&self, o: Rect) -> Rect {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }
}

pub struct TextNode {
    pub spans: Vec<Span>,
    pub bind: Option<TextBind>,
    pub last: Option<(String, Vec<Arg>)>,
    pub layout: TextLayout,
    pub wrap: bool,
    /// Fit the whole layout inside the assigned rectangle (upstream's `fit`; ours is the scale below).
    pub fit_box: bool,
    /// Fixed-width glyphs, so changing numbers do not move the text after them.
    pub mono: bool,
    pub scale: f32,
    /// A larger scale the text takes when its box has room for it, else the largest whole scale
    /// below that fits, 1 at least (chiacraft, style 1: button labels at 2x and window headings at
    /// 3x, without widening a narrow box): measured 1x wide and `fit` tall, and centred in its
    /// box. 0 for none.
    pub fit: f32,
    /// With `fit`: the text stays at that scale and takes a second line in its box (when it
    /// wraps) instead of falling back to 1x, measured at it, so a column of them grows to fit
    /// (chiacraft settings-menu, 12-02: a settings slider's long name at 1x beside 2x ones
    /// looked broken, Ronald via Manager).
    pub keep_fit: bool,
    pub color: Option<u32>,
    pub center: bool,
    /// Class for the default color (`ui::look`).
    pub class: String,
    /// Line height in font units, if not the font's (tooltips: vanilla's 10 GUI pixels).
    pub line: Option<f32>,
}

/// Two clicks on one button closer than this are a double click.
pub const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);

pub enum Kind {
    Container {
        class: Option<String>,
    },
    Text(TextNode),
    Button {
        class: String,
        action: Option<Action>,
        /// Clicked twice in a row (`DOUBLE_CLICK`), after `action`.
        on_double: Option<Action>,
        enabled: bool,
        selected: bool,
        selected_bind: Option<BoolBind>,
    },
    Image {
        texture: String,
        color: u32,
    },
    /// An image shown while `bind` is above 0, that much opaque (up to 1): an overlay that comes
    /// and goes with what the game says.
    BoundImage {
        texture: String,
        bind: FloatBind,
        value: f32,
    },
    ImageRegion {
        texture: String,
        uv: [f32; 4],
    },
    Item {
        bind: ItemBind,
        last: (u32, u32),
    },
    /// `dir`: `abi::ui_dir` the bar fills towards.
    Progress {
        class: String,
        bind: FloatBind,
        value: f32,
        dir: u32,
    },
    /// `count` icons showing `value` in half steps (hearts): textures `gui/<class>_full`, `_half`, `_empty`.
    /// `shake`: at this or less they jump about, like hearts near the end.
    Icons {
        class: String,
        count: u32,
        bind: FloatBind,
        value: f32,
        dir: u32,
        shake: Option<f32>,
        effects: Vec<IconEffect>,
        /// The last change: the value before it, when (`shaders::clock`), whether up.
        change: Option<(f32, f32, bool)>,
    },
    /// Text field; `caret` is a char index. With an `area` it holds several lines.
    Input {
        value: String,
        caret: usize,
        max: usize,
        on_change: Option<Rc<dyn Fn(&mut Ctx, &str)>>,
        area: Option<Area>,
    },
    Slider(slider::Slider),
    /// Engine-drawn content (slots, 3D previews) identified by a tag.
    Custom {
        tag: u32,
        data: u64,
    },
}

pub struct Node {
    pub kind: Kind,
    pub style: Style,
    pub children: Vec<NodeId>,
    pub rect: Rect,
    pub id: Option<String>,
    pub tooltip: Option<Vec<Span>>,
    /// GUI texture drawn by custom nodes that want one (the silhouette of an empty slot).
    pub icon: Option<String>,
    measured: [f32; 2],
    /// Visible part when inside a scrolling node, GUI units.
    pub clip: Option<Rect>,
    /// A scrolling node whose content is longer than itself shows a bar.
    pub scrollbar: Option<Scrollbar>,
    /// Opens the recipes of the open menu when clicked (`ui.recipe_arrow`).
    pub recipes: bool,
    pub hidden: bool,
}

/// A recipe arrow's size in GUI pixels, wherever one is drawn.
pub const RECIPE_ARROW: [f32; 2] = [24.0, 16.0];

/// Where a scrolling node's bar is and how far it is scrolled, GUI units.
#[derive(Clone, Copy, Debug)]
pub struct Scrollbar {
    pub track: Rect,
    pub offset: f32,
    pub max: f32,
}

impl Scrollbar {
    /// Width the bar takes from the content, its gap included.
    pub const ROOM: f32 = 14.0;
    pub const HANDLE: [f32; 2] = [12.0, 15.0];
    /// From a node's edge to its bar outside it (`Style::scroll_outside`).
    pub const OUTSIDE_GAP: f32 = 3.0;

    /// The handle's rect.
    pub fn handle(&self) -> Rect {
        let (w, h) = (self.track.w, Self::HANDLE[1]);
        let y = self.track.y + (self.track.h - h).max(0.0) * (self.offset / self.max.max(1.0)).clamp(0.0, 1.0);
        Rect { x: self.track.x, y, w, h }
    }

    /// Offset that puts the handle's center at height `y`.
    fn offset_at(&self, y: f32) -> f32 {
        let h = Self::HANDLE[1];
        let t = (y - self.track.y - h / 2.0) / (self.track.h - h).max(1.0);
        t.clamp(0.0, 1.0) * self.max
    }
}

pub struct Ui {
    pub nodes: Vec<Node>,
    /// The layout was built from the local music library or transport state.
    pub read_music: bool,
    /// The screen supplies a Back/Done button or a close icon of its own.
    pub has_close: bool,
    stack: Vec<NodeId>,
    pub hovered: Option<NodeId>,
    pub pressed: Option<NodeId>,
    pub focused: Option<NodeId>,
    /// An open popup confines pointer hit testing to its subtree.
    pub modal: Option<NodeId>,
    /// Selection end in the focused text field, the caret being the other.
    pub anchor: Option<usize>,
    pub dirty: bool,
    /// Scroll offsets by node id (or index), kept across rebuilds.
    scroll: rustc_hash::FxHashMap<String, f32>,
    /// The scrolling node whose bar is being dragged.
    dragging: Option<NodeId>,
    pub size: Vec2,
    /// GUI pixels per font pixel, chosen by the caller so glyphs land on whole physical pixels.
    pub text_unit: f32,
    /// Font pixels per text unit in its one-line inputs (chiacraft: style 1's menu windows set 2,
    /// so a field's text is the size of the labels and buttons round it; Planner 11-24).
    pub input_scale: f32,
    /// When it opened (`shaders::clock`), for `open` animations.
    pub shown: f32,
    /// Fixed widths that grow as one column (`layout`): by the width's bits, the widest need.
    columns: rustc_hash::FxHashMap<u32, f32>,
    needs: rustc_hash::FxHashMap<u32, f32>,
}

impl Default for Ui {
    fn default() -> Self {
        Ui::new()
    }
}

impl Kind {
    pub fn input(value: &str, max: usize) -> Kind {
        Kind::Input { value: value.to_string(), caret: value.chars().count(), max, on_change: None, area: None }
    }

    /// A field of several lines (Enter breaks the line), its text shown through `format` if given
    /// (colors, `mono`; the glyphs' widths must not depend on what comes before them).
    pub fn text_area(value: &str, max: usize, format: Option<Format>) -> Kind {
        let area = Area {
            format,
            scroll: Rc::default(),
            wrap: true,
            inset: 0.0,
            follow_caret: std::cell::Cell::new(true),
            max_scroll: std::cell::Cell::new(0.0),
        };
        Kind::Input { value: value.to_string(), caret: 0, max, on_change: None, area: Some(area) }
    }
}

pub type Format = Rc<dyn Fn(&str) -> Vec<Span>>;

/// What a field of several lines has beyond a line's.
pub struct Area {
    pub format: Option<Format>,
    /// How far its text is moved left and up to keep the caret in sight, GUI units; shared with
    /// whoever builds it again, so a rebuild doesn't move the text.
    pub scroll: Rc<std::cell::Cell<[f32; 2]>>,
    /// Long lines go on in rows below, only as shown: the text keeps them whole.
    pub wrap: bool,
    /// Room kept free on the right (a button over the field's corner), GUI units.
    pub inset: f32,
    pub follow_caret: std::cell::Cell<bool>,
    pub max_scroll: std::cell::Cell<f32>,
}

/// One row of a field's text as drawn: chars `start..end` of line `line`, `at` the first one's
/// index in the whole text, with their spans, each one's width and where the row starts (a line
/// going on in another row is moved in), in font units.
pub struct Row {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub at: usize,
    pub spans: Vec<Span>,
    pub widths: Vec<f32>,
    pub indent: f32,
}

impl Row {
    /// From the field's left to before the row's char `col` (counted from the row's start).
    pub fn x(&self, col: usize) -> f32 {
        self.indent
            + self.widths[..col.min(self.widths.len())]
                .iter()
                .sum::<f32>()
    }
}

impl Area {
    pub fn room(&self, width: f32) -> f32 {
        (width - 8.0 - self.inset - Scrollbar::ROOM).max(1.0)
    }

    pub fn spans(&self, s: &str) -> Vec<Span> {
        self.format
            .as_ref()
            .map_or_else(|| text::plain(s), |f| f(s))
    }

    /// The text in rows: a row per line, or more where a line is wider than `room` (font units)
    /// and the field wraps. A line breaks after its last space or punctuation that fits, else
    /// where it stops fitting.
    pub fn rows(&self, value: &str, font: &font::Font, room: Option<f32>) -> Vec<Row> {
        let room = room.filter(|_| self.wrap);
        let mut rows = Vec::new();
        let mut at = 0;
        for (line, l) in value.split('\n').enumerate() {
            let spans = self.spans(l);
            let chars: Vec<char> = l.chars().collect();
            let widths: Vec<f32> = (0..chars.len())
                .map(|i| text::layout(&text::slice(&spans, i, i + 1), font, None).width)
                .collect();
            // Rows after a line's first go in past its own indent by two more chars, as editors
            // show them, while there is room for it.
            let lead = chars
                .iter()
                .take_while(|c| matches!(c, ' ' | '\u{a0}' | '\t'))
                .count();
            let mut more: f32 = widths[..lead].iter().sum::<f32>() + widths.first().copied().unwrap_or(0.0) * 2.0;
            if room.is_some_and(|room| more > room / 2.0) {
                more = 0.0;
            }
            let mut start = 0;
            loop {
                let indent = if start == 0 { 0.0 } else { more };
                let room = room.map(|r| r - indent);
                let mut end = start;
                let mut w = 0.0;
                while end < chars.len() && (end == start || room.is_none_or(|room| w + widths[end] <= room)) {
                    w += widths[end];
                    end += 1;
                }
                if end < chars.len() {
                    let soft = (start + 1..end)
                        .rev()
                        .find(|&i| matches!(chars[i - 1], ' ' | '\u{a0}' | ',' | '(' | '.'));
                    end = soft.unwrap_or(end);
                }
                rows.push(Row {
                    line,
                    start,
                    end,
                    at: at + start,
                    spans: text::slice(&spans, start, end),
                    widths: widths[start..end].to_vec(),
                    indent,
                });
                if end >= chars.len() {
                    break;
                }
                start = end;
            }
            at += chars.len() + 1;
        }
        rows
    }
}

/// The row char index `at` is drawn in: at a break, the start of the row after it.
pub fn row_of(rows: &[Row], at: usize) -> usize {
    (0..rows.len())
        .find(|&i| {
            let r = &rows[i];
            let last_of_line = rows.get(i + 1).is_none_or(|n| n.line != r.line);
            at < r.at + (r.end - r.start) || (at == r.at + (r.end - r.start) && last_of_line)
        })
        .unwrap_or(rows.len().saturating_sub(1))
}

/// Line and column (chars) of char index `at` in `s`.
pub fn line_col(s: &str, at: usize) -> (usize, usize) {
    let before: Vec<char> = s.chars().take(at).collect();
    let line = before.iter().filter(|&&c| c == '\n').count();
    let col = before.iter().rev().take_while(|&&c| c != '\n').count();
    (line, col)
}

impl Ui {
    pub fn new() -> Ui {
        let root = Node {
            kind: Kind::Container { class: None },
            style: Style::default().center(),
            children: Vec::new(),
            rect: Rect::default(),
            id: None,
            tooltip: None,
            icon: None,
            measured: [0.0; 2],
            clip: None,
            scrollbar: None,
            recipes: false,
            hidden: false,
        };
        Ui {
            nodes: vec![root],
            has_close: false,
            read_music: false,
            stack: vec![0],
            hovered: None,
            pressed: None,
            focused: None,
            modal: None,
            anchor: None,
            dirty: true,
            scroll: Default::default(),
            dragging: None,
            size: Vec2::ZERO,
            text_unit: 0.5,
            input_scale: 1.0,
            shown: crate::shaders::clock(),
            columns: Default::default(),
            needs: Default::default(),
        }
    }

    pub fn clear(&mut self) {
        let (scroll, shown, size) = (std::mem::take(&mut self.scroll), self.shown, self.size);
        *self = Ui::new();
        (self.scroll, self.shown, self.size) = (scroll, shown, size);
    }

    fn scroll_key(&self, id: NodeId) -> String {
        self.nodes[id]
            .id
            .clone()
            .unwrap_or_else(|| format!("#{id}"))
    }

    /// Scrolls the innermost scrolling node under `p` by `lines` wheel steps; true if one moved.
    pub fn scroll_at(&mut self, p: Vec2, lines: f32) -> bool {
        let Some(id) = (0..self.nodes.len()).rev().find(|&i| {
            (self.nodes[i].style.scroll || matches!(self.nodes[i].kind, Kind::Input { area: Some(_), .. }))
                && self.nodes[i].rect.contains(p)
                && self.nodes[i].clip.is_none_or(|c| c.contains(p))
                && self.in_modal(i)
                // a screen's root scrolls only when the screen is taller than the window, and
                // leaves the wheel to the rest otherwise
                && (i != 0 || self.nodes[0].scrollbar.is_some())
        }) else {
            return false;
        };
        if let Kind::Input { area: Some(area), .. } = &self.nodes[id].kind {
            let [x, y] = area.scroll.get();
            area.scroll
                .set([x, (y - lines * 20.0).clamp(0.0, area.max_scroll.get())]);
            area.follow_caret.set(false);
            self.dirty = true;
            return true;
        }
        // Held to its end, a node counts from there: up is further from it.
        let by = if self.nodes[id].style.justify == Justify::End { lines } else { -lines };
        let key = self.scroll_key(id);
        let v = self.scroll.entry(key).or_default();
        *v = (*v + by * 20.0).max(0.0);
        self.dirty = true;
        true
    }

    /// Mouse pressed at `p`: on a scroll bar it starts dragging (a click on the track jumps
    /// there). True if a bar took the click.
    pub fn bar_press(&mut self, p: Vec2) -> bool {
        let hit = (0..self.nodes.len()).rev().find(|&i| {
            self.nodes[i].scrollbar.is_some_and(|b| b.track.contains(p))
                && self.nodes[i].clip.is_none_or(|c| c.contains(p))
                && self.in_modal(i)
        });
        let Some(id) = hit else { return false };
        self.dragging = Some(id);
        self.bar_drag(p);
        true
    }

    /// Mouse held at `p` while dragging a bar; false when nothing is dragged.
    pub fn bar_drag(&mut self, p: Vec2) -> bool {
        let Some(id) = self.dragging else { return false };
        let Some(bar) = self.nodes.get(id).and_then(|n| n.scrollbar) else {
            self.dragging = None;
            return false;
        };
        let at = bar.offset_at(p.y);
        if let Kind::Input { area: Some(area), .. } = &self.nodes[id].kind {
            let [x, _] = area.scroll.get();
            area.scroll.set([x, at]);
            area.follow_caret.set(false);
        } else {
            let key = self.scroll_key(id);
            let at = if self.nodes[id].style.justify == Justify::End { bar.max - at } else { at };
            self.scroll.insert(key, at);
        }
        self.dirty = true;
        true
    }

    pub fn bar_release(&mut self) {
        self.dragging = None;
    }

    pub fn dragging_bar(&self) -> Option<NodeId> {
        self.dragging
    }

    pub fn root_style(&mut self, s: Style) {
        self.nodes[0].style = s;
    }

    pub fn add(&mut self, kind: Kind, style: Style) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            style,
            children: Vec::new(),
            rect: Rect::default(),
            id: None,
            tooltip: None,
            icon: None,
            measured: [0.0; 2],
            clip: None,
            scrollbar: None,
            recipes: false,
            hidden: false,
        });
        let parent = *self.stack.last().unwrap();
        self.nodes[parent].children.push(id);
        self.dirty = true;
        id
    }

    pub fn open(&mut self, kind: Kind, style: Style) -> NodeId {
        let id = self.add(kind, style);
        self.stack.push(id);
        id
    }

    /// Makes an already added node the parent for following adds (until `close`).
    pub fn open_existing(&mut self, id: NodeId) {
        self.stack.push(id);
    }

    pub fn close(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    pub fn with(&mut self, kind: Kind, style: Style, f: impl FnOnce(&mut Ui)) -> NodeId {
        let id = self.open(kind, style);
        f(self);
        self.close();
        id
    }

    /// Takes a closed node with nothing in it out of its parent, as if it was never added.
    pub fn unlink_if_empty(&mut self, id: NodeId) {
        if self.nodes[id].children.is_empty() {
            let parent = *self.stack.last().unwrap();
            self.nodes[parent].children.retain(|&c| c != id);
        }
    }

    pub fn container(&mut self, style: Style, f: impl FnOnce(&mut Ui)) -> NodeId {
        self.with(Kind::Container { class: None }, style, f)
    }

    pub fn panel(&mut self, class: &str, style: Style, f: impl FnOnce(&mut Ui)) -> NodeId {
        self.with(Kind::Container { class: Some(class.to_string()) }, style, f)
    }

    pub fn spacer(&mut self) -> NodeId {
        self.add(Kind::Container { class: None }, Style::default().grow())
    }

    pub fn text(&mut self, spans: Vec<Span>, class: &str) -> NodeId {
        self.add(
            Kind::Text(TextNode {
                spans,
                bind: None,
                last: None,
                layout: TextLayout::default(),
                wrap: true,
                fit_box: false,
                mono: false,
                scale: 1.0,
                fit: 0.0,
                keep_fit: false,
                color: None,
                center: false,
                class: class.to_string(),
                line: None,
            }),
            Style::default(),
        )
    }

    pub fn text_bound(&mut self, class: &str, bind: TextBind) -> NodeId {
        self.add(
            Kind::Text(TextNode {
                spans: Vec::new(),
                bind: Some(bind),
                last: None,
                layout: TextLayout::default(),
                wrap: true,
                fit_box: false,
                mono: false,
                scale: 1.0,
                fit: 0.0,
                keep_fit: false,
                color: None,
                center: false,
                class: class.to_string(),
                line: None,
            }),
            Style::default(),
        )
    }

    pub fn button(&mut self, class: &str, style: Style, action: Action, f: impl FnOnce(&mut Ui)) -> NodeId {
        self.with(
            Kind::Button {
                class: class.to_string(),
                action: Some(action),
                on_double: None,
                enabled: true,
                selected: false,
                selected_bind: None,
            },
            style.center(),
            f,
        )
    }

    /// What clicking button `node` twice in a row does too.
    pub fn on_double_click(&mut self, node: NodeId, action: Action) {
        if let Kind::Button { on_double, .. } = &mut self.nodes[node].kind {
            *on_double = Some(action);
        }
    }

    pub fn text_mut(&mut self, id: NodeId) -> Option<&mut TextNode> {
        match &mut self.nodes[id].kind {
            Kind::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn set_id(&mut self, node: NodeId, id: &str) {
        self.nodes[node].id = Some(id.to_string());
    }

    pub fn find(&self, id: &str) -> Option<NodeId> {
        self.nodes.iter().position(|n| n.id.as_deref() == Some(id))
    }

    // ------------------------------------------------------------ layout

    /// Lays the tree out in `size`. Text-bearing widgets size to their words (chiacraft 11-24,
    /// Ronald: "It should be fairly simple to have it correct everywhere"): a button's fixed width
    /// is its least, and every one-line text or button given the same fixed width is
    /// a column that grows as one to its widest words (a label column, its spacers, a row of
    /// preset buttons), so no words are squeezed while there is room.
    pub fn layout(&mut self, size: Vec2, font: &font::Font) {
        self.size = size;
        self.columns.clear();
        self.needs.clear();
        self.measure(0, [size.x, size.y], font);
        let grown: rustc_hash::FxHashMap<u32, f32> = self
            .needs
            .drain()
            .filter(|&(bits, need)| need > f32::from_bits(bits) + 0.01)
            .collect();
        if !grown.is_empty() {
            self.columns = grown;
            self.measure(0, [size.x, size.y], font);
        }
        self.arrange(0, Rect { x: 0.0, y: 0.0, w: size.x, h: size.y }, font);
        self.assign_clips(0, None);
    }

    /// Framed widgets keep their words off their frame: at least `inset` (how far the frame's
    /// picture comes into the box, its `.gui`) and a GUI pixel on the left and right as padding.
    pub fn keep_off_frames(&mut self, inset: &mut dyn FnMut(&str) -> Option<[f32; 4]>) {
        for n in &mut self.nodes {
            let class = match &n.kind {
                Kind::Button { class, .. } if !class.is_empty() => class.as_str(),
                Kind::Container { class: Some(c) } if !c.is_empty() => c.as_str(),
                _ => continue,
            };
            if let Some([l, _, r, _]) = inset(class) {
                n.style.pad[0] = n.style.pad[0].max(l + 1.0);
                n.style.pad[2] = n.style.pad[2].max(r + 1.0);
            }
        }
    }

    fn assign_clips(&mut self, id: NodeId, clip: Option<Rect>) {
        self.nodes[id].clip = clip;
        let inner = if self.nodes[id].style.scroll {
            let r = self.nodes[id].rect;
            let p = self.nodes[id].style.pad;
            let own = Rect { x: r.x + p[0], y: r.y + p[1], w: (r.w - p[0] - p[2]).max(0.0), h: (r.h - p[1] - p[3]).max(0.0) };
            // Whole rows at the bottom too (`snap_rows`): the view ends after the last row it
            // holds whole, so no row shows cut in half (the Video tab's last row, 11-25).
            let mut own = own;
            let node = &self.nodes[id];
            if node.style.snap_rows && !node.style.row {
                let flow: Vec<Rect> = node
                    .children
                    .iter()
                    .filter(|&&c| self.nodes[c].style.at.is_none())
                    .map(|&c| self.nodes[c].rect)
                    .collect();
                let bottom = own.y + own.h;
                if flow.iter().all(|r| r.h <= own.h + 0.01) {
                    if let Some(end) = flow
                        .iter()
                        .filter(|r| r.y + r.h <= bottom + 0.5 && r.y + r.h > own.y)
                        .map(|r| r.y + r.h)
                        .reduce(f32::max)
                    {
                        own.h = end - own.y;
                    }
                }
            }
            Some(match clip {
                Some(c) => c.intersect(own),
                None => own,
            })
        } else {
            clip
        };
        for c in self.nodes[id].children.clone() {
            self.assign_clips(c, inner);
        }
    }

    fn resolve(len: Len, avail: f32) -> Option<f32> {
        match len {
            Len::Auto => None,
            Len::Px(v) => Some(v),
            Len::Pct(p) => Some(avail * p / 100.0),
        }
    }

    fn measure(&mut self, id: NodeId, avail: [f32; 2], font: &font::Font) -> [f32; 2] {
        let style = self.nodes[id].style;
        // A fixed width is a column's (`layout`): as wide as the widest need among the widgets
        // given that width.
        // Only what holds words or other widgets: a picture, bar or slot given the same width
        // keeps it (a 16 px icon never stretches to a heading's column).
        let holds = matches!(self.nodes[id].kind, Kind::Text(_) | Kind::Button { .. } | Kind::Container { .. });
        let fixed_w = match style.w {
            Len::Px(v) if holds => Some(v.max(self.columns.get(&v.to_bits()).copied().unwrap_or(0.0))),
            Len::Px(v) => Some(v),
            l => Self::resolve(l, avail[0]),
        };
        let fixed_h = Self::resolve(style.h, avail[1]);
        let pad_w = style.pad[0] + style.pad[2];
        let pad_h = style.pad[1] + style.pad[3];
        let inner_avail = [fixed_w.unwrap_or(avail[0]).min(style.max_w) - pad_w, fixed_h.unwrap_or(avail[1]) - pad_h];

        let unit = self.text_unit;
        let content = if let Kind::Text(t) = &mut self.nodes[id].kind {
            let kept = t.fit > 0.0 && t.keep_fit;
            let at = if kept { t.fit } else { t.scale };
            let max = if t.wrap { Some(inner_avail[0].max(8.0) / (at * unit)) } else { None };
            t.layout = text::layout_with(&t.spans, font, max, t.line.unwrap_or(font.line_height), t.mono);
            if kept {
                [t.layout.width * t.fit * unit, t.layout.height * t.fit * unit]
            } else if t.fit > 0.0 {
                [t.layout.width * unit, t.layout.height * t.fit * unit]
            } else {
                [t.layout.width * t.scale * unit, t.layout.height * t.scale * unit]
            }
        } else {
            match &self.nodes[id].kind {
                Kind::Item { .. } => [16.0, 16.0],
                Kind::Icons { count, dir, effects, .. } => {
                    let (_, rows, step) = icon_rows(*count, effects);
                    let (along, across) = (*count as f32 * 8.0 + 1.0, 9.0 + (rows - 1) as f32 * step);
                    if matches!(*dir, weft_abi::ui_dir::UP | weft_abi::ui_dir::DOWN) { [across, along] } else { [along, across] }
                }
                Kind::Slider(_) => [100.0, 12.0],
                Kind::Input { .. } => [120.0, 18.0],
                _ => {
                    let children = self.nodes[id].children.clone();
                    let (mut main, mut cross) = (0.0f32, 0.0f32);
                    // Nodes placed at a point take no room in the flow.
                    let placed: Vec<NodeId> = children
                        .iter()
                        .copied()
                        .filter(|&c| self.nodes[c].style.at.is_some())
                        .collect();
                    for c in placed {
                        self.measure(c, avail, font);
                    }
                    let children: Vec<NodeId> = children
                        .into_iter()
                        .filter(|&c| self.nodes[c].style.at.is_none())
                        .collect();
                    for (i, c) in children.iter().enumerate() {
                        let m = self.measure(*c, inner_avail, font);
                        let (cm, cc) = if style.row { (m[0], m[1]) } else { (m[1], m[0]) };
                        main += cm + if i > 0 { style.gap } else { 0.0 };
                        cross = cross.max(cc);
                    }
                    // A column that will scroll is wider by its bar, so the bar covers nothing.
                    if style.scroll && !style.bar_outside && !style.row && main + pad_h > fixed_h.unwrap_or(avail[1]) {
                        cross += Scrollbar::ROOM;
                    }
                    if style.row { [main, cross] } else { [cross, main] }
                }
            }
        };
        // Content is the floor: a fixed width is the least a widget takes, never less than its
        // words (a whole line, or the longest word of wrapping text) and what it holds, with its
        // padding. Heights stay as built (a 2x label is measured 2x tall; small buttons take 1x).
        let floor = content[0] + pad_w;
        if let (Len::Px(v), true) = (style.w, holds) {
            let e = self.needs.entry(v.to_bits()).or_insert(0.0);
            *e = e.max(floor);
        }
        let w = fixed_w
            .map_or(floor, |f| f.max(floor))
            .max(style.min[0])
            .min(style.max_w);
        // What scrolls up and down needs no more height than it gets: a row holding a long list
        // stays as tall as the screen, and so do the list's neighbors stretched beside it.
        let own_h = if style.scroll && !style.row { (content[1] + pad_h).min(avail[1]) } else { content[1] + pad_h };
        let h = fixed_h.unwrap_or(own_h).max(style.min[1]).min(style.max_h);
        self.nodes[id].measured = [w, h];
        [w, h]
    }

    fn arrange(&mut self, id: NodeId, rect: Rect, font: &font::Font) {
        // Every edge on the UI's pixel grid (a font pixel: half a GUI pixel at even GUI scales,
        // always whole screen pixels), so frames, items and text inside them line up exactly:
        // centring would otherwise leave half pixels.
        let rect = rect.snapped(self.text_unit);
        self.nodes[id].rect = rect;
        let style = self.nodes[id].style;
        let inner = Rect {
            x: rect.x + style.pad[0],
            y: rect.y + style.pad[1],
            w: (rect.w - style.pad[0] - style.pad[2]).max(0.0),
            h: (rect.h - style.pad[1] - style.pad[3]).max(0.0),
        };
        let unit = self.text_unit;
        // A text with a `fit` scale: that scale when the box has room, else 1x, moved down to
        // the middle of the `fit`-tall room it was measured for.
        let mut lower = 0.0;
        if let Kind::Text(t) = &mut self.nodes[id].kind
            && t.fit > 0.0
            && t.keep_fit
        {
            t.scale = t.fit;
        } else if let Kind::Text(t) = &mut self.nodes[id].kind
            && t.fit > 0.0
        {
            // The largest whole scale from `fit` down that fits, 1 at least.
            let mut s = t.fit;
            while s > 1.0 && t.layout.width * s * unit > inner.w + 0.5 {
                s = (s - 1.0).max(1.0);
            }
            t.scale = s;
            lower = (t.layout.height * (t.fit - s) / 2.0).round() * unit;
        }
        // Moved down, not longer: the box keeps to the room it was given (it ran `lower` into
        // the field under a label that fell back to 1x: the check's "siblings overlap").
        self.nodes[id].rect.y += lower;
        self.nodes[id].rect.h = (self.nodes[id].rect.h - lower).max(0.0);
        if let Kind::Text(t) = &mut self.nodes[id].kind {
            // Final fit: wrap to the box we actually got. Never a smaller scale (uneven pixels, and
            // not the UI's one size): one-line text the box can't hold wraps too, said once per
            // text so a check run lists every box too narrow for its words (`ui::audit` finds the
            // lines then running past their box).
            if !t.fit_box && t.layout.width * t.scale * unit > inner.w + 0.5 {
                if !t.wrap && t.layout.width > 0.0 {
                    squeezed(&text::plain_text(&t.spans), inner.w / (t.layout.width * t.scale * unit), inner.w);
                }
                t.layout = text::layout_with(&t.spans, font, Some(inner.w / (t.scale * unit)), t.line.unwrap_or(font.line_height), t.mono);
            }
            return;
        }
        if let Kind::Input { value, area: Some(area), .. } = &self.nodes[id].kind {
            let room = area.room(rect.w).max(unit);
            let rows = area.rows(value, font, Some(room / unit));
            let max = (rows.len() as f32 * font.line_height * unit - (rect.h - 8.0)).max(0.0);
            area.max_scroll.set(max);
            let [x, y] = area.scroll.get();
            let offset = y.clamp(0.0, max);
            area.scroll.set([x, offset]);
            self.nodes[id].scrollbar = (max > 0.0).then_some(Scrollbar {
                track: Rect {
                    x: rect.x + rect.w - 4.0 - Scrollbar::HANDLE[0],
                    y: rect.y + 4.0,
                    w: Scrollbar::HANDLE[0],
                    h: (rect.h - 8.0).max(0.0),
                },
                offset,
                max,
            });
        }
        let children = self.nodes[id].children.clone();
        let placed: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|&c| self.nodes[c].style.at.is_some())
            .collect();
        for c in placed {
            let ([x, y, px, py], [w, h]) = (self.nodes[c].style.at.unwrap(), self.nodes[c].measured);
            let [fx, fy] = self.nodes[c].style.at_from;
            let (ox, oy) = (inner.x + fx * inner.w, inner.y + fy * inner.h);
            self.arrange(c, Rect { x: ox + x - px * w, y: oy + y - py * h, w, h }, font);
        }
        let children: Vec<NodeId> = children
            .into_iter()
            .filter(|&c| self.nodes[c].style.at.is_none())
            .collect();
        if children.is_empty() {
            return;
        }
        let (main_size, mut cross_size) = if style.row { (inner.w, inner.h) } else { (inner.h, inner.w) };
        let mut sizes: Vec<[f32; 2]> = children.iter().map(|&c| self.nodes[c].measured).collect();
        let main_of = |s: &[f32; 2]| if style.row { s[0] } else { s[1] };
        let gaps = style.gap * (children.len() as f32 - 1.0);
        let total: f32 = sizes.iter().map(main_of).sum::<f32>() + gaps;
        let mut free = main_size - total;
        let grow_sum: f32 = children.iter().map(|&c| self.nodes[c].style.grow).sum();
        if free > 0.0 && grow_sum > 0.0 {
            for (i, &c) in children.iter().enumerate() {
                let g = self.nodes[c].style.grow;
                if g > 0.0 {
                    let add = free * g / grow_sum;
                    if style.row { sizes[i][0] += add } else { sizes[i][1] += add }
                }
            }
            free = 0.0;
        } else if free < 0.0 && !style.row {
            // Too tall: what scrolls gives way, the rest keeps its place.
            let scrolling: Vec<usize> = (0..children.len())
                .filter(|&i| self.nodes[children[i]].style.scroll && self.nodes[children[i]].style.h == Len::Auto)
                .collect();
            for i in scrolling {
                let take = (-free).min(sizes[i][1]);
                sizes[i][1] -= take;
                free += take;
            }
        } else if free < 0.0 && style.row {
            // Too wide: wrapping text children give way, re-measured with less width but never
            // below their longest word; one-line text keeps its line. What still doesn't fit
            // starts at the row's start (centred, it would leave the screen on the left).
            let texts: Vec<usize> = (0..children.len())
                .filter(|&i| matches!(&self.nodes[children[i]].kind, Kind::Text(t) if t.wrap))
                .collect();
            if !texts.is_empty() {
                let take = -free / texts.len() as f32;
                for i in texts {
                    let c = children[i];
                    let nw = (sizes[i][0] - take).max(16.0);
                    let m = self.measure(c, [nw, cross_size], font);
                    let w = m[0].min(sizes[i][0]);
                    free += sizes[i][0] - w;
                    sizes[i] = [w, m[1]];
                }
            }
            free = free.max(0.0);
        }
        let mut scrolled = 0.0;
        let mut past_end = 0.0;
        self.nodes[id].scrollbar = None;
        if style.scroll {
            // Content longer than the node scrolls; the offset stays within the content.
            let key = self.scroll_key(id);
            let max = (-free).max(0.0);
            let v = self.scroll.entry(key).or_default();
            *v = v.min(max);
            scrolled = *v;
            past_end = max - scrolled;
            // Rows only: a column holding something taller than its view scrolls freely (a long
            // text would otherwise jump past itself).
            let rows = sizes.iter().all(|s| s[1] <= main_size + 0.01);
            if style.snap_rows && rows && !style.row && style.justify == Justify::Start && scrolled > 0.0 {
                // On to the first row starting at or past the offset.
                let mut start = 0.0;
                for s in &sizes {
                    if start >= scrolled - 0.01 {
                        break;
                    }
                    start += s[1] + style.gap;
                }
                scrolled = start;
            }
            free = free.max(0.0);
            let bar_width = if style.bar_thin { 5.0 } else { Scrollbar::HANDLE[0] };
            let bar_room = bar_width + Scrollbar::ROOM - Scrollbar::HANDLE[0];
            if max > 0.0 && !style.row && cross_size > bar_room * 2.0 {
                let r = self.nodes[id].rect;
                let track = if style.bar_outside {
                    Rect { x: r.x + r.w + Scrollbar::OUTSIDE_GAP, y: r.y, w: bar_width, h: r.h }
                } else {
                    cross_size -= bar_room;
                    Rect { x: inner.x + inner.w - bar_width, y: inner.y, w: bar_width, h: inner.h }
                };
                let offset = if style.justify == Justify::End { max - scrolled } else { scrolled.min(max) };
                self.nodes[id].scrollbar = Some(Scrollbar { track, offset, max });
            }
        }
        // A centred thing's odd leftover pixel goes below or right of it, never split: its offset
        // is rounded down to the UI pixel (`text_unit`) here, not rounded by `snapped` later
        // (which put half a pixel up, and labels a pixel low in kit 2's buttons, whose faces are
        // made for it: 2 px of frame above, 3 below).
        let unit = self.text_unit;
        let down = |v: f32| if unit > 0.0 { (v / unit + 1e-4).floor() * unit } else { v };
        // A button's label taller than the room inside its padding (a small button with the
        // default padding) still centres, sticking out of the padding evenly: clamping its
        // overflow to nothing put the label on the top padding, 4 UI px low in an 11 px button
        // (the label check, 11-04). Other containers keep their overflow at the end.
        let overflow_centres = matches!(self.nodes[id].kind, Kind::Button { .. });
        let free_c = if overflow_centres { free } else { free.max(0.0) };
        let (mut pos, spacing) = match style.justify {
            Justify::Start => (-scrolled, style.gap),
            // Centred, or from the top once it overflows a scrolling node, and scrolled from there
            // (a screen taller than a small window: its root scrolls, `App::open`).
            Justify::Center => (down(free_c / 2.0) - scrolled, style.gap),
            // Overflowing content sticks out at the start, the end edge stays put. Scrolling goes
            // from there.
            Justify::End => (free - past_end, style.gap),
            Justify::Between if children.len() > 1 => (0.0, style.gap + free.max(0.0) / (children.len() - 1) as f32),
            Justify::Between => (down(free.max(0.0) / 2.0), style.gap),
        };
        for (i, &c) in children.iter().enumerate() {
            let s = sizes[i];
            let (cm, mut cc) = if style.row { (s[0], s[1]) } else { (s[1], s[0]) };
            let align = self.nodes[c].style.self_align.unwrap_or(style.align);
            let fixed_cross = if style.row { self.nodes[c].style.h != Len::Auto } else { self.nodes[c].style.w != Len::Auto };
            if align == Align::Stretch && !fixed_cross {
                cc = cross_size;
            }
            let off = match align {
                Align::Start | Align::Stretch => 0.0,
                Align::Center => down((cross_size - cc) / 2.0),
                Align::End => cross_size - cc,
            };
            let r = if style.row {
                Rect { x: inner.x + pos, y: inner.y + off, w: cm, h: cc }
            } else {
                Rect { x: inner.x + off, y: inner.y + pos, w: cc, h: cm }
            };
            // Stretched text must re-wrap to the new width.
            if cc != (if style.row { s[1] } else { s[0] }) {
                self.measure(c, [r.w, r.h], font);
            }
            self.arrange(c, r, font);
            pos += cm + spacing;
        }
    }

    /// Deepest interactive node under the cursor.
    pub fn hit(&self, p: Vec2) -> Option<NodeId> {
        fn walk(ui: &Ui, id: NodeId, p: Vec2, in_button: bool, best: &mut Option<NodeId>) {
            let n = &ui.nodes[id];
            if n.hidden || (!n.rect.contains(p) || n.clip.is_some_and(|c| !c.contains(p))) && id != 0 {
                return;
            }
            let button = matches!(n.kind, Kind::Button { .. });
            let interactive = matches!(
                n.kind,
                Kind::Input { .. }
                    | Kind::Slider(crate::ui::slider::Slider { enabled: true, .. })
                    | Kind::Custom { .. }
                    | Kind::Item { .. }
            ) || n.tooltip.is_some()
                || matches!(&n.kind, Kind::Text(t) if !t.layout.links.is_empty());
            // What a button contains (labels, icons) is part of the button, but for another button.
            if (button || interactive && !in_button) && id != 0 {
                *best = Some(id);
            }
            for &c in &n.children {
                walk(ui, c, p, in_button || button && id != 0, best);
            }
        }
        let mut best = None;
        walk(self, self.modal.unwrap_or(0), p, false, &mut best);
        best
    }

    fn in_modal(&self, node: NodeId) -> bool {
        fn contains(ui: &Ui, root: NodeId, node: NodeId) -> bool {
            root == node
                || ui.nodes[root]
                    .children
                    .iter()
                    .any(|&child| contains(ui, child, node))
        }
        self.modal.is_none_or(|root| contains(self, root, node))
    }
}

/// Logs, once per text and box width, that a no-wrap text was shrunk to fit a box narrower than its words.
fn squeezed(text: &str, scale: f32, width: f32) {
    thread_local! {
        static SAID: std::cell::RefCell<rustc_hash::FxHashSet<String>> = Default::default();
    }
    if text.trim().is_empty() {
        return;
    }
    SAID.with(|s| {
        // per text and box: the same words can be too wide for one box and fit another
        if s.borrow_mut().insert(format!("{text}\u{0}{width:.1}")) {
            log::warn!("ui: \"{text}\" wrapped: {:.0}% of its line fits {width:.1} GUI px", scale * 100.0);
        }
    });
}

//! Built-in screens; a mod replaces one by registering a screen with its name (`named`). The
//! pause, death and settings screens are built from the node descriptors mods send
//! (`ui::desc`), so a replacement can do all they do.

use std::rc::Rc;
use weft_abi::entry_kind as ek;

use crate::app::{Ctx, Request};
use crate::input::{Binding, Input, Key, Trigger};
use crate::settings::Settings;
use crate::ui::lang::Lang;
use crate::ui::text::{self, Arg, Span};
use crate::ui::{Justify, Kind, NodeId, Style, Ui};

pub struct BuildCx<'a> {
    pub lang: &'a Lang,
    pub input: &'a Input,
    pub settings: &'a Settings,
    pub languages: &'a [(String, String)],
    pub in_game: bool,
    pub debug: bool,
    /// Joined someone else's world (their synced settings apply).
    pub remote: bool,
    /// Your own world's name while it runs on during a visit elsewhere (chiacraft).
    pub home: Option<&'a str>,
    pub mods: usize,
    pub client: Option<&'a crate::client::Client>,
    /// The window in GUI pixels.
    pub size: glam::Vec2,
    pub look: &'a crate::ui::look::Look,
    pub assets: &'a crate::assets::Assets,
    /// The renderer drawing now (`core:renderer` may have chosen another for the next start).
    pub renderer: &'a str,
}

impl BuildCx<'_> {
    pub fn t(&self, key: &str, args: &[Arg]) -> Vec<Span> {
        let mut out = Vec::new();
        let cx = text::Ctx::new(self.lang, Some(self.input));
        text::format(self.lang.get(key), args, &cx, &mut out);
        out
    }

    /// A template that is not a translation key (a pack's description), formatted the same way.
    pub fn rich(&self, template: &str) -> Vec<Span> {
        text::rich(template, self.lang, Some(self.input))
    }
}

pub trait Screen: std::any::Any {
    fn name(&self) -> &str;
    fn build(&mut self, ui: &mut Ui, cx: &BuildCx);
    /// Draw the screen below this one too; input still goes only to the top screen.
    fn overlays(&self) -> bool {
        false
    }
    /// Single player stops the server tick while this is open.
    fn pauses(&self) -> bool {
        false
    }
    /// Keys go to this screen; `true` means it handled them.
    fn key(&mut self, _key: Key, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Keys let go of, while it gets keys first.
    fn key_up(&mut self, _key: Key, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Before the mouse goes to the nodes, each frame on top, cursor in GUI pixels: `true` takes
    /// it this frame (dragging what the nodes alone cannot).
    fn pointer(&mut self, _cursor: glam::Vec2, _ui: &mut Ui, _ctx: &mut Ctx, _hud: &mut crate::hud::Hud) -> bool {
        false
    }
    /// Shows the open server menu: its slots take clicks, closing the screen closes the menu.
    fn shows_menu(&self) -> bool {
        false
    }
    /// The chat line: Enter sends its `chat` input, the HUD leaves the messages to it.
    fn shows_chat(&self) -> bool {
        false
    }
    /// Gets the keys before Escape and the other global keys.
    fn keys_first(&self) -> bool {
        false
    }
    fn escape_closes(&self) -> bool {
        true
    }
    /// Validates or applies edits before closing the top screen. False keeps it open.
    fn close_action(&self) -> Option<fn(&mut Ctx) -> bool> {
        None
    }
    fn closes_on_respawn(&self) -> bool {
        false
    }
    /// One of the game's own windows (`abi::comp::menu::GAME_WINDOW`): opening one replaces the
    /// one already up, with what stands on it (chiacraft).
    fn game_window(&self) -> bool {
        false
    }
    /// Lists the installed languages (read when it opens).
    fn needs_languages(&self) -> bool {
        false
    }
}

/// A screen by name (`core:` may be left out): a mod's of that name, else the engine's.
/// Engine screens open each other through this too, so a mod's replacement is used everywhere.
pub fn named(name: &str) -> Option<Box<dyn Screen>> {
    let name = if name.contains(':') { name.to_string() } else { format!("core:{name}") };
    // A menu's screen opens on the client alone too, with nothing to sync.
    if let Some(&m) = crate::content::try_content().and_then(|c| {
        c.game
            .catalog
            .ids(ek::MENU)
            .get(&name)
            .filter(|&&m| c.game.menus[m as usize].screen.is_some())
    }) {
        return Some(Box::new(ModScreen(m)));
    }
    Some(match name.as_str() {
        "core:title" => Box::new(Title),
        "core:loading" => Box::new(Loading),
        "core:pause" => Box::new(Pause),
        "core:settings" | "core:video" | "core:accessibility" | "core:chat_settings" | "core:sound" => {
            Box::new(ConfigScreen { shown: Shown::Page(name) })
        }
        "core:language" => Box::new(LanguageScreen),
        "core:controls" => Box::new(Controls::default()),
        crate::controller::SCREEN => Box::new(crate::controller_screen::ControllerScreen::default()),
        "core:mod_settings" => Box::new(ModSettings),
        "core:worlds" => Box::new(crate::saves::WorldSelect::default()),
        "core:create_world" => Box::new(crate::saves::CreateWorld::new()),
        "core:chat" => Box::new(crate::game_screens::Chat::new("", None)),
        "core:death" => Box::new(crate::game_screens::Death),
        "core:multiplayer" => Box::new(crate::net::screens::Multiplayer::default()),
        "core:resource_packs" => Box::new(crate::packs::ResourcePacks::default()),
        "core:shader_packs" => Box::new(crate::packs::ShaderPacks),
        "core:world_rules" => Box::new(ConfigScreen { shown: Shown::World }),
        "core:hud_editor" => Box::new(crate::hud_editor::HudEditor::default()),
        "core:touch_buttons" => Box::new(crate::touch::TouchButtons::default()),
        "core:debug_options" => Box::new(crate::hud_editor::DebugOptions),
        "core:tags" => Box::new(crate::game_screens::TagList::default()),
        "core:mods" => Box::new(crate::mods_screen::ModsScreen::default()),
        "core:disabled_mods" => Box::new(crate::mods_screen::DisabledMods),
        "core:editor" => Box::new(crate::editor::Editor::default()),
        "core:profile" => Box::new(Profile::default()),
        "core:account" => Box::new(crate::account_screen::Account::default()),
        "core:finder" => Box::new(crate::chiacraft::worlds::finder_screen::FinderScreen),
        "core:achievements" => Box::new(crate::chiacraft::achievements_screen::Achievements),
        "core:admission" => Box::new(crate::chiacraft::worlds::admission_screen::Admission),
        _ => return None,
    })
}

/// Every screen `named` opens by name: the engine's own (a mod's of the same name replaces it).
pub const ENGINE_SCREENS: &[&str] = &[
    "core:title",
    "core:loading",
    "core:pause",
    "core:settings",
    "core:video",
    "core:accessibility",
    "core:chat_settings",
    "core:sound",
    "core:language",
    "core:controls",
    crate::controller::SCREEN,
    "core:mod_settings",
    "core:worlds",
    "core:create_world",
    "core:chat",
    "core:death",
    "core:multiplayer",
    "core:resource_packs",
    "core:shader_packs",
    "core:world_rules",
    "core:hud_editor",
    "core:touch_buttons",
    "core:debug_options",
    "core:tags",
    "core:mods",
    "core:disabled_mods",
    "core:editor",
    "core:profile",
    "core:account",
    "core:finder",
    "core:achievements",
    "core:admission",
];

/// Every screen a name opens: the engine's and every mod menu with a screen, sorted. The text-fit
/// sweep must open each (`ui::audit`: a screen it never laid out fails the run).
pub fn all_names() -> Vec<String> {
    let mut out: Vec<String> = ENGINE_SCREENS.iter().map(|s| s.to_string()).collect();
    if let Some(c) = crate::content::try_content() {
        for (name, &m) in c.game.catalog.ids(ek::MENU).iter() {
            if c.game.menus[m as usize].screen.is_some() {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// An engine screen; they always exist.
pub fn engine(name: &str) -> Box<dyn Screen> {
    named(name).unwrap_or_else(|| panic!("no screen {name}"))
}

/// Opens a screen by name (a mod's replacement if any).
fn open(c: &mut Ctx, name: &str) {
    c.requests.push(Request::Screen(name.to_string()));
}

/// What mods add to place `area` of `screen` (`Registry::screen_part`).
pub fn parts(ui: &mut Ui, cx: &BuildCx, screen: &str, area: &str) {
    ui.container(Style::default().gap(4.0).stretch(), |ui| {
        crate::client::modui::parts(ui, cx.lang, Some(cx.input), cx.client, screen, area);
    });
}

/// A menu screen's mods' parts, their plain buttons labelled like the screen's own (style 1: the
/// title's labels at 2x on every menu button, the pause menu's Advancements too; chiacraft 11-24).
pub fn menu_parts(ui: &mut Ui, cx: &BuildCx, screen: &str, area: &str) {
    let from = ui.nodes.len();
    parts(ui, cx, screen, area);
    let class = button_text(cx);
    if class == "button" {
        return;
    }
    for b in from..ui.nodes.len() {
        if !matches!(&ui.nodes[b].kind, Kind::Button { class, .. } if class == "button") {
            continue;
        }
        for t in ui.nodes[b].children.clone() {
            let plain = matches!(&ui.nodes[t].kind, Kind::Text(n) if n.class == "default" || n.class == "button");
            if plain {
                if let Kind::Text(n) = &mut ui.nodes[t].kind {
                    n.class = class.to_string();
                }
                big_label(ui, t, class);
            }
        }
    }
}

/// A mod's name as players see it: `mod.<id>.name` from the language files, else its id.
pub fn mod_name(lang: &Lang, id: &str) -> Vec<text::Span> {
    text::Name::Mod(id.to_string()).spans(lang, None)
}

// ---------------------------------------------------------------- profile

/// The player's name, appearance and model visibility.
#[derive(Default)]
pub struct Profile;

impl Screen for Profile {
    fn name(&self) -> &str {
        "core:profile"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        // Style 1: the menu window holds it all (no inner frame), labels at 2x like the buttons,
        // a label 2 over its field and 8 to the next group, fields 22 tall (`UI Style Guide.md`).
        let framed = cx.look.texture("menu_panel", "").is_some();
        let (pair, group, field_h) = if framed { (2.0, 8.0, 22.0) } else { (5.0, 5.0, 20.0) };
        window(ui, cx, "profile.title", 6.0, |ui| {
            let mut outer = Style::default()
                .gap(8.0)
                .w(340.0_f32.min(cx.size.x - 24.0))
                .stretch();
            outer.max_h = (cx.size.y - 64.0).max(100.0);
            // In the window, under its heading: the screen less the window's margins, rails and
            // heading.
            let outer = if framed {
                let mut o = outer
                    .w((380.0 + crate::ui::Scrollbar::ROOM).min(cx.size.x - 64.0))
                    .min_h(60.0);
                o.max_h = (cx.size.y - 104.0).max(100.0);
                o
            } else {
                outer.pad(8.0)
            };
            ui.with(Kind::Container { class: (!framed).then(|| "panel".to_string()) }, outer, |ui| {
                ui.container(
                    Style::default()
                        .gap(group)
                        .stretch()
                        .scroll()
                        .snap_rows(framed),
                    |ui| {
                        ui.container(Style::row().gap(12.0).stretch(), |ui| {
                            ui.add(Kind::Custom { tag: crate::client::modui::TAG_ENTITY, data: 0 }, Style::default().size(94.0, 120.0));
                            ui.container(Style::default().grow().gap(pair).stretch(), |ui| {
                                let t = label(ui, cx, "profile.name", &[], "default");
                                field_label(ui, cx, t);
                                let input = ui.add(
                                    Kind::Input {
                                        value: crate::settings::name(),
                                        caret: crate::settings::name().chars().count(),
                                        max: 16,
                                        on_change: Some(Rc::new(|_: &mut Ctx, v: &str| crate::settings::set_text("name", v))),
                                        area: None,
                                    },
                                    Style::default().h(field_h).stretch(),
                                );
                                ui.set_id(input, "profile_name");
                                if framed {
                                    // To the next group: 8 in all, two pair gaps and this.
                                    ui.container(Style::default().h(group - 2.0 * pair), |_| {});
                                }
                                let dir = cx.settings.run_dir.join("skins");
                                let b = icon_button(ui, cx, "button", "icon_folder", "profile.change_skin", &[], 120.0, move |_| {
                                    crate::packs::open_folder(&dir);
                                });
                                ui.set_id(b, "change_skin");
                                ui.nodes[b].tooltip = Some(cx.t("profile.skin_hint", &[]));
                                if framed {
                                    // To the next group: 8 in all, two pair gaps and this.
                                    ui.container(Style::default().h(group - 2.0 * pair), |_| {});
                                }
                                let t = label(ui, cx, "config.core.skin_model", &[], "default");
                                field_label(ui, cx, t);
                                ui.container(Style::row().gap(if framed { 4.0 } else { 0.0 }).stretch(), |ui| {
                                    for (slim, key) in [(false, "classic"), (true, "slim")] {
                                        let b = button(ui, cx, &format!("config.core.skin_model.{key}"), &[], 0.0, move |_| {
                                            crate::settings::set("skin_model", slim as u32 as f64);
                                        });
                                        ui.nodes[b].style.grow = 1.0;
                                        ui.nodes[b].style.w = crate::ui::Len::Px(0.0);
                                        if let Kind::Button { selected_bind, .. } = &mut ui.nodes[b].kind {
                                            *selected_bind = Some(Box::new(move |_| crate::settings::slim_skin() == slim));
                                        }
                                        ui.nodes[b].tooltip = Some(cx.t("config.core.skin_model.tooltip", &[]));
                                        ui.set_id(b, &format!("skin_{key}"));
                                    }
                                });
                            });
                        });
                        let t = label(ui, cx, "profile.visibility", &[], "default");
                        field_label(ui, cx, t);
                        for (name, key) in [("first_person_model", "profile.first_person"), ("show_avatars", "profile.other_models")] {
                            let id = crate::config::by_name(&format!("core:{name}")).unwrap();
                            let b = ui.button(
                                "",
                                Style::row().min_h(20.0).gap(8.0),
                                Rc::new(move |_| {
                                    crate::config::set(id, 1.0 - crate::config::get(id));
                                }),
                                |ui| {
                                    let label = label(ui, cx, key, &[], "default");
                                    field_label(ui, cx, label);
                                    ui.nodes[label].style.grow = 1.0;
                                    ui.nodes[label].style.w = crate::ui::Len::Px(0.0);
                                    ui.panel("button", Style::default().size(17.0, 17.0).center(), |ui| {
                                        ui.text_bound(
                                            "default",
                                            Box::new(move |_| {
                                                let led = text::Msg::template(if crate::config::get(id) != 0.0 {
                                                    "{img:core:led_on 7x7}"
                                                } else {
                                                    "{img:core:led_off 7x7}"
                                                });
                                                (led.key, led.args)
                                            }),
                                        );
                                    });
                                },
                            );
                            ui.set_id(b, name);
                            crate::mods_screen::separator(ui);
                        }
                        config_rows(ui, cx, "core:profile", &["core:skin_model", "core:first_person_model", "core:show_avatars"]);
                        // The key worlds know the player by, from the account's 24 words (chiacraft):
                        // shown and copied here, the account and its words below.
                        let key = crate::net::p2p::player_key(&cx.settings.run_dir);
                        let t = label(ui, cx, "profile.key", &[], "default");
                        field_label(ui, cx, t);
                        ui.text(text::plain(if key.is_empty() { "-" } else { &key }), "dim");
                        // Style 1: the three account buttons as two even rows across the window
                        // (a ragged stack of 120 and 160 wide ones before).
                        let row = if framed { Style::row().gap(6.0).stretch() } else { Style::default().gap(group) };
                        let even = |ui: &mut Ui, b: NodeId| {
                            if framed {
                                ui.nodes[b].style.grow = 1.0;
                                ui.nodes[b].style.w = crate::ui::Len::Px(0.0);
                            }
                        };
                        ui.container(row, |ui| {
                            let b = button(ui, cx, "profile.copy", &[], 120.0, move |_| {
                                crate::clipboard::set(&key);
                            });
                            even(ui, b);
                            let b =
                                button(ui, cx, "profile.account", &[], 160.0, |c| c.requests.push(Request::Screen("core:account".into())));
                            even(ui, b);
                        });
                        if chiacraft_account::current().is_some_and(|s| s.needs_backup()) {
                            label(ui, cx, "profile.account_backup", &[], "dim");
                        }
                        // What worlds signed for this account (chiacraft, phase 4).
                        let n = crate::chiacraft::achievements::load().credentials.len();
                        let id = button(ui, cx, "profile.achievements", &[Arg::Int(n as i64)], 160.0, |c| {
                            c.requests.push(Request::Screen("core:achievements".into()))
                        });
                        if framed {
                            ui.nodes[id].style = ui.nodes[id].style.self_align(crate::ui::Align::Stretch);
                        }
                        ui.set_id(id, "achievements");
                    },
                );
                if framed {
                    // Done under it all, centred like every menu window's (a group below).
                    ui.container(Style::default().h(0.0), |_| {});
                    ui.container(Style::row().justify(Justify::Center).stretch(), |ui| {
                        back_button(ui, cx, "menu.done", &[], 200.0, |c| c.requests.push(Request::Close));
                    });
                } else {
                    ui.container(Style::row().justify(Justify::End), |ui| {
                        back_button(ui, cx, "menu.done", &[], 80.0, |c| c.requests.push(Request::Close));
                    });
                }
            });
        });
    }
}

/// A menu's screen opened on the client (`Client::menu_open`), by its menu.
pub struct ModScreen(u32);

impl ModScreen {
    fn def(&self) -> &'static crate::registry::MenuDef {
        &crate::content::content().game.menus[self.0 as usize]
    }
    fn has(&self, flag: u32) -> bool {
        self.def().flags & flag != 0
    }
}

impl Screen for ModScreen {
    fn name(&self) -> &str {
        &self.def().name
    }

    fn pauses(&self) -> bool {
        self.has(crate::tag_bits::screen::PAUSES)
    }

    fn escape_closes(&self) -> bool {
        !self.has(crate::tag_bits::screen::KEEP_ON_ESCAPE)
    }

    fn closes_on_respawn(&self) -> bool {
        self.has(crate::tag_bits::screen::CLOSES_ON_RESPAWN)
    }

    fn game_window(&self) -> bool {
        self.has(crate::tag_bits::screen::GAME_WINDOW)
    }

    fn shows_chat(&self) -> bool {
        self.has(crate::tag_bits::screen::SHOWS_CHAT)
    }

    fn keys_first(&self) -> bool {
        self.has(crate::tag_bits::screen::KEYS_FIRST) || self.def().on_key.is_some()
    }

    fn key(&mut self, key: Key, ctx: &mut Ctx) -> bool {
        if let Some((by, cb)) = self.def().on_key {
            ctx.requests.push(Request::ModKey(by, cb, key.id()));
        }
        false
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let bg = if cx.in_game { "overlay" } else { "background" };
        ui.root_style(Style::default().stretch());
        ui.panel(bg, Style::default().grow().center(), |ui| {
            if let Some((by, cb)) = self.def().screen {
                crate::client::modui::build(ui, cx.lang, Some(cx.input), by, cb, cx.client);
            }
        });
    }
}

// ---------------------------------------------------------------- helpers

pub fn label(ui: &mut Ui, cx: &BuildCx, key: &str, args: &[Arg], class: &str) -> NodeId {
    ui.text(cx.t(key, args), class)
}

/// A button whose text `text` says each frame (a choice going round).
pub fn bound_button(
    ui: &mut Ui,
    cx: &BuildCx,
    width: f32,
    text: impl Fn() -> (String, Vec<Arg>) + 'static,
    action: impl Fn(&mut Ctx) + 'static,
) -> NodeId {
    let class = button_text(cx);
    ui.button("button", Style::default().min_w(width).min_h(20.0).pad_xy(6.0, 4.0), Rc::new(action), |ui| {
        let t = ui.text_bound(class, Box::new(move |_: &Ctx| text()));
        big_label(ui, t, class);
    })
}

/// The text class of a menu button's label: style 1's outlined one (`color.menu_button*`, the
/// title's) when the look has it.
fn button_text(cx: &BuildCx) -> &'static str {
    if cx.look.has_text("menu_button") { "menu_button" } else { "button" }
}

/// A button label at twice the font where the button has room (style 1, Planner 11-24: the title's
/// labels on every menu button), else at the font's own size (a narrow button keeps its width).
fn big_label(ui: &mut Ui, t: NodeId, class: &str) {
    if let Some(t) = ui.text_mut(t) {
        t.wrap = false;
        t.center = true;
        if class == "menu_button" {
            t.fit = 2.0;
        }
    }
    ui.nodes[t].style = ui.nodes[t].style.self_align(crate::ui::Align::Stretch);
}

pub fn button(ui: &mut Ui, cx: &BuildCx, key: &str, args: &[Arg], width: f32, action: impl Fn(&mut Ctx) + 'static) -> NodeId {
    let spans = cx.t(key, args);
    let class = button_text(cx);
    ui.button("button", Style::default().min_w(width).min_h(20.0).pad_xy(6.0, 4.0), Rc::new(action), |ui| {
        let t = ui.text(spans, class);
        big_label(ui, t, class);
    })
}

/// A Back, Done or Cancel button that replaces the automatic close icon.
pub fn back_button(ui: &mut Ui, cx: &BuildCx, key: &str, args: &[Arg], width: f32, action: impl Fn(&mut Ctx) + 'static) -> NodeId {
    ui.has_close = true;
    button(ui, cx, key, args, width, action)
}

/// The X that closes a screen as Escape does, its picture `side` GUI pixels.
pub fn close_button(ui: &mut Ui, side: f32) {
    close_button_with(ui, side, |c| c.requests.push(Request::Close));
}

pub(crate) fn close_button_with(ui: &mut Ui, side: f32, action: impl Fn(&mut Ctx) + 'static) {
    ui.has_close = true;
    let style = Style::default()
        .size(side + 2.0, side + 2.0)
        .pad(1.0)
        .center();
    let b = ui.button("button", style, Rc::new(action), |ui| {
        ui.add(Kind::Image { texture: "core:gui/close".into(), color: 0xFFFFFFFF }, Style::default().size(side, side));
    });
    ui.set_id(b, "screen_close");
}

/// A menu button with an icon (class `icon`, 9x9 like a glyph and its shadow) at its left edge;
/// the label stays in the middle, so labels line up whatever the icons.
#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    cx: &BuildCx,
    class: &str,
    icon: &str,
    key: &str,
    args: &[Arg],
    width: f32,
    action: impl Fn(&mut Ctx) + 'static,
) -> NodeId {
    let spans = cx.t(key, args);
    let icon = cx.look.texture(icon, "");
    ui.button(class, Style::default().min_w(width).min_h(20.0).pad_xy(6.0, 4.0), Rc::new(action), |ui| {
        if let Some(texture) = icon {
            // Halfway down the button, whatever height its label makes it.
            ui.add(
                Kind::Image { texture, color: 0xFFFFFFFF },
                Style::default()
                    .w(9.0)
                    .h(9.0)
                    .at_from([0.0, 0.5], -1.0, 0.0, [0.0, 0.5]),
            );
        }
        // A plain button's label as every menu button's (style 1: 2x where it fits, Planner 11-24).
        let label = if class == "button" { button_text(cx) } else { "button" };
        let t = ui.text(spans, label);
        if label == "button" {
            if let Some(t) = ui.text_mut(t) {
                t.wrap = false;
            }
        } else {
            big_label(ui, t, label);
        }
    })
}

/// The title menu's buttons (chiacraft, style 1, 11-24): this tall, their labels at twice the font
/// (the mock's: 26 GUI pixels with 7 between, `reports/UI craft.md`).
const TITLE_BUTTON: f32 = 26.0;

/// A GUI texture's size in GUI pixels: its `.gui`'s `size` when it has one (the title's icons are
/// drawn at twice their pixels, one icon pixel a font pixel of the 2x labels), else one of its
/// pixels a UI pixel (half a GUI pixel), the one pixel grid of the font and the frames.
fn texture_gui_size(cx: &BuildCx, texture: &str) -> Option<[f32; 2]> {
    let declared = cx.assets.read(texture, "textures", "gui").and_then(|b| {
        let src = String::from_utf8_lossy(&b).into_owned();
        let n: Vec<f32> = crate::kv::get(&src, "size")?
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        (n.len() == 2).then(|| [n[0], n[1]])
    });
    declared.or_else(|| {
        cx.assets
            .read(texture, "textures", "png")
            .and_then(|b| crate::assets::decode_png(&b))
            .map(|i| [i.width as f32 / 2.0, i.height as f32 / 2.0])
    })
}

/// A title menu button: `TITLE_BUTTON` tall, the icon (if the look has it) at its own pixels at
/// the left edge, the label at twice the font in the middle of the room right of the icon (as in
/// style 1's mock: a long label clears the icon).
#[allow(clippy::too_many_arguments)]
fn title_button(
    ui: &mut Ui,
    cx: &BuildCx,
    class: &str,
    icon: &str,
    key: &str,
    args: &[Arg],
    width: f32,
    action: impl Fn(&mut Ctx) + 'static,
) -> NodeId {
    let spans = cx.t(key, args);
    let icon = cx.look.texture(icon, "").map(|t| {
        let size = texture_gui_size(cx, &t).unwrap_or([9.0, 9.0]);
        (t, size)
    });
    let mut style = Style::default()
        .min_w(width)
        .min_h(TITLE_BUTTON)
        .pad_xy(6.0, 4.0);
    if let Some((_, size)) = &icon {
        style.pad[0] = style_left(*size);
    }
    ui.button(class, style, Rc::new(action), |ui| {
        if let Some((texture, size)) = icon {
            ui.add(
                Kind::Image { texture, color: 0xFFFFFFFF },
                Style::default()
                    .w(size[0])
                    .h(size[1])
                    .at_from([0.0, 0.5], 6.0 - style_left(size), 0.0, [0.0, 0.5]),
            );
        }
        // Its own text class: style 1's labels are outlined and shadowed (`color.menu_button*`).
        let t = ui.text(spans, "menu_button");
        if let Some(t) = ui.text_mut(t) {
            t.wrap = false;
            t.scale = 2.0;
        }
    })
}

/// A title button's left padding with an icon `size` wide: the icon 6 GUI pixels in, the label's
/// room 4 past it (`at` counts from the padding, so the icon goes back by it). With the 16 GUI
/// icons that leaves 112 for the label, Russian's longest (Одиночная игра) 109.
fn style_left(size: [f32; 2]) -> f32 {
    6.0 + size[0] + 4.0
}

/// The title's small square buttons (profile, editor): `TITLE_SQUARE` a side, one picture at
/// `size` GUI pixels in the middle.
const TITLE_SQUARE: f32 = 24.0;

fn title_square(ui: &mut Ui, picture: Option<String>, size: [f32; 2], action: impl Fn(&mut Ctx) + 'static) -> NodeId {
    ui.button("button_secondary", Style::default().w(TITLE_SQUARE).h(TITLE_SQUARE), Rc::new(action), |ui| {
        if let Some(texture) = picture {
            ui.add(
                Kind::Image { texture, color: 0xFFFFFFFF },
                Style::default()
                    .w(size[0])
                    .h(size[1])
                    .at_from([0.5, 0.5], 0.0, 0.0, [0.5, 0.5]),
            );
        }
    })
}

/// The face (8x8, hat layer over it) of the player's own skin, else of the player kind's: a GUI
/// texture name `UiRenderer::texture` makes from the file.
pub fn face_texture(cx: &BuildCx) -> String {
    format!("{}{}", crate::ui::render::FACE, cx.settings.run_dir.join("skins").join("skin.png").display())
}

/// A screen's title: large, on one line.
pub fn title(ui: &mut Ui, cx: &BuildCx, key: &str) {
    let t = label(ui, cx, key, &[], "title");
    if let Some(t) = ui.text_mut(t) {
        t.scale = 2.0;
        t.wrap = false;
    }
}

/// Full-screen dimmed column with a title, used by most menus.
pub fn frame(ui: &mut Ui, cx: &BuildCx, key: &str, f: impl FnOnce(&mut Ui)) {
    // Style 1 (batch 3, Planner 11-24): every menu still built on Weft's frame gets the menu window,
    // its own frames inside it sunken wells (`fit_into_window`).
    if framed_menu(cx) {
        window(ui, cx, key, 6.0, f);
        return;
    }
    let bg = if cx.in_game { "overlay" } else { "background" };
    ui.root_style(Style::default().stretch());
    ui.panel(bg, Style::default().grow().center().pad(12.0).gap(10.0), |ui| {
        // Over the title's picture the title sits on a plate (thin type on the sky and trees was
        // hard to read, Tester's audit, 11-04); in a world the overlay dims what is behind it.
        let plate =
            if cx.in_game { None } else { Some(ui.open(Kind::Container { class: Some("tooltip".into()) }, Style::default().pad(4.0))) };
        title(ui, cx, key);
        if plate.is_some() {
            ui.close();
        }
        f(ui);
    });
}

/// The inside of a style 1 menu window, GUI pixels from the panel's box (`UI Style Guide.md`,
/// "Spacing", chiacraft 11-24): its rail is 10 thick, then 10 to the content at the sides and the
/// bottom; at the top 8 to the heading's line, whose 3x glyphs start a little below it.
const WINDOW_PAD: [f32; 4] = [20.0, 18.0, 20.0, 20.0];

/// A menu window in style 1 (chiacraft, Planner 11-24): the title's framed panel (`menu_panel`,
/// corner plates, nearly opaque) centred on the screen, its heading inside at 3x in the title
/// colour (2x or 1x where that is too wide), then what `f` adds, `gap` apart, with even margins
/// (`WINDOW_PAD`). Its one-line fields write at 2x. No taller than the screen: a scrolling list in
/// it gives way. Without `menu_panel` in the look, Weft's `frame`. Returns whether it drew the
/// panel (the caller's own inner panels then go).
pub fn window(ui: &mut Ui, cx: &BuildCx, key: &str, gap: f32, f: impl FnOnce(&mut Ui)) -> bool {
    if cx.look.texture("menu_panel", "").is_none() {
        frame(ui, cx, key, f);
        return false;
    }
    ui.input_scale = 2.0;
    let bg = if cx.in_game { "overlay" } else { "background" };
    ui.root_style(Style::default().stretch());
    ui.panel(bg, Style::default().grow().center().pad(12.0), |ui| {
        let mut style = Style::default().center().gap(gap);
        style.pad = WINDOW_PAD;
        style.max_h = (cx.size.y - 24.0).max(80.0);
        let panel = ui.panel("menu_panel", style, |ui| {
            let t = label(ui, cx, key, &[], "title");
            if let Some(text) = ui.text_mut(t) {
                text.wrap = false;
                text.center = true;
                text.fit = 3.0;
            }
            ui.nodes[t].style = ui.nodes[t].style.self_align(crate::ui::Align::Stretch);
            f(ui);
        });
        fit_into_window(ui, cx, panel);
    });
    true
}

/// What a screen built for Weft's frame becomes inside style 1's window (batch 3, Planner 11-24):
/// its own frames (`panel`) sunken `well`s, so no frame sits in a frame; its one-line fields at
/// least 22 tall for their 2x text; a list that filled the frame's room (`h(0).grow()`) as tall
/// as it holds and stopping at whole rows (`window_list`).
fn fit_into_window(ui: &mut Ui, cx: &BuildCx, panel: NodeId) {
    let well = cx.look.texture("well", "").is_some();
    let mut stack: Vec<NodeId> = ui.nodes[panel].children.clone();
    while let Some(id) = stack.pop() {
        stack.extend(ui.nodes[id].children.iter().copied());
        let node = &mut ui.nodes[id];
        match &mut node.kind {
            Kind::Container { class: Some(class) } if well && class == "panel" => *class = "well".into(),
            Kind::Input { area: None, .. } => {
                if let crate::ui::Len::Px(h) = node.style.h
                    && h < 22.0
                {
                    node.style.h = crate::ui::Len::Px(22.0);
                }
            }
            _ => {}
        }
        if node.style.scroll && node.style.h == crate::ui::Len::Px(0.0) && node.style.grow > 0.0 {
            node.style = window_list(node.style, true);
        }
    }
}

/// A label over a field or a slider in a menu: at 2x in style 1, the size of the buttons round it
/// (the type scale in `UI Style Guide.md`: no 1x label beside 2x buttons, Planner 11-24), else as
/// it was. Left-aligned, across its column.
pub fn field_label(ui: &mut Ui, cx: &BuildCx, t: NodeId) {
    if !cx.look.has_text("menu_button") {
        return;
    }
    if let Some(text) = ui.text_mut(t) {
        text.wrap = false;
        text.fit = 2.0;
    }
    ui.nodes[t].style = ui.nodes[t].style.self_align(crate::ui::Align::Stretch);
}

/// A list that fills the room left in Weft's `frame` (`h(0).grow()`), in a style 1 window instead
/// as tall as what it holds: the window has no height to share out, and a scrolling list in it
/// gives way when the window would pass the screen (as Settings' list).
pub fn window_list(mut style: Style, framed: bool) -> Style {
    if framed {
        style.h = crate::ui::Len::Auto;
        style.grow = 0.0;
        style.snap_rows = style.scroll;
    }
    style
}

/// Whether menus draw style 1's window (`menu_panel` in the look).
pub fn framed_menu(cx: &BuildCx) -> bool {
    cx.look.texture("menu_panel", "").is_some()
}

/// A section's heading in a menu (a list's name, a field's label): 2x in style 1 like the buttons
/// round it (`field_label`), else as it was.
pub fn heading(ui: &mut Ui, cx: &BuildCx, key: &str) -> NodeId {
    let t = label(ui, cx, key, &[], "default");
    field_label(ui, cx, t);
    t
}

/// A group's room in a style 1 window: the window's own gap plus this makes 12 between groups
/// (Done under a list), against 6 inside one (`UI Style Guide.md`, "Spacing"). Nothing in Weft's.
pub fn group_gap(ui: &mut Ui, cx: &BuildCx) {
    if cx.look.texture("menu_panel", "").is_some() {
        ui.container(Style::default().h(0.0), |_| {});
    }
}

/// A heading line inside a style 1 window (the language now in use, a list's name): 2x like the
/// labels, centred, one line.
pub fn line_2x(ui: &mut Ui, cx: &BuildCx, t: NodeId) {
    field_label(ui, cx, t);
    if cx.look.has_text("menu_button")
        && let Some(text) = ui.text_mut(t)
    {
        text.center = true;
    }
}

// ---------------------------------------------------------------- title

pub struct Title;

impl Screen for Title {
    fn name(&self) -> &str {
        "core:title"
    }

    /// The menu in a framed `menu_panel` on the left, the logo at its top and the buttons right under
    /// it, centred down the window (chiacraft, 11-23: Ronald's style 1, not a bar to the bottom);
    /// the rest of the window for whatever packs and mods show there (`menu.news`, the `side` place).
    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        ui.root_style(Style::default().stretch());
        // chiacraft (android-hud-fit): tighter on a phone, where the bottom row ran off the screen.
        let tight = short(cx);
        // The logo narrower too: with "Write Down Your Words" six buttons and the footer stand
        // in the 270 GUI pixels a phone has.
        let (outer, rail, gap, logo_w) = if tight { (4.0, 10.0, 4.0, 112.0) } else { (16.0, 20.0, 7.0, 156.0) };
        ui.panel("background", Style::row().grow().stretch(), |ui| {
            ui.container(
                Style::default()
                    .pad(outer)
                    .justify(Justify::Center)
                    .stretch(),
                |ui| {
                    // The title's own heavier frame (`menu_panel`) when the look has one, else the windows' `panel`.
                    let frame = if cx.look.texture("menu_panel", "").is_some() { "menu_panel" } else { "panel" };
                    // Style 1's proportions (11-24, `reports/UI craft.md`): 188 wide and about 260
                    // tall, the logo near the top frame, the buttons 77% of the width.
                    // The rail is 10 thick: 10 more above the logo and below the last row (it
                    // touched the top frame, Planner 11-24); 12 at the sides with the column's 6.
                    let mut style = Style::default().w(188.0).gap(gap);
                    style.pad = [16.0, rail, 16.0, rail];
                    ui.panel(frame, style, |ui| {
                        // The `logo` texture across the bar: whole multiples of its pixels while it fits.
                        if let Some(logo) = cx.look.texture("logo", "") {
                            let size = cx
                                .assets
                                .read(&logo, "textures", "png")
                                .and_then(|b| crate::assets::decode_png(&b))
                                .map_or([1.0, 1.0], |i| [i.width as f32, i.height as f32]);
                            let k = if size[0] <= logo_w { (logo_w / size[0]).floor() } else { logo_w / size[0] };
                            ui.add(
                                Kind::Image { texture: logo, color: 0xFFFFFFFF },
                                Style::default()
                                    .w(size[0] * k)
                                    .h(size[1] * k)
                                    .self_align(crate::ui::Align::Center),
                            );
                        }
                        // The buttons in a narrower column than the logo, its width fixed: the
                        // version line under them wraps instead of widening every button past the
                        // rail (Planner 11-24, after the version text grew).
                        let mut column = Style::default().gap(gap).stretch().w(156.0);
                        column.pad = [6.0, 0.0, 6.0, 0.0];
                        ui.container(column, |ui| {
                            // Style 1's own button classes, cut at the buttons' height so their bands never
                            // stretch (`menu_main`, `menu_item`), when the look has them.
                            let (main, item) = if cx.look.texture("menu_item", "").is_some() {
                                ("menu_main", "menu_item")
                            } else {
                                ("button", "button_secondary")
                            };
                            // The first way in is the main button, the rest `button_secondary` (the engine's own
                            // is a copy of its button; base's is the dark one). Style 1 (11-24): every button
                            // the panel's width, `TITLE_BUTTON` tall, labels at twice the font, icons at their
                            // own pixels; the profile and the editor are small squares at the bottom.
                            title_button(ui, cx, main, "menu_singleplayer", "menu.singleplayer", &[], 144.0, |c| open(c, "core:worlds"));
                            title_button(ui, cx, item, "menu_multiplayer", "menu.multiplayer", &[], 144.0, |c| open(c, "core:multiplayer"));
                            // After the first play session, until the words are written down (chiacraft).
                            if chiacraft_account::current().is_some_and(|s| s.wants_backup()) {
                                button(ui, cx, "menu.write_words", &[], 144.0, |c| open(c, "core:account"));
                            }
                            title_button(ui, cx, item, "menu_mods", "menu.mods", &[Arg::Int(cx.mods as i64)], 144.0, |c| {
                                open(c, "core:mods")
                            });
                            title_button(ui, cx, item, "menu_settings", "menu.settings", &[], 144.0, |c| open(c, "core:settings"));
                            parts(ui, cx, "core:title", "buttons");
                            // Quit: the secondary's look (no red Quit), with its door.
                            let quit = if item == "button_secondary" { "button_quit" } else { item };
                            title_button(ui, cx, quit, "menu_quit", "menu.quit", &[], 144.0, |c| c.requests.push(Request::Quit));
                            // The bottom row: the version, then the profile (the face of the player's
                            // skin) and the editor as small squares.
                            ui.container(
                                Style::row()
                                    .gap(4.0)
                                    .stretch()
                                    .align(crate::ui::Align::Center),
                                |ui| {
                                    let v = label(
                                        ui,
                                        cx,
                                        "menu.version",
                                        &[Arg::Text(env!("CARGO_PKG_VERSION").into()), Arg::Int(cx.mods as i64)],
                                        "dim",
                                    );
                                    ui.nodes[v].style.grow = 1.0;
                                    // The player's face from their skin, or with no skin yet the Singleplayer
                                    // figure (the face of a skin that isn't there was a blank square: Tester's
                                    // audit, 11-04).
                                    let skin = cx.settings.run_dir.join("skins").join("skin.png");
                                    let (face, size) = if skin.exists() {
                                        (Some(face_texture(cx)), [16.0, 16.0])
                                    } else {
                                        let t = cx.look.texture("menu_singleplayer", "");
                                        let size = t
                                            .as_deref()
                                            .and_then(|t| texture_gui_size(cx, t))
                                            .unwrap_or([9.0, 9.0]);
                                        (t, size)
                                    };
                                    let p = title_square(ui, face, size, |c: &mut Ctx| open(c, "core:profile"));
                                    ui.nodes[p].tooltip = Some(cx.t("menu.profile", &[]));
                                    ui.set_id(p, "profile");
                                    let icon = cx.look.texture("menu_editor", "");
                                    let size = icon
                                        .as_deref()
                                        .and_then(|t| texture_gui_size(cx, t))
                                        .unwrap_or([9.0, 9.0]);
                                    let e = title_square(ui, icon, size, |c: &mut Ctx| open(c, "core:editor"));
                                    ui.nodes[e].tooltip = Some(cx.t("menu.editor", &[]));
                                    ui.set_id(e, "editor");
                                },
                            );
                        });
                    });
                },
            );
            ui.container(
                Style::default()
                    .grow()
                    .pad(16.0)
                    .gap(8.0)
                    .justify(Justify::End)
                    .align(crate::ui::Align::End),
                |ui| {
                    if cx.lang.has("menu.news") && !cx.lang.get("menu.news").is_empty() {
                        ui.panel("news", Style::default().pad(8.0).w(150.0), |ui| {
                            ui.text(cx.t("menu.news", &[]), "default");
                        });
                    }
                    parts(ui, cx, "core:title", "side");
                },
            );
        });
    }
}

// ---------------------------------------------------------------- pause

pub struct Pause;

impl Screen for Pause {
    fn name(&self) -> &str {
        "core:pause"
    }

    fn pauses(&self) -> bool {
        true
    }

    /// In style 1 the buttons sit in the title's panel under the heading (`window`; chiacraft,
    /// Planner 11-24: they floated over the world); else as Weft draws them.
    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        // 8 GUI between the buttons: their parts reach 2 past the box each side (`outset`), so 4
        // show between them (Planner 11-24: they touched).
        window(ui, cx, "menu.paused", 8.0, |ui| pause_buttons(ui, cx));
    }
}

/// GUI pixels of height under which menus pack tighter (chiacraft, android-hud-fit 12-03): a
/// phone held sideways has 270 (GUI scale 4 at 1080, `settings::GUI_MIN_TOUCH`), where the pause
/// menu's six buttons in a column ran past the window's bottom ("Save and Quit to Title" on the
/// frame's corners; a window is as tall as the screen at most and does not scroll, and a finger
/// does not drag a list). A computer's window has 320 or more (`settings::GUI_MIN`).
const SHORT_UNDER: f32 = 300.0;

/// Whether the screen is a short one (`SHORT_UNDER`), whose menus pack tighter.
pub fn short(cx: &BuildCx) -> bool {
    cx.size.y < SHORT_UNDER
}

fn pause_buttons(ui: &mut Ui, cx: &BuildCx) {
    let pairs = short(cx);
    // Two to a row on a short screen, each half of it; one per row otherwise, as before.
    let row = |ui: &mut Ui, f: &dyn Fn(&mut Ui)| {
        if !pairs {
            f(ui);
            return;
        }
        let r = ui.container(Style::row().gap(8.0).self_align(crate::ui::Align::Stretch), |ui| f(ui));
        // Each as wide as its words at least (no label squeezed), the row's room shared out.
        for b in ui.nodes[r].children.clone() {
            ui.nodes[b].style.grow = 1.0;
        }
    };
    let wide = |ui: &mut Ui, id: NodeId| {
        if pairs {
            ui.nodes[id].style = ui.nodes[id].style.self_align(crate::ui::Align::Stretch);
        }
    };
    let width = if pairs { 150.0 } else { 200.0 };
    let id = back_button(ui, cx, "menu.resume", &[], 200.0, |c| c.requests.push(Request::Close));
    wide(ui, id);
    // Back to your own world from a visit elsewhere (chiacraft).
    if let Some(home) = cx.home {
        let id = button(ui, cx, "menu.return_home", &[Arg::Text(home.to_string())], 200.0, |c| c.requests.push(Request::ReturnHome));
        wide(ui, id);
    }
    row(ui, &|ui| {
        button(ui, cx, "menu.multiplayer", &[], width, |c| open(c, "core:multiplayer"));
        // Who may come into your world (chiacraft): only in a world this game runs.
        if cx.in_game && !cx.remote {
            button(ui, cx, "menu.admission", &[], width, |c| open(c, "core:admission"));
        }
    });
    row(ui, &|ui| {
        button(ui, cx, "menu.settings", &[], width, |c| open(c, "core:settings"));
        menu_parts(ui, cx, "core:pause", "buttons");
    });
    let id = button(ui, cx, "menu.save_quit", &[], 200.0, |c| c.requests.push(Request::LeaveWorld));
    wide(ui, id);
}

// ---------------------------------------------------------------- settings

pub fn on_off(v: bool) -> Arg {
    Arg::Key(if v { "settings.on".into() } else { "settings.off".into() })
}

// ---------------------------------------------------------------- settings mods declare

/// Mods that declared settings (`entry_kind::CONFIG`).
pub struct ModSettings;

impl Screen for ModSettings {
    fn name(&self) -> &str {
        "core:mod_settings"
    }

    fn pauses(&self) -> bool {
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let c = crate::content::content();
        let mut namespaces: Vec<&str> = c
            .game
            .configs
            .iter()
            .filter_map(|d| {
                d.name
                    .split_once(':')
                    .map(|x| x.0)
                    .filter(|ns| on_config_screen(d, &Shown::Mod(ns.to_string())))
            })
            .filter(|ns| *ns != "core")
            .collect();
        namespaces.dedup();
        // Style 1: the menu window, its mods a column of menu buttons 6 apart and Done a group
        // apart below (`UI Style Guide.md`, "Spacing").
        window(ui, cx, "settings.mods", 6.0, |ui| {
            if namespaces.is_empty() {
                label(ui, cx, "settings.mods.none", &[], "dim");
            }
            for ns in namespaces {
                let name = Arg::Name(text::Name::Mod(ns.to_string()));
                let ns = ns.to_string();
                button(ui, cx, "settings.mods.entry", &[name], 220.0, move |c| {
                    c.requests
                        .push(Request::Open(Box::new(ConfigScreen { shown: Shown::Mod(ns.clone()) })))
                });
            }
            group_gap(ui, cx);
            back_button(ui, cx, "menu.done", &[], 220.0, |c| c.requests.push(Request::Close));
        });
    }
}

/// Which settings a `ConfigScreen` shows: a page's (`core:settings`, the volumes), a mod's own
/// that are on no page, the world's rules.
pub enum Shown {
    Page(String),
    Mod(String),
    World,
}

/// Whether a setting shows on that screen. A mod's rules are with the world's.
pub(crate) fn on_config_screen(d: &crate::config::ConfigDef, shown: &Shown) -> bool {
    use weft_abi::config_scope as scope;
    if d.flags & crate::tag_bits::config::HIDDEN != 0 {
        return false;
    }
    let Some((owner, _)) = d.name.split_once(':') else { return false };
    match shown {
        Shown::Page(p) => d.page == *p,
        Shown::Mod(ns) => owner == ns && d.page.is_empty() && d.scope != scope::WORLD,
        Shown::World => d.scope == scope::WORLD,
    }
}

/// Where in the settings page's order its links to other screens come (`config.order`).
const LINKS_AT: i32 = 9;

/// Other screens the settings page leads to, two to a row, after its own settings: (label,
/// screen); some only in a world, the rules only for who may change them.
fn settings_links(cx: &BuildCx) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![
        ("settings.video", "core:video"),
        ("settings.controls", "core:controls"),
        ("settings.sound", "core:sound"),
        ("settings.hud", "core:hud_editor"),
        ("settings.accessibility", "core:accessibility"),
        ("settings.language", "core:language"),
        ("settings.resource_packs", "core:resource_packs"),
        ("settings.shader_packs", "core:shader_packs"),
        ("settings.mods", "core:mod_settings"),
        ("settings.chat", "core:chat_settings"),
    ];
    if cx
        .client
        .is_some_and(|cl| cl.permission >= weft_abi::permission::ADMIN)
    {
        v.push(("world.rules", "core:world_rules"));
    }
    v
}

/// A `big_label` that stays at its 2x (`ui::TextNode::keep_fit`), on more lines where `wrap`.
fn keep_2x(ui: &mut Ui, t: NodeId, wrap: bool) {
    if let Some(text) = ui.text_mut(t)
        && text.fit > 0.0
    {
        text.keep_fit = true;
        text.wrap = wrap;
    }
}

/// Style 1's slider rows: the name's and the value's least widths, columns that grow to the
/// widest in the list (`Ui::layout`).
const SLIDER_NAME_W: f32 = 110.0;
const SLIDER_VALUE_W: f32 = 36.0;

/// A setting's row: a toggle or a choice as a button, a number as a label over a slider; locked
/// (shown, not changed) when the server has its say or the world's rules are fixed.
fn config_row(ui: &mut Ui, cx: &BuildCx, id: u32, d: &crate::config::ConfigDef, rules_locked: bool) {
    use weft_abi::config_kind as ck;
    let key = text::lang_key("config", &d.name);
    let locked = (d.synced() && cx.remote) || rules_locked;
    // A value's own name where it has one (a choice, gui scale 0), else the
    // number through `.value`; looked up now, the bindings run without the language.
    let small = d.kind != ck::FLOAT && d.max - d.min <= 64.0;
    let names: Rc<Vec<String>> = Rc::new(
        d.choices
            .iter()
            .cloned()
            .chain(
                small
                    .then(|| (d.min as i64..=d.max as i64).map(|n| n.to_string()))
                    .into_iter()
                    .flatten(),
            )
            .chain(
                (d.kind == ck::INT && !small)
                    .then(|| [d.show(d.min), d.show(d.max)])
                    .into_iter()
                    .flatten(),
            )
            .filter(|n| cx.lang.has(&format!("{key}.{n}")))
            .collect(),
    );
    let template = cx.lang.has(&format!("{key}.value"));
    let show = move |d: &crate::config::ConfigDef, key: &str, v: f64| -> Arg {
        let percent = d.flags & crate::tag_bits::config::PERCENT != 0;
        let named = match d.kind {
            ck::BOOL => return on_off(v != 0.0),
            ck::CHOICE => d.choices.get(v as usize).cloned().unwrap_or_default(),
            _ => d.show(if percent { (v * 100.0).round() } else { v }),
        };
        if names.contains(&named) {
            Arg::Key(format!("{key}.{named}"))
        } else if template {
            Arg::Msg(text::Msg::new(&format!("{key}.value"), vec![Arg::Text(named)]))
        } else {
            Arg::Text(named)
        }
    };
    let row = match d.kind {
        ck::TEXT => ui.container(Style::default().gap(2.0).stretch(), |ui| {
            label(ui, cx, &key, &[], "default");
            let value = crate::config::text(id);
            if locked {
                ui.text(text::plain(&value), "dim");
            } else {
                let mut field = Kind::input(&value, usize::MAX);
                if let Kind::Input { on_change, .. } = &mut field {
                    *on_change = Some(Rc::new(move |_: &mut Ctx, v: &str| crate::config::set_text(id, v)));
                }
                ui.add(field, Style::default().h(20.0).stretch());
            }
        }),
        ck::BOOL | ck::CHOICE => {
            let (key2, d2, show) = (key.clone(), d.clone(), show.clone());
            let (kind, count) = (d.kind, d.choices.len().max(1) as f64);
            // Labelled like every menu button (style 1: 2x where it fits; World Rules' rows).
            let class = button_text(cx);
            let b = ui.button(
                "button",
                Style::default().min_h(20.0).pad_xy(6.0, 4.0).stretch(),
                Rc::new(move |_: &mut Ctx| {
                    let v = crate::config::get(id);
                    let next = if kind == ck::BOOL { 1.0 - v } else { (v + 1.0) % count };
                    crate::config::set(id, next);
                }),
                |ui| {
                    let (k, d3, show) = (key2.clone(), d2.clone(), show.clone());
                    let t = ui.text_bound(
                        class,
                        Box::new(move |_: &Ctx| {
                            ("settings.config_value".into(), vec![Arg::Key(k.clone()), show(&d3, &k, crate::config::get(id))])
                        }),
                    );
                    big_label(ui, t, class);
                },
            );
            if let Kind::Button { enabled, .. } = &mut ui.nodes[b].kind {
                *enabled = !locked;
            }
            b
        }
        // Style 1 writes the label at 2x on the slider itself, as Minecraft and Valheim do: a row
        // as tall as a button, so Sound's six fit at 720p (Planner 11-24: the last one was cut in
        // half by the scroll edge). A locked one keeps the label alone.
        _ => ui.container(Style::default().gap(2.0).stretch(), |ui| {
            let inside = cx.look.has_text("menu_button") && !locked;
            // Where a slider applied when let go is being dragged to, shown
            // meanwhile.
            let dragged: Rc<std::cell::Cell<Option<f64>>> = Rc::default();
            let (k, d2, show, shown) = (key.clone(), d.clone(), show.clone(), dragged.clone());
            let value = move |_: &Ctx| {
                let v = shown.get().unwrap_or_else(|| crate::config::get(id));
                ("settings.config_value".into(), vec![Arg::Key(k.clone()), show(&d2, &k, v)])
            };
            if !inside {
                let t = ui.text_bound("default", Box::new(value.clone()));
                field_label(ui, cx, t);
            }
            if !locked {
                let add_slider = move |ui: &mut Ui, style: Style| {
                    let range = (d.max - d.min).max(1e-9);
                    let unit = if d.kind == weft_abi::config_kind::INT { 1.0 } else { range / 100.0 };
                    let steps = d.steps(unit);
                    let definition = d.clone();
                    let at = move |f: f32| {
                        if definition.logarithmic {
                            definition.slider_value(f)
                        } else {
                            let n = steps.max(1) as f64;
                            definition.min + (f as f64 * n).round() / n * range
                        }
                    };
                    let apply = d.clone();
                    let set: Rc<dyn Fn(&mut Ctx, f32)> = Rc::new(move |_: &mut Ctx, f: f32| crate::config::set(id, apply.slider_value(f)));
                    let (on_change, on_release) = if d.flags & crate::tag_bits::config::ON_RELEASE != 0 {
                        let (show, done) = (dragged.clone(), dragged.clone());
                        let preview = at.clone();
                        let shown: Rc<dyn Fn(&mut Ctx, f32)> = Rc::new(move |_: &mut Ctx, f: f32| show.set(Some(preview(f))));
                        let apply: Rc<dyn Fn(&mut Ctx, f32)> = Rc::new(move |_: &mut Ctx, f: f32| {
                            done.set(None);
                            crate::config::set(id, at(f));
                        });
                        (shown, Some(apply))
                    } else {
                        (set, None)
                    };
                    let step = d.clone();
                    let step_value = d.logarithmic.then(|| {
                        Box::new(move |fraction: f32, by: f32| {
                            let value = step.fit(step.slider_value(fraction) + by as f64 * step.slider_step());
                            step.slider_position(value)
                        }) as Box<dyn Fn(f32, f32) -> f32>
                    });
                    let definition = d.clone();
                    let thumb = crate::ui::slider::Thumb { value: 0.0, change: Some(on_change), release: on_release };
                    let mut slider = crate::ui::slider::Slider::new(vec![thumb]);
                    slider.binding = Some((
                        vec![0.0],
                        Box::new(move |_, values| {
                            values[0] = definition.slider_position(crate::config::get(id));
                        }),
                    ));
                    slider.steps = steps;
                    slider.step_value = step_value;
                    ui.add(Kind::Slider(slider), style);
                };
                if inside {
                    // Style 1: three cells, the setting's name | the slider | its value, so the
                    // knob never reaches the words (Ronald 11-24, a knob over "Quality: 4"). Names
                    // and values are columns (`Ui::layout`): as wide as the widest in the list.
                    let class = button_text(cx);
                    ui.container(Style::row().gap(6.0).center().stretch(), |ui| {
                        let k2 = key.clone();
                        let name = ui.text_bound(class, Box::new(move |_: &Ctx| ("mods.plain".into(), vec![Arg::Key(k2.clone())])));
                        big_label(ui, name, class);
                        // At the buttons' 2x always: a long name takes two lines, a value its
                        // room (`keep_fit`; at 1x beside 2x they looked broken, 12-02).
                        keep_2x(ui, name, true);
                        ui.nodes[name].style = ui.nodes[name].style.w(SLIDER_NAME_W);
                        add_slider(ui, Style::default().h(20.0).grow());
                        let v = ui.text_bound(class, Box::new(move |c: &Ctx| ("mods.plain".into(), vec![value(c).1[1].clone()])));
                        big_label(ui, v, class);
                        keep_2x(ui, v, false);
                        ui.nodes[v].style = ui.nodes[v].style.w(SLIDER_VALUE_W);
                    });
                } else {
                    add_slider(ui, Style::default().h(20.0).stretch());
                }
            }
        }),
    };
    let tip = format!("{key}.tooltip");
    let mut spans = if cx.lang.has(&tip) { cx.t(&tip, &[]) } else { Vec::new() };
    for (on, note) in
        [(locked, "settings.config_synced"), (d.flags & crate::tag_bits::config::RESTART_REQUIRED != 0, "settings.config_restart")]
    {
        if on {
            if !spans.is_empty() {
                spans.push(Span::text("\n", None));
            }
            spans.extend(cx.t(note, &[]));
        }
    }
    if !spans.is_empty() {
        ui.nodes[row].tooltip = Some(spans);
    }
}

/// The rows of the settings on `page` (`config.page`), in their order.
fn config_rows(ui: &mut Ui, cx: &BuildCx, page: &str, skip: &[&str]) {
    let c = crate::content::content();
    let mut listed: Vec<_> = c
        .game
        .configs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.page == page && !skip.contains(&d.name.as_str()))
        .collect();
    listed.sort_by(|a, b| (a.1.order, &a.1.name).cmp(&(b.1.order, &b.1.name)));
    ui.container(
        Style::default()
            .gap(6.0)
            .stretch()
            .self_align(crate::ui::Align::Stretch),
        |ui| {
            for (id, d) in listed {
                config_row(ui, cx, id as u32, d, false);
            }
        },
    );
}

/// Settings built from their declarations: toggles, sliders, choices.
pub struct ConfigScreen {
    pub shown: Shown,
}

impl Screen for ConfigScreen {
    fn name(&self) -> &str {
        match &self.shown {
            Shown::Page(p) => p,
            Shown::Mod(_) => "core:config",
            Shown::World => "core:world_rules",
        }
    }

    fn pauses(&self) -> bool {
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let c = crate::content::content();
        let shown = &self.shown;
        let page = text::lang_key("page", self.name());
        let title = match shown {
            Shown::Page(_) => page.as_str(),
            Shown::Mod(_) => "settings.mods.title",
            Shown::World => "world.rules",
        };
        // Rules a world was made with locked stay as they are while it is played.
        let rules_locked = matches!(shown, Shown::World) && cx.in_game && crate::config::get(c.game.rules_locked) != 0.0;
        let framed = cx.look.texture("menu_panel", "").is_some();
        window(ui, cx, title, 6.0, |ui| {
            if let Shown::Mod(ns) = shown {
                label(ui, cx, "settings.mods.of", &[Arg::Name(text::Name::Mod(ns.to_string()))], "default");
            }
            // In style 1's window the list needs no frame of its own.
            let list = ui.with(
                Kind::Container { class: (!framed).then(|| "panel".to_string()) },
                // As tall as what it holds, up to the room there is (then it scrolls: a scrolling
                // node gives way when the column is too tall), so a short page leaves no empty
                // half (chiacraft, Planner 11-24).
                Style::default()
                    .pad(if framed { 0.0 } else { 8.0 })
                    .gap(6.0)
                    .stretch()
                    .w(if framed { 320.0 + crate::ui::Scrollbar::ROOM } else { 320.0 })
                    .min_h(40.0)
                    .scroll()
                    .snap_rows(framed),
                |ui| {
                    let mut listed: Vec<_> = c
                        .game
                        .configs
                        .iter()
                        .enumerate()
                        .filter(|(_, d)| on_config_screen(d, shown))
                        .collect();
                    listed.sort_by(|a, b| (a.1.order, &a.1.name).cmp(&(b.1.order, &b.1.name)));
                    // The settings page leads on to the other screens where its order is
                    // `LINKS_AT`: before what a short window may have to scroll to.
                    let mut linked = !matches!(shown, Shown::Page(p) if p == "core:settings");
                    let links = |ui: &mut Ui, linked: &mut bool| {
                        if std::mem::replace(linked, true) {
                            return;
                        }
                        // Mods' own buttons first (base's Graphics, the most used), then the
                        // engine's screens (chiacraft settings-menu, 12-02: Graphics came last,
                        // after a second "Video").
                        menu_parts(ui, cx, "core:settings", "buttons");
                        for pair in settings_links(cx).chunks(2) {
                            // Centred in style 1's list, which is wider by a scrollbar's room
                            // that a short page doesn't use.
                            let row = Style::row().gap(6.0).stretch();
                            let row = if framed { row.justify(crate::ui::Justify::Center) } else { row };
                            ui.container(row, |ui| {
                                for &(key, screen) in pair {
                                    let width = if pair.len() == 1 { 300.0 } else { 147.0 };
                                    button(ui, cx, key, &[], width, move |c| open(c, screen));
                                }
                            });
                        }
                    };
                    // A page's groups under their headings (`config::page_headings`), each before
                    // the first row of its group, in the page's fixed order.
                    let mut headings = match shown {
                        Shown::Page(p) => crate::config::page_headings(p),
                        _ => Vec::new(),
                    }
                    .into_iter()
                    .peekable();
                    for (id, d) in listed {
                        if d.order >= LINKS_AT {
                            links(ui, &mut linked);
                        }
                        while let Some((_, key)) = headings.next_if(|h| h.0 <= d.order) {
                            heading(ui, cx, &key);
                        }
                        config_row(ui, cx, id as u32, d, rules_locked);
                    }
                    links(ui, &mut linked);
                },
            );
            ui.set_id(list, "config");
            back_button(ui, cx, "menu.done", &[], 200.0, |c| c.requests.push(Request::Close));
        });
    }
}

// ---------------------------------------------------------------- language

pub struct LanguageScreen;

impl Screen for LanguageScreen {
    fn needs_languages(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "core:language"
    }

    fn pauses(&self) -> bool {
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let current = cx
            .languages
            .iter()
            .find(|l| l.0 == cx.lang.code)
            .map_or(cx.lang.code.clone(), |l| l.1.clone());
        // Style 1: the menu window, the language in use on a 2x line, the languages as menu
        // buttons 6 apart with no frame of their own (scrolling when there are many), Done a
        // group apart.
        let framed = cx.look.texture("menu_panel", "").is_some();
        let class = button_text(cx);
        window(ui, cx, "settings.language", 6.0, |ui| {
            let t = label(ui, cx, "settings.language.current", &[Arg::Text(current)], "default");
            line_2x(ui, cx, t);
            let list = Style::default()
                .stretch()
                .w(if framed { 240.0 + crate::ui::Scrollbar::ROOM } else { 240.0 });
            let list = if framed { list.gap(6.0).min_h(26.0).scroll().snap_rows(true) } else { list.pad(8.0).gap(4.0) };
            ui.with(Kind::Container { class: (!framed).then(|| "panel".to_string()) }, list, |ui| {
                for (code, name) in cx.languages {
                    let code = code.clone();
                    let selected = code == cx.lang.code;
                    let b = ui.button(
                        "button",
                        Style::default().min_h(20.0).pad_xy(6.0, 4.0).stretch(),
                        Rc::new(move |_: &mut Ctx| {
                            crate::settings::set_text("language", &code);
                        }),
                        |ui| {
                            let t = ui.text(text::plain(name), class);
                            big_label(ui, t, class);
                        },
                    );
                    if let Kind::Button { selected: sel, .. } = &mut ui.nodes[b].kind {
                        *sel = selected;
                    }
                }
            });
            group_gap(ui, cx);
            back_button(ui, cx, "menu.done", &[], 240.0, |c| c.requests.push(Request::Close));
        });
    }
}

// ---------------------------------------------------------------- controls

#[derive(Default)]
pub struct Controls {
    /// The binding waiting for its key: the action and which of its slots.
    waiting: Option<(String, usize)>,
    /// A modifier pressed while waiting: with a key it makes a chord (`ctrl+T`), let go alone
    /// it is the key.
    modifier: Option<Key>,
    /// The key pressed while waiting, kept for a moment: pressed again in time it binds a double
    /// tap.
    first: Option<(crate::input::Chord, std::time::Instant)>,
}

impl Controls {
    /// The action's bindings with `slot` changed by `f`.
    fn change(ctx: &mut Ctx, action: &str, slot: usize, f: impl FnOnce(Option<Binding>) -> Option<Binding>) {
        let Some(b) = ctx.input.binds.iter().find(|b| b.action == action) else { return };
        let mut keys = b.keys;
        keys[slot] = f(keys[slot]);
        ctx.requests.push(Request::Rebind(action.to_string(), keys));
        ctx.requests.push(Request::Rebuild);
    }

    /// Binds what was pressed to the slot waiting, a toggle staying a toggle.
    fn bind(&mut self, ctx: &mut Ctx, chord: crate::input::Chord, double: bool) {
        let Some((action, slot)) = self.waiting.take() else { return };
        (self.modifier, self.first) = (None, None);
        Self::change(ctx, &action, slot, |old| {
            let trigger = match (double, old.map(|b| b.trigger)) {
                (true, _) => Trigger::Double,
                (false, Some(t @ (Trigger::Toggle | Trigger::Tap))) => t,
                _ => Trigger::Hold,
            };
            Some(Binding { chord, trigger })
        });
    }
}

impl Screen for Controls {
    fn name(&self) -> &str {
        "core:controls"
    }

    fn pauses(&self) -> bool {
        true
    }

    /// While waiting for the key to bind, every key is that key, Escape included (it cancels).
    fn keys_first(&self) -> bool {
        self.waiting.is_some()
    }

    fn key(&mut self, key: Key, ctx: &mut Ctx) -> bool {
        if self.waiting.is_none() {
            return false;
        }
        if crate::input::modifier(key) != 0 {
            self.modifier = Some(key);
            return true;
        }
        // Only a key the settings file can name: anything else would be back to the default
        // after a restart.
        if key == Key::Code(winit::keyboard::KeyCode::Escape) || Key::parse(&key.id()).is_none() {
            (self.waiting, self.modifier, self.first) = (None, None, None);
            ctx.requests.push(Request::Rebuild);
            return true;
        }
        let chord = crate::input::Chord { key, mods: ctx.input.mods(), with: None };
        match self.first {
            Some((first, _)) if first == chord => self.bind(ctx, chord, true),
            // Pressed while the first is still down: that one is held with it (F3+T).
            Some((first, _)) if first.with.is_none() && ctx.input.held_key(first.key) => {
                self.bind(ctx, crate::input::Chord { with: Some(first.key), ..chord }, false)
            }
            Some((first, _)) => self.bind(ctx, first, false),
            None => self.first = Some((chord, std::time::Instant::now())),
        }
        true
    }

    fn key_up(&mut self, key: Key, ctx: &mut Ctx) -> bool {
        if self.modifier != Some(key) || self.first.is_some() || self.waiting.is_none() {
            return false;
        }
        self.bind(ctx, key.into(), false);
        true
    }

    /// A key pressed once binds when the time for a second press is over; the right button
    /// clears a binding, with Shift it switches between held and toggled.
    fn pointer(&mut self, cursor: glam::Vec2, ui: &mut Ui, ctx: &mut Ctx, _hud: &mut crate::hud::Hud) -> bool {
        if let Some((chord, at)) = self
            .first
            .filter(|f| f.1.elapsed() >= crate::input::DOUBLE_TAP)
        {
            let _ = at;
            self.bind(ctx, chord, false);
            return true;
        }
        if self.waiting.is_some() || !ctx.input.pressed_button(1) {
            return false;
        }
        let cell = ui
            .hit(cursor)
            .and_then(|h| ui.nodes[h].id.as_deref())
            .and_then(|id| id.strip_prefix("bind:"))
            .and_then(|id| id.rsplit_once(':'))
            .and_then(|(action, slot)| Some((action.to_string(), slot.parse::<usize>().ok()?)));
        let Some((action, slot)) = cell else { return false };
        if ctx.input.mods() & crate::input::SHIFT != 0 {
            Self::change(ctx, &action, slot, |old| {
                old.map(|b| match b.trigger {
                    Trigger::Hold => Binding { trigger: Trigger::Toggle, ..b },
                    Trigger::Toggle => Binding { trigger: Trigger::Hold, ..b },
                    Trigger::Double | Trigger::Tap => b,
                })
            });
        } else {
            Self::change(ctx, &action, slot, |_| None);
        }
        true
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let conflicts = cx.input.conflicts();
        let waiting = self.waiting.clone();
        // Style 1: the menu window with the list straight on it (no frame of its own, a
        // scrollbar's room at its right), the actions' names at 2x like their keys, 4 between
        // rows; Reset and Done a group below.
        let framed = cx.look.texture("menu_panel", "").is_some();
        // The list's inside, less the key cells and the row's gaps: the names' room.
        let inside = if framed { 440.0 } else { 420.0 - 16.0 };
        let name_w = inside - crate::input::SLOTS as f32 * (bind_cell_width(cx) + 6.0);
        window(ui, cx, "controls.title", 6.0, |ui| {
            let style = Style::default()
                .stretch()
                .w(if framed { 440.0 + crate::ui::Scrollbar::ROOM } else { 420.0 })
                .h(0.0)
                .grow()
                .min_h(60.0)
                .scroll();
            let style = window_list(style, framed);
            let style = if framed { style.gap(4.0) } else { style.pad(8.0).gap(3.0) };
            let list = ui.with(Kind::Container { class: (!framed).then(|| "panel".to_string()) }, style, |ui| {
                config_rows(ui, cx, "core:controls", &[]);
                for b in &cx.input.binds {
                    let name = text::Name::Key(b.action.clone());
                    let clash: Vec<String> = conflicts
                        .iter()
                        .filter_map(|(x, y)| {
                            if *x == b.action {
                                Some(y.clone())
                            } else if *y == b.action {
                                Some(x.clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    ui.container(Style::row().gap(6.0).self_align(crate::ui::Align::Stretch), |ui| {
                        // The name (and a clash) in the room the key cells leave, wrapping there:
                        // a one-line name was the row's least width, and a long one (en_xa at GUI
                        // scale 4) pushed the window past a 606-wide screen (phone-controls 12-04).
                        let named = Style::default().w(name_w).grow().gap(2.0);
                        ui.container(named, |ui| {
                            let n = ui.text(name.spans(cx.lang, Some(cx.input)), "default");
                            field_label(ui, cx, n);
                            if let Some(t) = ui.text_mut(n) {
                                t.wrap = true;
                            }
                            if !clash.is_empty() {
                                let names: Vec<String> = clash
                                    .iter()
                                    .map(|c| text::Name::Key(c.clone()).text(cx.lang))
                                    .collect();
                                let c = ui.text(cx.t("controls.conflict", &[Arg::Text(names.join(", "))]), "default");
                                ui.nodes[c].style = ui.nodes[c].style.self_align(crate::ui::Align::Stretch);
                            }
                        });
                        for slot in 0..crate::input::SLOTS {
                            bind_cell(ui, cx, &b.action, slot, b.keys[slot], waiting.as_ref());
                        }
                    });
                }
            });
            ui.set_id(list, "controls");
            group_gap(ui, cx);
            ui.container(Style::row().gap(6.0), |ui| {
                let w = if framed { 150.0 } else { 120.0 };
                button(ui, cx, "controls.reset", &[], w, |c| c.requests.push(Request::ResetBinds));
                back_button(ui, cx, "menu.done", &[], w, |c| c.requests.push(Request::Close));
            });
        });
    }
}

/// A key cell's width. Style 1: wide enough for "Middle Button" at 2x.
fn bind_cell_width(cx: &BuildCx) -> f32 {
    if framed_menu(cx) { 110.0 } else { 90.0 }
}

/// One binding of an action: what it is (a toggle in its own frame), clicked to bind anew.
fn bind_cell(ui: &mut Ui, cx: &BuildCx, action: &str, slot: usize, binding: Option<Binding>, waiting: Option<&(String, usize)>) {
    let toggled = binding.is_some_and(|b| b.trigger == Trigger::Toggle);
    let shown = binding.map_or(String::new(), |b| text::display_binding(cx.lang, b));
    let a = action.to_string();
    let cell = ui.button(
        if toggled { "bind_toggle" } else { "button" },
        Style::default()
            .w(bind_cell_width(cx))
            .h(20.0)
            .pad_xy(4.0, 0.0),
        Rc::new(move |c: &mut Ctx| {
            if let Some(s) = c.screen::<Controls>() {
                (s.waiting, s.first, s.modifier) = (Some((a.clone(), slot)), None, None);
            }
            c.requests.push(Request::Rebuild);
        }),
        |ui| {
            // A key's name at 2x where it fits the cell (style 1), else 1x.
            let class = button_text(cx);
            let t = ui.text(text::plain(&shown), class);
            big_label(ui, t, class);
        },
    );
    if let Kind::Button { selected, .. } = &mut ui.nodes[cell].kind {
        *selected = waiting.is_some_and(|w| w.0 == action && w.1 == slot);
    }
    let mode = if toggled { "controls.mode_toggle" } else { "controls.mode_hold" };
    let mut tip = cx.t(mode, &[]);
    tip.push(Span::text(
        "
", None,
    ));
    tip.extend(cx.t("controls.cell_help", &[]));
    ui.nodes[cell].tooltip = Some(tip);
    ui.set_id(cell, &format!("bind:{action}:{slot}"));
}

/// What shows while a world opens: the title screen's picture and "Loading world...". The app
/// draws one frame of it before it starts the world (`Running::pending_world`), and that frame
/// stays on the screen while the start keeps the frame thread busy (a phone compiling the shader
/// pack's pipelines took 38 s: black, 11-05).
pub struct Loading;

impl Screen for Loading {
    fn name(&self) -> &str {
        "core:loading"
    }

    fn build(&mut self, ui: &mut Ui, _cx: &BuildCx) {
        ui.root_style(Style::default().stretch());
        ui.panel("background", Style::default().grow().center().pad(12.0), |ui| {
            ui.panel("panel", Style::default().pad(10.0), |ui| {
                label(ui, _cx, "world.loading", &[], "title");
            });
        });
    }
}

/// Shows a message with a back button (disconnects, errors).
pub struct Message {
    pub title: String,
    pub args: Vec<Arg>,
}

impl Message {
    pub fn join_error(reason: String) -> Self {
        if let Some(versions) = reason.strip_prefix("version mismatch: ")
            && let [server, client, server_protocol, client_protocol] = versions.split('|').collect::<Vec<_>>().as_slice()
        {
            return Self {
                title: "multiplayer.version_mismatch".into(),
                args: [server, client, server_protocol, client_protocol]
                    .map(|s| Arg::Text((*s).into()))
                    .into(),
            };
        }
        if let Some(protocols) = reason.strip_prefix("protocol mismatch: server ")
            && let Some((server, client)) = protocols.split_once(", client ")
        {
            return Self { title: "multiplayer.protocol_mismatch".into(), args: vec![Arg::Text(server.into()), Arg::Text(client.into())] };
        }
        Self { title: "multiplayer.disconnected".into(), args: vec![Arg::Text(reason)] }
    }
}

#[cfg(test)]
#[test]
fn disconnect_distinguishes_incompatible_versions() {
    let msg = Message::join_error("version mismatch: 26.11.8|26.11.7|29|28".into());
    assert_eq!(msg.title, "multiplayer.version_mismatch");
    assert_eq!(msg.args, ["26.11.8", "26.11.7", "29", "28"].map(|s| Arg::Text(s.into())));
    assert_eq!(Message::join_error("protocol mismatch: server 29, client 28".into()).title, "multiplayer.protocol_mismatch");
    assert_eq!(Message::join_error("connection lost".into()).title, "multiplayer.disconnected");
}

/// Loading without a saved preview, including a cold shader compilation.
pub enum LoadingWorld {
    Compiling,
    Streaming,
}

impl Screen for LoadingWorld {
    fn name(&self) -> &str {
        match self {
            Self::Compiling => "core:compiling",
            Self::Streaming => "core:loading_world",
        }
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        ui.root_style(Style::default().stretch());
        ui.panel("background", Style::default().grow().center().pad(12.0).gap(10.0), |ui| match self {
            Self::Compiling => {
                label(ui, cx, "world.compiling", &[], "title");
                label(ui, cx, "world.compiling.once", &[], "label");
            }
            Self::Streaming => {
                label(ui, cx, "world.loading", &[], "title");
            }
        });
    }

    fn escape_closes(&self) -> bool {
        false
    }
}

impl Screen for Message {
    fn name(&self) -> &str {
        "core:message"
    }

    fn build(&mut self, ui: &mut Ui, cx: &BuildCx) {
        let (title, args) = (self.title.clone(), self.args.clone());
        ui.root_style(Style::default().stretch());
        ui.panel(if cx.in_game { "overlay" } else { "background" }, Style::default().grow().center().pad(12.0).gap(10.0), |ui| {
            label(ui, cx, &title, &args, "title");
            back_button(ui, cx, "menu.back", &[], 200.0, |c| c.requests.push(Request::Close));
        });
    }
}

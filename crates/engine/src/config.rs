//! Settings the engine (namespace `core`) and mods declare: typed, ranged values read with one
//! atomic load (text ones under a lock), edited on screens built from the declarations. The scope
//! says where a value lives: `CLIENT` in each player's `config/<ns>.txt`; `SERVER` in the
//! server's file, sent to its players whenever it changes; `WORLD` saved with the world (game
//! rules, `/rule`) and sent the same way. The engine's own settings and key bindings are `core:`
//! ones like any other, in `config/core.txt`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use weft_abi::{config_kind as ck, config_scope as scope, entry_kind as ek};

use crate::content::content;
use crate::entries::{Entry, RawEntry};

#[derive(Clone, Debug)]
pub struct ConfigDef {
    pub name: String,
    pub kind: u32,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub choices: Vec<String>,
    pub flags: u32,
    pub logarithmic: bool,
    pub scope: u32,
    /// The default of a `TEXT` setting.
    pub text: String,
    /// The settings page it shows on, empty for its mod's; and its place there.
    pub page: String,
    pub order: i32,
}

impl ConfigDef {
    /// The server's value counts for its players.
    pub fn synced(&self) -> bool {
        self.scope != scope::CLIENT
    }

    /// `v` made valid for this setting.
    pub fn fit(&self, v: f64) -> f64 {
        if !v.is_finite() {
            return self.default;
        }
        match self.kind {
            ck::BOOL => (v != 0.0) as u8 as f64,
            ck::CHOICE => v
                .round()
                .clamp(0.0, self.choices.len().saturating_sub(1) as f64),
            ck::TEXT => 0.0,
            _ => {
                let mut v = v.clamp(self.min.min(self.max), self.max.max(self.min));
                if self.step > 0.0 {
                    v = (self.min + ((v - self.min) / self.step).round() * self.step).clamp(self.min.min(self.max), self.max.max(self.min));
                }
                if self.kind == ck::INT { v.round() } else { v }
            }
        }
    }

    /// How many steps a slider of it goes through: its own, or `unit` (what one shown digit
    /// is worth) where it has none or a finer one.
    pub fn steps(&self, unit: f64) -> u32 {
        ((self.max - self.min).abs() / self.step.max(unit))
            .round()
            .clamp(1.0, u32::MAX as f64) as u32
    }

    pub fn slider_step(&self) -> f64 {
        if self.step > 0.0 {
            self.step
        } else if self.kind == ck::INT {
            1.0
        } else {
            ((self.max - self.min).abs() / 100.0).max(f64::EPSILON)
        }
    }

    pub fn slider_value(&self, fraction: f32) -> f64 {
        let range = self.max - self.min;
        let value = if self.logarithmic {
            let unit = self.slider_step();
            self.min + unit * ((1.0 + range / unit).ln() * fraction as f64).exp_m1()
        } else {
            self.min + fraction as f64 * range
        };
        self.fit(value)
    }

    pub fn slider_position(&self, value: f64) -> f32 {
        let range = (self.max - self.min).max(1e-9);
        if self.logarithmic {
            let unit = self.slider_step();
            (((value - self.min).max(0.0) / unit).ln_1p() / (range / unit).ln_1p()) as f32
        } else {
            ((value - self.min) / range) as f32
        }
    }

    fn parse(&self, s: &str) -> Option<f64> {
        let s = s.trim();
        match self.kind {
            ck::BOOL => match s {
                "true" | "on" | "1" => Some(1.0),
                "false" | "off" | "0" => Some(0.0),
                _ => None,
            },
            ck::CHOICE => self.choices.iter().position(|c| c == s).map(|i| i as f64),
            _ => s.parse().ok(),
        }
    }

    /// A value typed for it (`/rule`): what `parse` takes, and for numbers only those within
    /// its range, so a typo is refused rather than clamped into a different value.
    pub fn read(&self, s: &str) -> Option<f64> {
        let v = self.parse(s)?;
        let in_range = matches!(self.kind, ck::BOOL | ck::CHOICE) || (v >= self.min.min(self.max) && v <= self.max.max(self.min));
        in_range.then_some(v)
    }

    pub fn show(&self, v: f64) -> String {
        match self.kind {
            ck::BOOL => (v != 0.0).to_string(),
            ck::CHOICE => self.choices.get(v as usize).cloned().unwrap_or_default(),
            ck::INT => format!("{}", v as i64),
            _ => {
                let s = format!("{v:.3}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
    }
}

/// Value bits by config id, for the content in force. Ids follow each content's settings in
/// name order, so a content switch that adds or drops a setting (a package with a key) moves
/// the ids after it: [`content_switched`] then carries every value over by name to a table for
/// the new content. A table replaced so is kept (a few hundred values per switch, a handful of
/// switches a session), so a slice someone holds stays valid.
static VALUES: AtomicPtr<Vec<AtomicU64>> = AtomicPtr::new(std::ptr::null_mut());
/// Values of text settings by config id (empty for the others).
static TEXTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// Counts changes, so whoever applies settings (the client) sees that something moved.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static RUN_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
/// Automated runs change settings for themselves only: they read the player's files and write
/// to `test-config/` beside them.
static AUTOMATED: AtomicBool = AtomicBool::new(false);
/// Values given on the command line for this run: (id, value in the file). Saving keeps the
/// file's value unless the setting was changed since.
static OVERRIDES: Mutex<Vec<(u32, String, String)>> = Mutex::new(Vec::new());
/// Values of the remote server this player is on, kept the same way until leaving it.
static FROM_SERVER: Mutex<Vec<(u32, String, String)>> = Mutex::new(Vec::new());

fn values() -> &'static [AtomicU64] {
    let p = VALUES.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: only Box::leak'd tables are stored, and never freed.
        return unsafe { &*p };
    }
    let fresh: &'static mut Vec<AtomicU64> = Box::leak(Box::new(
        content()
            .game
            .configs
            .iter()
            .map(|d| AtomicU64::new(d.default.to_bits()))
            .collect(),
    ));
    match VALUES.compare_exchange(std::ptr::null_mut(), fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        // Another thread made one first: use that (this one stays unused).
        // SAFETY: as above.
        Err(other) => unsafe { &*other },
    }
}

/// The values of settings `old` (with `old_bits` and `old_texts` by its ids) laid out for
/// settings `new`: each by its name, a setting `new` adds at its default, one it drops gone.
fn rekeyed(old: &[ConfigDef], old_bits: &[u64], old_texts: &[String], new: &[ConfigDef]) -> (Vec<u64>, Vec<String>) {
    let by_name: std::collections::HashMap<&str, usize> = old
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name.as_str(), i))
        .collect();
    new.iter()
        .map(|d| match by_name.get(d.name.as_str()) {
            Some(&i) => {
                (old_bits.get(i).copied().unwrap_or(d.default.to_bits()), old_texts.get(i).cloned().unwrap_or_else(|| d.text.clone()))
            }
            None => (d.default.to_bits(), d.text.clone()),
        })
        .unzip()
}

/// The content in force switched from `old` to `new` (`content::set`): the game's values follow
/// their settings by name, so a join into a world whose packages add a setting reads every
/// other setting (the player's name, the keys) where it was (chiacraft, phase 6).
pub(crate) fn content_switched(old: &crate::content::Content, new: &crate::content::Content) {
    let (old_defs, new_defs) = (&old.game.configs, &new.game.configs);
    // Mods' handles read the ids of the content in force: a content built earlier comes back
    // with its own (building another wrote theirs into the same cells).
    for &(cell, id) in &new.game.config_cells {
        crate::registry::write_cell(cell, id);
    }
    if old_defs.len() == new_defs.len() && old_defs.iter().zip(new_defs).all(|(a, b)| a.name == b.name) {
        return;
    }
    if VALUES.load(Ordering::Acquire).is_null() {
        // Nothing read yet: the first read lays the table out for the content then in force.
        return;
    }
    let old_bits: Vec<u64> = values().iter().map(|v| v.load(Ordering::Relaxed)).collect();
    let mut texts = TEXTS.write().unwrap();
    let (bits, new_texts) = rekeyed(old_defs, &old_bits, &texts, new_defs);
    let table: &'static mut Vec<AtomicU64> = Box::leak(Box::new(bits.into_iter().map(AtomicU64::new).collect()));
    VALUES.store(table, Ordering::Release);
    *texts = new_texts;
    drop(texts);
    // What this run and a remote server set are kept by id: follow the names there too.
    let move_id = |id: u32| {
        let name = &old_defs.get(id as usize)?.name;
        new.game.catalog.find(ek::CONFIG, name)
    };
    for list in [&OVERRIDES, &FROM_SERVER] {
        let mut l = list.lock().unwrap();
        *l = l
            .drain(..)
            .filter_map(|(id, now, saved)| Some((move_id(id)?, now, saved)))
            .collect();
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// A server's own values of the settings it decides (chiacraft). The values above are the game's:
/// its player's settings and, while playing, the server's synced ones. A world kept running while
/// its player visits another must not take that world's rules, so each server keeps its synced
/// values here, read and written on its threads ([`for_thread`]).
pub struct ServerValues(Vec<AtomicU64>);

thread_local! {
    static SERVER: std::cell::RefCell<Option<std::sync::Arc<ServerValues>>> = const { std::cell::RefCell::new(None) };
}

/// The game's values as they are now, for a server to keep as its own.
pub fn server_values() -> std::sync::Arc<ServerValues> {
    std::sync::Arc::new(ServerValues(
        values()
            .iter()
            .map(|v| AtomicU64::new(v.load(Ordering::Relaxed)))
            .collect(),
    ))
}

/// The values of the server this game's player is playing in, when it runs in this process:
/// the synced settings the game changes (a mod, the settings screen) go to it too, or the host's
/// changes would never reach the world or its other players. None while on a remote server or
/// visiting another world (a visited world's rules must not reach home).
static PLAYING: Mutex<Option<std::sync::Arc<ServerValues>>> = Mutex::new(None);

/// The player is now in the world whose server keeps `v` (None: no world run here).
pub fn playing_in(v: Option<std::sync::Arc<ServerValues>>) {
    *PLAYING.lock().unwrap() = v;
}

/// This thread reads and writes the synced settings in `v` from now on (`None`: the game's).
pub fn for_thread(v: Option<std::sync::Arc<ServerValues>>) {
    SERVER.with(|s| *s.borrow_mut() = v);
}

/// This thread's server values, if it is a server's.
pub fn thread_values() -> Option<std::sync::Arc<ServerValues>> {
    SERVER.with(|s| s.borrow().clone())
}

/// Runs `f` with `v` as this thread's server values, then puts back what was there.
pub fn with<R>(v: std::sync::Arc<ServerValues>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<std::sync::Arc<ServerValues>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SERVER.with(|s| *s.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(SERVER.with(|s| s.borrow_mut().replace(v)));
    f()
}

/// The server's slot for setting `id` if this is a server's thread and the server decides it.
fn server_slot<R>(id: u32, f: impl FnOnce(&AtomicU64) -> R) -> Option<R> {
    SERVER.with(|s| {
        let s = s.borrow();
        let v = s.as_ref()?;
        if !def(id)?.synced() {
            return None;
        }
        v.0.get(id as usize).map(f)
    })
}

fn def(id: u32) -> Option<&'static ConfigDef> {
    content().game.configs.get(id as usize)
}

pub fn get(id: u32) -> f64 {
    if let Some(v) = server_slot(id, |s| f64::from_bits(s.load(Ordering::Relaxed))) {
        return v;
    }
    values()
        .get(id as usize)
        .map_or(0.0, |v| f64::from_bits(v.load(Ordering::Relaxed)))
}

pub fn text(id: u32) -> String {
    TEXTS
        .read()
        .unwrap()
        .get(id as usize)
        .cloned()
        .unwrap_or_default()
}

/// Changes so far; compare with an earlier value to see whether anything was set.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Says so when `v` lies outside setting `d`'s range and is clamped into it (a script's `--config`,
/// `set_config` or compare pin: 11-28, two A/Bs ran a clamped pin unseen).
fn warn_clamped(d: &ConfigDef, v: f64) {
    let (lo, hi) = match d.kind {
        ck::BOOL | ck::TEXT => return,
        ck::CHOICE => (0.0, d.choices.len().saturating_sub(1) as f64),
        _ => (d.min.min(d.max), d.max.max(d.min)),
    };
    if v.is_finite() && (v < lo - 1e-9 || v > hi + 1e-9) {
        log::warn!("config {}: {v} is outside its range {lo} to {hi}, using {}", d.name, d.fit(v));
    }
}

/// Sets a value without saving (server values arriving, loading files).
pub fn put(id: u32, v: f64) {
    if let Some(d) = def(id) {
        warn_clamped(d, v);
    }
    if let Some(d) = def(id)
        && server_slot(id, |s| s.store(d.fit(v).to_bits(), Ordering::Relaxed)).is_some()
    {
        return;
    }
    if let (Some(slot), Some(d)) = (values().get(id as usize), def(id)) {
        let bits = d.fit(v).to_bits();
        if slot.swap(bits, Ordering::Relaxed) != bits {
            GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        if d.synced()
            && let Some(server) = PLAYING.lock().unwrap().as_ref()
            && let Some(s) = server.0.get(id as usize)
        {
            s.store(bits, Ordering::Relaxed);
        }
    }
}

pub fn put_text(id: u32, v: &str) {
    let mut t = TEXTS.write().unwrap();
    if let Some(slot) = t.get_mut(id as usize).filter(|s| s.as_str() != v) {
        *slot = v.to_string();
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Sets a value and saves it where its scope keeps it (a world's are saved with the world).
pub fn set(id: u32, v: f64) {
    if held_for_run(id) {
        return;
    }
    put(id, v);
    save_of(id);
}

pub fn set_text(id: u32, v: &str) {
    if held_for_run(id) {
        return;
    }
    put_text(id, v);
    save_of(id);
}

/// Whether `id` was set for this run (`override_for_run`): it keeps that value however it is
/// changed after. The test kit put back vsync, a view of 12 and no shader pack when each test
/// began, so every lag bench (11-04) ran with vsync on, `--view 8` at 12 and without the pack,
/// whatever its `--no-vsync`, `--view` or `--config` said.
pub(crate) fn held_for_run(id: u32) -> bool {
    let held = OVERRIDES.lock().unwrap().iter().any(|o| o.0 == id);
    if held {
        log::debug!("config {}: kept as set for this run", def(id).map_or("?", |d| d.name.as_str()));
    }
    held
}

/// chiacraft: every setting as it stands now (name, value as the file writes it, and whether a
/// launch option holds it for the run, `held_for_run`), for the run manifest (`chiacraft::manifest`).
pub fn snapshot() -> Vec<(String, String, bool)> {
    let held: Vec<u32> = OVERRIDES.lock().unwrap().iter().map(|o| o.0).collect();
    content()
        .game
        .configs
        .iter()
        .enumerate()
        .map(|(id, d)| (d.name.clone(), shown(id as u32), held.contains(&(id as u32))))
        .collect()
}

fn save_of(id: u32) {
    let (Some(dir), Some(d)) = (RUN_DIR.get(), def(id)) else { return };
    if let (Some((ns, _)), false) = (d.name.split_once(':'), d.scope == scope::WORLD) {
        save(dir, ns);
    }
}

pub fn by_name(name: &str) -> Option<u32> {
    content().game.catalog.find(ek::CONFIG, name)
}

/// chiacraft: [`by_name`], None while no content is frozen (unit tests of code that reads its
/// switches, which then take their defaults).
pub fn try_by_name(name: &str) -> Option<u32> {
    crate::content::try_content()?
        .game
        .catalog
        .find(ek::CONFIG, name)
}

pub fn automated() -> bool {
    AUTOMATED.load(Ordering::Relaxed)
}

pub fn set_automated(on: bool) {
    AUTOMATED.store(on, Ordering::Relaxed);
}

/// A value for this run only (`--view`, `--no-vsync`, `--config`), as the file writes it; it
/// holds for the run (`held_for_run`).
pub fn override_for_run(name: &str, value: &str) {
    let Some(id) = by_name(name) else {
        log::warn!("config {name}: no such setting, --config {name}={value} ignored");
        return;
    };
    let saved = shown(id);
    if !put_value(id, value) {
        log::warn!("config {name}: cannot read '{value}', --config ignored");
    }
    let now = shown(id);
    OVERRIDES.lock().unwrap().push((id, now, saved));
}

/// A value the server decides, in force while connected and not written to this player's file.
pub fn put_from_server(id: u32, v: f64) {
    let saved = shown(id);
    put(id, v);
    let now = shown(id);
    if now != saved {
        let mut server = FROM_SERVER.lock().unwrap();
        // A later value from the server: what the file should keep is still the first one's.
        let saved = server
            .iter()
            .position(|o| o.0 == id)
            .map_or(saved, |i| server.remove(i).2);
        server.push((id, now, saved));
    }
}

/// Off a remote server: what it decided is over, the player's own settings are back.
pub fn left_server(run_dir: &Path) {
    FROM_SERVER.lock().unwrap().clear();
    load(run_dir);
}

/// A value as its file writes it.
fn shown(id: u32) -> String {
    match def(id) {
        Some(d) if d.kind == ck::TEXT => text(id),
        Some(d) => d.show(get(id)),
        None => String::new(),
    }
}

/// Puts a value written as text; false if it does not fit the setting.
fn put_value(id: u32, v: &str) -> bool {
    let Some(d) = def(id) else { return false };
    if d.kind == ck::TEXT {
        put_text(id, v.trim());
        return true;
    }
    match d.parse(v) {
        Some(n) => {
            put(id, n);
            true
        }
        None => false,
    }
}

/// A value read back from a saved file for setting `d`: one outside its range (an older game's,
/// written before the range changed) is its default, not the nearest end. chiacraft (12-02):
/// `core:render_scale = 0`, the 4 Nov "Auto", was clamped to 0.25 and drew Ronald's game at a
/// quarter of its pixels. None if the text is no value of it at all.
fn saved_value(d: &ConfigDef, v: &str) -> Option<f64> {
    let n = d.parse(v)?;
    match d.read(v) {
        Some(n) => Some(n),
        None => {
            log::warn!("config {}: saved {n} is outside its range {} to {}, using its default {}", d.name, d.min, d.max, d.show(d.default));
            Some(d.default)
        }
    }
}

/// `put_value` for a saved file's line (`saved_value`).
fn put_saved(id: u32, v: &str) -> bool {
    let Some(d) = def(id) else { return false };
    if d.kind == ck::TEXT {
        return put_value(id, v);
    }
    match saved_value(d, v) {
        Some(n) => {
            put(id, n);
            true
        }
        None => false,
    }
}

/// Every setting back to its default, then each namespace's `config/<ns>.txt` (not the world's);
/// missing lines keep their defaults, unknown or bad ones are reported.
pub fn load(run_dir: &Path) {
    let _ = RUN_DIR.set(run_dir.to_path_buf());
    let c = content();
    {
        let mut t = TEXTS.write().unwrap();
        *t = c.game.configs.iter().map(|d| d.text.clone()).collect();
    }
    for (id, d) in c.game.configs.iter().enumerate() {
        put(id as u32, d.default);
    }
    let mut namespaces: Vec<&str> = c
        .game
        .configs
        .iter()
        .filter_map(|d| d.name.split_once(':').map(|x| x.0))
        .collect();
    namespaces.dedup();
    for ns in namespaces {
        let Ok(src) = std::fs::read_to_string(file(run_dir, false, ns)) else { continue };
        for (_, k, v) in crate::kv::pairs(&src) {
            let name = format!("{ns}:{k}");
            match by_name(&name).filter(|&id| c.game.configs[id as usize].scope != scope::WORLD) {
                Some(id) => {
                    if !put_saved(id, v) {
                        let d = &c.game.configs[id as usize];
                        log::warn!("config {name}: cannot use '{}', keeping {}", v.trim(), d.show(d.default));
                    }
                }
                None => log::warn!("config/{ns}.txt: no setting {}", k.trim()),
            }
        }
    }
    for (id, value, _) in OVERRIDES.lock().unwrap().iter() {
        put_value(*id, value);
    }
}

fn file(run_dir: &Path, automated: bool, ns: &str) -> std::path::PathBuf {
    let dir = if automated { run_dir.join("test-config") } else { crate::paths::config(run_dir) };
    dir.join(format!("{ns}.txt"))
}

/// Writes a namespace's settings, every one of them so players see what exists.
pub fn save(run_dir: &Path, ns: &str) {
    let c = content();
    let (overrides, server) = (OVERRIDES.lock().unwrap().clone(), FROM_SERVER.lock().unwrap().clone());
    let mut out = String::new();
    for (id, d) in c
        .game
        .configs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.scope != scope::WORLD)
    {
        let Some(key) = d.name.strip_prefix(ns).and_then(|k| k.strip_prefix(':')) else { continue };
        let kept = |list: &[(u32, String, String)], now: String| {
            list.iter()
                .find(|o| o.0 == id as u32 && o.1 == now)
                .map_or(now.clone(), |o| o.2.clone())
        };
        let value = kept(&overrides, kept(&server, shown(id as u32)));
        out.push_str(&format!("{key} = {value}\n"));
    }
    let path = file(run_dir, AUTOMATED.load(Ordering::Relaxed), ns);
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    if let Err(e) = std::fs::write(&path, out) {
        log::error!("saving {}: {e}", path.display());
    }
}

/// Values of the settings the server decides, for its players.
pub fn synced() -> Vec<(u32, f64)> {
    content()
        .game
        .configs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.synced() && d.kind != ck::TEXT)
        .map(|(i, _)| (i as u32, get(i as u32)))
        .collect()
}

/// A world's settings as it saves them.
pub fn world_values() -> Vec<(String, f64)> {
    content()
        .game
        .configs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.scope == scope::WORLD)
        .map(|(i, d)| (d.name.clone(), get(i as u32)))
        .collect()
}

/// Opening a world: its settings as it saved them, defaults for the rest.
pub fn load_world(saved: &[(String, f64)]) {
    for (id, d) in content()
        .game
        .configs
        .iter()
        .enumerate()
        .filter(|(_, d)| d.scope == scope::WORLD)
    {
        put(
            id as u32,
            saved
                .iter()
                .find(|s| s.0 == d.name)
                .map_or(d.default, |s| s.1),
        );
    }
    // A world rule set for the run (`--config core:mob_spawning=0`) holds in the worlds it opens
    // too: the world's own value came after it, and the hold (`held_for_run`) then refused the
    // script's `/rule core:mob_spawning 0`, so monsters spawned in every look on the PC (11-04).
    for (id, value, _) in OVERRIDES.lock().unwrap().iter() {
        if def(*id).is_some_and(|d| d.scope == scope::WORLD) {
            put_value(*id, value);
        }
    }
}

/// Settings the engine itself reads: the client's options, world rules, and
/// a binding per key (`core:key.<action>`, from `keys`: action and default key); each sound
/// category adds its volume (`volume`).
pub fn engine_configs(keys: &[(String, String)]) -> Vec<RawEntry> {
    use weft_abi::comp::config as c;
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "Player".into());
    // A phone's GPU spends most of its time on distant terrain's triangles and on pixels.
    let phone = cfg!(target_os = "android");
    let mut out = vec![
        volume("core:volume_master").set(c::ORDER, -1),
        string("core:language", &crate::settings::system_language()),
        number("core:gui_scale", ck::INT, 0.0, 0.0, 16.0, 1.0),
        // The world drawn at this part of the screen's size and stretched over it; the interface
        // stays sharp. What a phone's GPU needs, most of its time going to pixels.
        number("core:render_scale", ck::FLOAT, if phone { 0.6 } else { 1.0 }, 0.25, 1.0, 0.05),
        number("core:view_distance", ck::INT, 12.0, 2.0, 64.0, 1.0),
        // Distant terrain beyond the view (`client::lod`), in cubes; 0 off.
        number("core:lod_distance", ck::INT, if phone { 32.0 } else { 256.0 }, 0.0, 1_048_576.0, 16.0).tag("config.logarithmic"),
        // Quality maps to a target cell size of 24 / quality render pixels.
        number("core:lod_detail", ck::FLOAT, if phone { 2.0 } else { 4.0 }, 1.0, 4.0, 0.5),
        // chiacraft (lod-ab, 12-02): far tiles picked for the window's pixels, not the world's
        // (`core:render_scale`, an upscaler): at 0.25 the budget was 1/16th, 512-block tiles swapping
        // in the distance (`client::lod::screen`). 0 = before.
        number("core:lod_screen_size", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: far tiles' cells from every saved column in them (`client::lod::merge`), not
        // only the one at their middle; off for A/B against the upstream draw.
        number("core:lod_merge", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab step 2): merged far cells know trees (`client::lod::merge::crown`): a
        // crown hides its trunk, lone trunks and thin crowns go, coarse crowns reach the ground.
        // Off: trees merged as any block, as before. Far tiles made again on a change.
        number("core:lod_crowns", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farrec, 12-07): far tiles' draw records made in chunks on their own small pool and joined
        // per run without the global sort (`client::world_render::FarChunk`); off: all on the frame thread.
        // The same records in the same order either way.
        number("core:far_records_parallel", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farhelp, 12-08): that parallel work on `frame_par`, the frame thread working with its helpers
        // and never asleep; off: on the `far_records` pool, the frame asleep until it is done (woke 10-40 ms late
        // with meshing on every core, cold 20x). The same records either way.
        number("core:far_frame_helpers", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (horizon-nojoin, 12-08): the horizon run's result over a channel, the frame never joining its
        // thread (off: joined, as before; the join waited for the thread to exit, 11-49 ms, cT2). Same result.
        number("core:horizon_no_join", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (prehelp, 12-08): the world draw's near cull, run counts and writes on `frame_par` as the far
        // work is (off: on the global pool, the frame asleep until done). The same draws either way.
        number("core:near_frame_helpers", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10): the world draw's translucent sort on the frame thread (on); off: rayon's
        // parallel sort, whose join waited on the global pool when it passed 2000 records.
        number("core:trans_sort_frame", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (prehelp, 12-08): the frame thread at the highest priority, above the global pool's meshing,
        // which shares its "above normal" and starved its serial shadow lists 19 ms in a frame (moPA1); off:
        // above normal, as before.
        number("core:frame_thread_highest", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (noboost, 12-08; Windows): the process's dynamic priority boosts off, so the global pool's woken
        // meshing threads never tie the frame's threads (`crate::priority_boost`); off: Windows' boosts, as before.
        number("core:priority_boost_off", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-gpu-table, 12-08): settled far tiles drawn from a table on the GPU, their draws made by
        // `far_cull.wgsl` (`client::far_table`); off: every far tile's records made by the CPU, as before. On by
        // default since 12-08 (Ronald via Manager: its la1 route films passed, fgtla). `core:far_gpu_table_check` (debug): both, the GPU's not drawn,
        // their per-bucket counts compared in the log.
        number("core:far_gpu_table", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:far_gpu_table_check", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (no-draw-count proof, 12-08; debug): draw as a GPU without draw counts does (a phone): every
        // indirect group capped at what its slot's culling wrote last time (`capped_draws`), the cubes' and the far
        // table's, on a GPU that has them; the records left out are counted (`capped draws missed`).
        number("core:debug_no_draw_count", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (farrec2, 12-07): far tiles' cover test (`covered_columns`, `fades_settled`) kept per tile and
        // asked again only over the mask columns that changed; `core:far_cover_check` (debug) runs both and
        // logs where they differ.
        number("core:far_cover_cache", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:far_cover_check", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (farkept, 12-07): a far tile's draw records kept while its inputs stay the same, the camera
        // offset added at the write (off until measured); and the Hi-Z give-up count of the `lod` log line made
        // every frame (on, as before) or only with `core:gpu_probes`.
        number("core:far_records_kept", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:far_giveup_probe", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farwater-depth, 12-06): far water carries its depth over the ground and draws the
        // bed under it lit as near water's (`client::lod::water_depth`); off: one flat colour, as before.
        // Far tiles made after a change only (set at launch, far cache cleared, for an A/B).
        number("core:far_water_depth", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farwater-beds, 12-06): an imported world's lakes and seas drawn as water over their
        // saved bed (`client::lod::water_beds`); off: as the terrain formula says, as before.
        number("core:far_water_beds", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-water-match, 12-08): far water mixed over the far ground drawn under it
        // (the world's copy before the see-through pass), that ground lit as the water above leaves
        // it, as near water over its bed; 0: opaque over one sand colour, as before; 2: the CPU
        // tiles' ground, already lit by the water over it, not darkened a second time (the default since
        // fw2 12-08: far vs cubes 1.9 / 3.5 levels off where 1 was 8.5 / 7.5, 9 darker). Live.
        number("core:far_water_behind", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // chiacraft (far-water-match, 12-08): checks only, 1 far and near water in its path's colour,
        // 2 water as grey by its depth to what lies under it, 3 no water, the ground under it in its
        // path's hue (`world.wgsl` `water_debug`, `ground_debug`). Live.
        number("core:far_water_debug", ck::INT, 0.0, 0.0, 3.0, 1.0),
        // chiacraft (far-water-match, 12-08): far sea tops by a biome border mix the two waters' tints
        // (`client::lod::water_blend_of`), as the cubes blend theirs; off: one biome's a cell, a hard
        // step between two seas' colours. Far tiles made after a change (far cache cleared, for an A/B).
        number("core:far_water_blend", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-water-corners, 12-11): GPU-made far tiles' water tops tinted at each corner by
        // its own sample's water, blended across the cell, not one colour a cell (hard straight steps by
        // a biome border). Live with or without the base pack.
        number("core:far_water_corners", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-glass, 12-09): a far tile's windows (glass, stained glass) mixed toward the dim
        // room behind them by their texels' alpha, as the cubes draw them, not opaque and fully lit
        // (the cathedral's rose window a bright blob until its cubes came). Live; 0: as before.
        number("core:far_glass_dark", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign stage 2, 12-10): a near far tile's glass and stained glass drawn
        // see-through, blended over the room and the land behind as the cubes draw them, not as opaque
        // walls (the cathedral's rose window). Far tiles made after a change (in the far cache's key);
        // 0 (default until tested): as before.
        number("core:far_glass_see", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (far-relief, 12-09): a level-0 far tile's buildings shaded at their faces' corners
        // by their own blocks beside them, as the cubes are, not by the ground's height alone (which
        // left every face above the ground unshaded: a facade flat and light until its cubes came).
        // Far tiles made after a change (it is in the far cache's key); 0: as before.
        number("core:far_span_ao", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-09, reports/lod-handover-redesign-1209.md): the far tile to cube
        // handover redesign, one key a part so test arms switch any part off. Part L, far faces lit like
        // cubes: a master switch over `core:lod_import_float`, `core:far_span_ao`, `core:lod_canopy_level`
        // and far-glass-cut (0: all of them off at once, their own keys untouched; far tiles made after a
        // change, as each is in the far cache's key).
        number("core:ho_look", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Part R, the handover ring: where cubes give way to far tiles (`lod_fade`, its 32-block dither
        // band `core:cube_fade_band`) is pulled in with speed, as Distant Horizons' near clip: the whole
        // reach at 10 blocks a second or less, this share of it at 100 or more (1: always the whole
        // reach, as before). Live.
        number("core:ho_ring", ck::FLOAT, 0.35, 0.1, 1.0, 0.05),
        // How fast the ring moves, blocks a second: in (the camera speeding up) and out (slowing down),
        // so the band sweeps and no column switches in one frame. Live.
        number("core:ho_ring_in", ck::INT, 160.0, 10.0, 2000.0, 10.0),
        number("core:ho_ring_out", ck::INT, 60.0, 10.0, 2000.0, 10.0),
        // chiacraft (lod-redesign, 12-10, part R): with the ring on, a far tile is made one column a cell
        // (its structures a box a column, for the cubes to stand in front) only inside the ring's least
        // radius, not the cubes' whole load reach: between them the ring draws no cubes, and the one-column
        // tiles stood as a bed of nails (the laptop's grey pole field). Far tiles made after a change.
        // On by default since 12-10 (decided); 0: as before.
        number("core:ho_cells_past_ring", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Part F, one fade rule: every far path dithers a fading tile alike (`fs_lod_open` too), the
        // horizon cull takes only tiles done fading as occluders, and the far draw list is remade while
        // first fades run so they finish. 0: as before. Live.
        number("core:ho_fades", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign part G, 12-09): a column's first meshes are uploaded together, past
        // the upload budget, once every cube of it here has one (`Running::column_uploads`), not one
        // cube at a time (trees near the camera built up over frames). On by default since 12-12: the DF pair
        // filled and framed the same, and HC (tfHC0/1, 5090) showed no memory cost (defaults peaked highest).
        number("core:ho_column", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (part G): the longest a column's first meshes wait for the rest of it (ms).
        number("core:ho_column_ms", ck::INT, 250.0, 0.0, 2000.0, 50.0),
        // chiacraft (part G): at most this many whole columns uploaded a frame (0: all that are ready).
        number("core:ho_column_cap", ck::INT, 0.0, 0.0, 4096.0, 1.0),
        // chiacraft (lod-redesign, 12-10): part G's whole-column uploads stop for the frame once they took this many ms
        // (a column started finishes); 0: no limit. One frame took 8.9 ms for 47 columns (HCCbw).
        number("core:ho_column_frame_ms", ck::FLOAT, 2.0, 0.0, 20.0, 0.5),
        // chiacraft (ringbudget, 12-03): the share of the far-tile memory the selection fills, in quads,
        // before the block ring (`core:lod_block_ring`) splits no further (`client::lod::ring_share`).
        number("core:lod_ring_share", ck::FLOAT, 0.75, 0.3, 1.0, 0.05),
        // chiacraft (lod-ab step 2b): far leaf boxes tinted from the live biome table, as the cubes
        // (`client::lod::leaf_table`; seasons, `base:mc_leaf_colours`); off, the content's own muted
        // colour baked into the tile, as before. Far tiles made again on a change.
        number("core:lod_leaf_table", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farcost C1, 12-04): a far block part's faces alike along a row drawn as one
        // (`client::lod::box_runs`: a run of up to 16 cells in the box record); off, one a cell, as
        // before. The same picture with fewer quads. Far tiles made again on a change.
        number("core:lod_box_runs", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (worldpass, 12-05): faces touching a far leaf block (drawn whole, no cut-out
        // texels) left out of the finest far tiles (`client::lod::add_structures`): the faces
        // between leaves the cubes' fancy leaves keep. The same picture with fewer quads; off, kept
        // as before. Far tiles made again on a change.
        number("core:lod_cull_filled", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (worldpass, 12-05): level-1 far tiles (cells two blocks wide) past the cubes'
        // reach drawn in merged cells (`client::lod::add_cells`, as levels 2 and up) instead of
        // block by block: fewer quads, a coarser picture there. Off as made; a preset may take it
        // on Ronald's word. Far tiles made again on a change.
        number("core:lod_cells_l1", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (far-thin, 12-10): a thin block (a pane, bars, a fence, a rod: its boxes cover
        // under half its footprint) in a merged far cell is drawn as its own boxes scaled into the
        // cell, not a whole cell; a model of many boxes keeps its largest, not one box around them
        // (`client::lod::far_thin`). Off: as before. Far tiles made again on a change.
        number("core:far_thin", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: MB of saved far columns held in memory, the rest paged to a swap file
        // (`server::lod_store`); 0 holds them all. Taken when a world's columns arrive.
        number("core:lod_memory", ck::INT, if phone { 128.0 } else { 512.0 }, 0.0, 16384.0, 64.0),
        // chiacraft: the far ground's look for shader packs (`Globals.extra.w`'s top byte), bits:
        // 1 small plants thin out, 2 block-scale shading softens, 4 textures give way to their
        // average colour, all with distance (Ronald, 11-06: all three). Default 1 since 11-27 (Ronald):
        // bits 2 and 4 lit far cliffs' sun-turned faces and smoothed their textures where Bliss
        // doesn't (gap table sb2: mean dE 11.2 -> 10.1, coast_east 14.5 -> 6.8).
        number("core:far_look", ck::INT, 1.0, 0.0, 255.0, 1.0),
        // How a world drawn smaller than the window (`core:render_scale`) is scaled up: 0 bilinear,
        // 1 FSR 1's edge-adaptive upscale (`easu` in common.wgsl), 2 Snapdragon GSR 1 (`gsr`). Live.
        number("core:upscaler", ck::INT, 0.0, 0.0, 2.0, 1.0),
        // The GPU, as the renderer found it (`Backend::device_*`), for mods to read: put at start,
        // never saved by a player (the base game's first quality preset, Research round 19, 7).
        string("core:gpu_name", ""),
        number("core:gpu_class", ck::INT, 0.0, 0.0, 3.0, 1.0),
        number("core:gpu_memory_mb", ck::INT, 0.0, 0.0, 1.0e7, 1.0),
        // 1 when the GPU can trace rays (`Backend::ray_query`): `core:rt_shadows` then works.
        number("core:gpu_ray_query", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // The renderer's upscaler (`Backend::upscaler`), put at start like the GPU's: its name, its
        // modes and models as bits (`UpscalerInfo`), Ray Reconstruction, DLSS 5, frame generation.
        string("core:gpu_dlss", ""),
        number("core:gpu_dlss_modes", ck::INT, 0.0, 0.0, 1.0e9, 1.0),
        number("core:gpu_dlss_models", ck::INT, 0.0, 0.0, 4.3e9, 1.0),
        number("core:gpu_dlss_rr", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:gpu_dlss_rr_models", ck::INT, 0.0, 0.0, 4.3e9, 1.0),
        number("core:gpu_dlss5", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:gpu_frame_gen", ck::INT, 0.0, 0.0, 8.0, 1.0),
        // Why frame generation doesn't run here (empty when it does), NVIDIA Reflex's low latency
        // (1 where the upscaler has it), and the PC latency Reflex measured (ms, 0 none; updated live).
        string("core:gpu_frame_gen_why", ""),
        number("core:gpu_reflex", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:gpu_latency_ms", ck::FLOAT, 0.0, 0.0, 1000.0, 0.1),
        // Blocks clouds float above where their dimension puts them.
        number("core:cloud_height", ck::INT, 0.0, 0.0, 512.0, 16.0),
        number("core:cloud_distance", ck::INT, if phone { 2048.0 } else { 6144.0 }, 0.0, 32768.0, 16.0).tag("config.logarithmic"),
        number("core:cloud_impostor_distance", ck::INT, if phone { 1024.0 } else { 2048.0 }, 256.0, 16384.0, 16.0)
            .tag("config.logarithmic"),
        // Sun shadows, for shader packs that draw them: 0 off, 1 the near map only (80 blocks
        // about the player), 2 near and far (400). The maps' size in texels: 1024, 2048 or 4096.
        number("core:shadows", ck::INT, 2.0, 0.0, 2.0, 1.0),
        number("core:shadow_size", ck::INT, 2048.0, 1024.0, 4096.0, 1024.0),
        // chiacraft (Bliss parity): the near map bent toward the player, 128 blocks each way, its
        // texels about 14 times finer at the feet (Bliss's distortion), where the pack asks for it
        // (`pack.cfg` shadow_warp); 0 the flat 80 blocks.
        number("core:shadow_warp", ck::INT, 1.0, 0.0, 1.0, 1.0),
        // chiacraft (ultra-look): the near map's reach to each side (blocks) where a pack trusts it
        // further than the 128 (80 flat) as made: 0 as made, a larger number widens it (base keeps it
        // at its sun shadows' reach, `look_shadow_reach`). Its texels grow with it.
        number("core:shadow_reach", ck::INT, 0.0, 0.0, 512.0, 16.0),
        // The far shadow map's reach to each side (blocks): 0 auto, 2000 with the HDR world (at no
        // measurable cost, more far hills and crowns shadowed: Far view, 11-05) and 400 without
        // (today's look as made); a number sets it (`client::prepare_shadows`).
        number("core:shadow_far", ck::INT, 0.0, 0.0, 2400.0, 100.0),
        // chiacraft (lod-ab, 11-28): distant trees (the forest impostors) cast into the far map too,
        // each turned to the sun, and a pack past its shadows' reach reads that map
        // (`scene.shadow_far.z` 2): the floor between far trees in their shade, as the near
        // trees' is. On (11-29, pk15: 0.25 ms at the 5090's pk2n poses, the GPU alone); 0 casts
        // only the far land, as made.
        number("core:shadow_far_trees", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (shadow-mid, 12-03): a mid cascade between the near map and the far one, 400
        // blocks to each side, cubes only, kept between frames as the far map is
        // (`chiacraft::shadow_mid`): the forest floor past the near map's reach shaded in texels of
        // 0.39 blocks (`core:shadow_mid_size` 2048; 4096: 0.2) instead of the far map's block.
        // On by default at 2048 (Ronald via Manager, 12-03: "On at 2048"; +0.13 ms GPU on the 5090,
        // 16 MB); off on a phone, whose shadow budget is the near map's.
        number("core:shadow_mid", ck::BOOL, if phone { 0.0 } else { 1.0 }, 0.0, 1.0, 0.0),
        number("core:shadow_mid_size", ck::INT, 2048.0, 1024.0, 4096.0, 1024.0),
        // Sun and moon shadows traced through the scene instead of the shadow maps, on a GPU with
        // ray queries (Vulkan's; not the Mac or phones): ultra, off unless chosen.
        // 2: their soft edges from more rays a pixel (with TAA; about three times the cost).
        number("core:rt_shadows", ck::INT, 0.0, 0.0, 2.0, 1.0),
        // Reflections traced through the scene on smooth surfaces (water, glass, polished stone,
        // metals: their LabPBR maps), in place of the screen's; same GPUs.
        number("core:rt_reflections", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Path traced lighting over the traced scene (reports/Path tracing plan.md; M0: the sun and
        // one bounce on the terrain, with a shader pack that has `pathtrace.wgsl`); its debug views
        // (0 the picture, 1 albedo, 2 normals, 3 direct light, 4 the bounce, 5 the specular light, 6 the radiance cache, 7 the picture with a line where tracing ends; 8-12 timing only: the trace stopped after its primary test, the sun, the bounce, with no specular ray, before any ray, without the air's haze; 14 the block light, 15 the traced block lights seen/hidden, 17-18 plain's sky share and sun, 19 the lamps' own light under `core:pt_emissive`, 20 the draws its reservoir stands for under `core:pt_restir`, 21 which of a drawn lamp's tests pass, 22 the G-buffer's material: F0, smoothness, traced reflection, 23 the radiance cache's reach: bounce hits held, missed, or out to the sky, 24 the picture with the cache unread, 25 where the lamp drawn came from: fresh, last frame's, a near pixel's, and whether it was seen, 26 the night's sky share the pack's night blue takes (grey, white all sky), 27 how open a face's sky is: the lightmap's sky light, whether the bounce ray got out, the reflection's `open`, 28 the face's subsurface: its RTX Remix `_sss` colour, magenta where only LabPBR `_s` blue makes it subsurface, black none), 30 the surface's world position and 31 its face's normal, raw, for `core:pt_probe`, 32 the white furnace: every surface white under a sky of 1 and no other light, so every pixel's light must read 1, 33 the cosine-weighted integral of the sky a missed ray reads (`pt_sky_miss`) over the face's half-sphere, by a fixed quadrature: what view 17's traced sky must average to on an open face; 34-36 the sun's part of the world's light, the lightmap's sky part taken out of it, the open sky's, at a quarter).
        number("core:path_traced", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:pt_debug", ck::INT, 0.0, 0.0, 36.0, 1.0),
        // chiacraft (rt-accuracy): frames to average the path tracer's linear output over into
        // `pt_probe_<n>.bin` beside the shots (`world_render::rt::pt_probe_frames`); back to 0 when
        // written. Scripts only: the physical-correctness scenes' numbers.
        number("core:pt_probe", ck::INT, 0.0, 0.0, 4096.0, 1.0),
        // chiacraft: path tracing lit with vanilla's math (texture x tint x face shade x the
        // lightmap's curve, no grade, no haze), its sky level the traced sky's share and the sun's
        // shadow: what tracing adds over vanilla, for the stage-1 compare (checks, no menu row).
        number("core:pt_plain", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft: with tracing off on a GPU that can trace, the traced world shader and the path
        // tracer compiled behind at start into the pipeline cache, so switching tracing on later
        // takes about a second instead of minutes (pt-compile step 3). Costs CPU at start, not
        // frame time; off as made.
        number("core:rt_prewarm", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft: how strongly the traced block lights shine (stage 2 of the Remix match: light
        // from the lamp itself, falling off with distance, in place of the lightmap's block light);
        // 0 the lightmap's block light, only shadowed. Live.
        number("core:pt_emissive", ck::FLOAT, 1.0, 0.0, 4.0, 0.25),
        // chiacraft: with it, the surface the bounce meets is lit by the lamps as traced too (one
        // more shadow ray a pixel): a fire's light off the walls fills the room. Live.
        number("core:pt_bounce_lights", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: the lamps' draws reused (ReSTIR): each pixel keeps the light it drew and its
        // weight, and merges last frame's and two neighbours' before its one shadow ray; less noise
        // with many lamps for the same rays. Live.
        number("core:pt_restir", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: the reuse keeps a lamp its surface can't see at weight 0 (visibility reuse),
        // so only lamps that light something carry on to the next frame and the neighbours. For
        // A/B against the plain reuse. Live.
        number("core:pt_restir_vis", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: the reuse reads last frame's reservoirs where the surface was then (the
        // camera's motion), not at the same pixel, so a moving view keeps its lamps. For A/B. Live.
        number("core:pt_restir_motion", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: a near pixel's reused lamp draws count only where the chosen lamp is seen
        // from its surface (one shadow ray each): the reuse no longer darkens a cluttered room.
        // For A/B. Live.
        number("core:pt_restir_bias", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: the lamps' light capped per draw at its most for a surface (1, the fire's hue
        // kept, s2c) or only past 8 times that (0, fireflies only): a draw that stands for a room's
        // whole unshadowed light was clipped where most listed lamps are hidden. For A/B. Live.
        number("core:pt_nee_sample_cap", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: the lamps' reuse from near pixels (spatial) and from last frame's at this pixel
        // (temporal), each on its own. The spatial reuse is off until it is rebuilt: uncapped it came
        // out at 2.7 times no reuse, then drifted, and with the caps the storeroom settled at a
        // quarter of none (d13-d19, eye held); the temporal alone is within 9 % of none uncapped
        // and nearer the uncapped light than none with the caps (d19). Live.
        number("core:pt_restir_spatial", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        number("core:pt_restir_temporal", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft: a lamps' reservoir kept at weight 0 by the same ray (to the lamp's middle) that
        // counts it for its neighbours, not by the light's own ray to a point on the lamp: the two
        // disagreed in penumbras and the reuse settled dark (d13, d14). It changed nothing (d15): off
        // (one more shadow ray a pixel), for A/B and the spatial reuse's rebuild. Live.
        number("core:pt_restir_vis_det", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // chiacraft: a lamps' reservoir's draws count only where the chosen lamp is in its cube's
        // list (each cube lists its own 48): counted across a cube's edge, the spatial reuse settled
        // the storeroom at a sixth of no reuse (d16). It changed nothing (d18): off (a list scan a
        // reservoir), for A/B and the spatial reuse's rebuild. Live.
        number("core:pt_restir_lists", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // chiacraft: each draw of the lamps' light capped at 1.25 times the lightmap's block light
        // there (`pt_nee_near_cap`); 0 uncapped. For A/B (d18: the reuse's halves differ). Live.
        // Off as made since pt-resume's ptr_9 (12-05): with the pack's Remix-style lamp glow on, the cap
        // clipped the braziers' fire (d87) and held the amethyst's purple to the lightmap's warm.
        number("core:pt_nee_near_cap", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // chiacraft: the traced lamps' levels times this, to 15 at most, their hue kept (Remix gap
        // row 8: Remix's emissives light by their material, not Minecraft's levels; the demo's
        // amethyst, level 5 here, lights the storeroom's walls). 1 as made: Minecraft's levels.
        // Above 1 the light lists reach as far as the raised levels and the tracer lights past the
        // lightmap's own reach, without the caps near the lightmap's block light. For A/B. Live.
        number("core:pt_lamp_reach", ck::FLOAT, 1.0, 1.0, 3.0, 0.25),
        // chiacraft: the surface each bounce meets fills its own cell of the radiance cache from one
        // more ray, so the light past one bounce (the sun's off the floor, a fire's off the walls)
        // reaches surfaces the eye doesn't see: 0 off, 1 from one pixel in 16 a frame, 2 one in 4
        // (the Max and Ultra presets). Live.
        number("core:pt_cache_fill", ck::INT, 1.0, 0.0, 2.0, 1.0),
        // How the path tracer's light is denoised (`denoise::Denoiser`) where Ray Reconstruction
        // doesn't do it: 0 not at all (raw, for checks), 1 ours (SVGF-like), live.
        number("core:pt_denoiser", ck::INT, 1.0, 0.0, 1.0, 1.0),
        // Its tuning (checks only, no menu row): how far light may differ between joined texels
        // (standard deviations) and its à-trous steps, live.
        number("core:pt_dn_phi", ck::FLOAT, 1.0, 0.25, 16.0, 0.25),
        number("core:pt_dn_steps", ck::INT, 4.0, 1.0, 5.0, 1.0),
        // Its debug views (checks only): 0 none, 1-6 (`denoise.wgsl` `dn_debug_view`).
        number("core:pt_dn_debug", ck::INT, 0.0, 0.0, 6.0, 1.0),
        // chiacraft: our soft clouds (`client::soft_clouds`), on unless a look test turns them off
        // (stage 1/2 like-for-like shots; kept until the A/B against upstream's clouds).
        number("core:soft_clouds", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (clear-air, 12-08, Ronald: "turn of fog and clouds for testing"): test switches
        // so comparison runs show the land itself, on as made. `core:test_clouds` 0: no clouds of
        // any kind (block, soft, the pack's layers) and no cloud shadows. `core:test_fog` 0: no
        // distance fog or haze over the land, pack on (its option 190) or off; a liquid's or a
        // block's own fog round the eye stay (`client::environment`), and with the pack a sunless
        // dimension's fog. Clouds off also takes the rain's veil (its reach is the clouds').
        number("core:test_clouds", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:test_fog", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: the soft clouds' trace size, pixels each way per trace pixel (2 half, as Bliss's
        // CLOUDS_QUALITY; 4 a quarter, as before 11-25, 1 full): at a quarter, with their own
        // history, they came out about half as sharp as Bliss's (lkcb1).
        // Trace plus resolve GPU time in ms. Zero keeps the configured resolution.
        number("core:cloud_budget_ms", ck::FLOAT, 0.0, 0.0, 12.0, 0.1),
        number("core:cloud_res", ck::INT, 2.0, 1.0, 4.0, 1.0),
        // chiacraft: the pack's pass before TAA (its one fog's march) at full size (1, as made and in every
        // preset) or half each way (2), brought up by depth (`Post`, effects-cost 12-05).
        number("core:fog_res", ck::INT, 1.0, 1.0, 2.0, 1.0),
        // chiacraft (memory-leaks, 12-06): empty mesh pool pages (64 MB each) kept a pool before the rest are
        // given back, one a frame (`WorldRenderer::release_empty_pages`); -1 keeps every page, as before (A/B).
        number("core:mesh_spare_pages", ck::INT, 2.0, -1.0, 16.0, 1.0),
        // chiacraft: leaves as Minecraft's fancy leaves, the faces between them drawn and shaded
        // as its smooth light does (`client::mesher`), their smaller mips darkened as its are
        // (`assets::dark_leaf_mips`). On by default since 12-04: off, a leaf block near the eye
        // showed its far side through its cut-outs as a pale empty box (Bliss draws them).
        number("core:mc_leaves", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: fast leaves, leaf cubes drawn opaque with their holes filled
        // (`app::api::fast_leaves`); base's Phone preset turns it on (Mali-G52, 12-05).
        number("core:fast_leaves", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft: how far from the player blocks show their far particles (`abi::comp::AMBIENT_FAR`,
        // a campfire's smoke), in blocks; 0 none. Vanilla's campfire smoke shows at any distance.
        number("core:far_particles", ck::INT, 256.0, 0.0, 1024.0, 16.0),
        // chiacraft (new-settings, 12-05; Ronald: entity draw distance, particle amount, rain and
        // snow density): the client's own. Entities past `core:entity_send_distance` never reach it.
        number("core:entity_distance", ck::INT, 160.0, 32.0, 256.0, 16.0),
        // The share of each particle burst spawned (`client::particles::spawn`): 1 all, 0.5
        // decreased, 0.25 minimal.
        number("core:particles", ck::FLOAT, 1.0, 0.25, 1.0, 0.25),
        // The share of rain and snow columns drawn (`client::weather`), the same ones always.
        number("core:weather_density", ck::FLOAT, 1.0, 0.25, 1.0, 0.25),
        // Texture filtering (12-05): the block textures' sampler, made when the renderer starts.
        // Anisotropy 1 none (8 before it was a setting); mip levels below full size, 5 all.
        number("core:anisotropy", ck::INT, 8.0, 1.0, 16.0, 1.0),
        number("core:mip_levels", ck::INT, 5.0, 0.0, 5.0, 1.0),
        // chiacraft: the Minecraft look (base's Graphics row): the plain look as vanilla 1.21.1 draws
        // it (`app::api::mc_look`). Base turns the shader pack off with it.
        number("core:mc_look", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft: cutout textures' smaller mips keep the full size's coverage at the alpha test
        // (`assets::coverage_mips`): 0 off (plain averages), 1 plants and vines (not leaves), 2 leaves
        // too. Read when textures load. Off as made: on the PC A/B (mm13c, the demo's nave with its
        // cave vines at 50-100 blocks and the cherry grove) 1 and 2 thinned the far strands by 1-3
        // points of cover and changed nothing else to the eye.
        number("core:alpha_coverage", ck::INT, 0.0, 0.0, 2.0, 1.0),
        // The soft clouds' shadow on the land (with the HDR world; `client::cloud_shadow`).
        number("core:cloud_shadows", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Vanilla's: in GUI pixels, and percent of the dark behind the text.
        number("core:chat_width", ck::INT, 320.0, 40.0, 1000.0, 1.0),
        number("core:chat_height", ck::INT, 180.0, 20.0, 1000.0, 1.0),
        number("core:chat_height_closed", ck::INT, 110.0, 20.0, 1000.0, 1.0),
        number("core:chat_opacity", ck::INT, 50.0, 0.0, 100.0, 1.0),
        number("core:chat_visibility", ck::CHOICE, 0.0, 0.0, 2.0, 0.0)
            .set(c::CHOICES, ["all", "system", "hidden"].map(String::from).to_vec()),
        number("core:vsync", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:fps_limit", ck::INT, 0.0, 0.0, 500.0, 5.0),
        // Taken at the next start; the others are tried if it can't run.
        number("core:renderer", ck::CHOICE, 0.0, 0.0, 1.0, 0.0).set(c::CHOICES, ["vulkan", "wgpu"].map(String::from).to_vec()),
        number("core:fullscreen", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (phone-cpu-terrain 12-06): off on Android. On the Infinix X6725 (Mali-G57 MP1)
        // the GPU's cube batches were ~42 ms compute passes every ~0.6 s in flight, on a GPU already
        // full: with the CPU making them, a 20 blocks/s flight's p95 went ~90 -> 66 ms, p99 ~124 ->
        // 94-103 ms, the static poses' p50 the same, the ground there as soon (IDEAS 74).
        number("core:terrain_gpu", ck::BOOL, if cfg!(target_os = "android") { 0.0 } else { 1.0 }, 0.0, 1.0, 0.0),
        number("core:terrain_check", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (far-g4a): CPU landforms' heights (`Landform::custom_batch`) asked a near cube
        // column's or a distant tile's points in one call (on), or one call a point (off): the same
        // heights, for A/B (`server::terrain::Feature::heights_at`).
        number("core:custom_batch", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: GPU terrain works each cube column's columns out once per batch (on), or once
        // per cube as Weft does (off): the same blocks, for A/B (`terrain_gpu`).
        number("core:terrain_columns", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft: occlusion culling tests the box a cube's faces take, not the whole cube (the
        // same picture, fewer draws), and reads the depth pyramid one level finer: off for A/B.
        number("core:tight_cull", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:hiz_finer", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:client_visibility", ck::INT, 0.0, 0.0, 2.0, 1.0),
        number("core:fov", ck::FLOAT, 70.0, 30.0, 110.0, 1.0),
        // How much sprinting, flying and speed widen the view, as vanilla's FOV effects.
        number("core:fov_effects", ck::FLOAT, 1.0, 0.0, 1.0, 0.0),
        // Off, the view doesn't bob walking; the hand and what it holds still do.
        number("core:camera_bob", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:sensitivity", ck::FLOAT, 1.0, 0.01, 3.0, 0.01),
        number("core:brightness", ck::FLOAT, 0.5, 0.0, 1.0, 0.0),
        number("core:debug_groups", ck::INT, u32::MAX as f64, 0.0, u32::MAX as f64, 1.0),
        number("core:advanced_tooltips", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:invert_y", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Buttons and steering for fingers (`touch`), on where the screen is the only input.
        number("core:touch_controls", ck::BOOL, cfg!(target_os = "android") as u8 as f64, 0.0, 1.0, 0.0),
        // chiacraft (phone-controls, 12-04): the touch controls' buzz and how see-through they are.
        number("core:touch_haptics", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:touch_opacity", ck::INT, 80.0, 20.0, 100.0, 5.0),
        number("core:auto_jump", ck::BOOL, cfg!(target_os = "android") as u8 as f64, 0.0, 1.0, 0.0),
        string("core:debug_lines", ""),
        string("core:name", &user),
        string("core:relays", ""),
        // chiacraft (phase 4): the Chia network DIDs are read from (`off`, `testnet11`; mainnet
        // only once Ronald says yes), own full nodes instead of the DNS introducers (`host:port`,
        // comma separated), and DID sponsors' addresses, tried in order.
        string("core:chain", "testnet11"),
        string("core:chain_peers", ""),
        // Ours: testnet11, run on Ronald's Mac from a throwaway wallet while we test (HANDOFF.md,
        // "Our DID sponsor").
        string("core:sponsors", "d468728d7e0e3f417c822af6e87ff924c0adbdeeb89a3c0f2d0745b2de40a792"),
        // chiacraft (phase 5): what listing a world locks, in mojos (0.0001 TXCH; the game spends
        // only on testnet11). Taken back by delisting.
        number("core:listing_deposit", ck::INT, 100_000_000.0, 1.0, 1e15, 1.0),
        // chiacraft (phase 5): a fee a listing may pay, in mojos, for a busy testnet11 to take it
        // in sooner; the game spends only on testnet11. None by default: a wallet holding only
        // a sponsor's small gift has no coin for the deposit and a fee of 0.00005 TXCH, and
        // couldn't list at all (Tester 2, 11-05); with none a listing took 17 blocks (207 s).
        number("core:listing_fee", ck::INT, 0.0, 0.0, 1e12, 1.0),
        // Where others reach this game by address; forward it, TCP and UDP.
        number("core:server_port", ck::INT, 27182.0, 1.0, 65535.0, 1.0),
        // A test setting, on no screen (Ronald, 11-04: "Yes, relay-only test"): every connection goes
        // through the relay, never a direct path, to see joins work over the internet from one
        // home network (`--config core:net_relay_only=true`; `net: path to` then reads `relay`).
        number("core:net_relay_only", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        string("core:resource_packs", ""),
        string("core:shader_pack", ""),
        number("core:mob_spawning", ck::BOOL, 1.0, 0.0, 1.0, 0.0).set(c::SCOPE, scope::WORLD),
        // chiacraft: the world signs an achievement credential for each player who earns one.
        number("core:sign_achievements", ck::BOOL, 1.0, 0.0, 1.0, 0.0).set(c::SCOPE, scope::WORLD),
        // chiacraft: the owner's game commits each day's achievements to the chain (one spend from
        // the owner's wallet a day); off unless the owner turns it on.
        number("core:anchor_achievements", ck::BOOL, 0.0, 0.0, 1.0, 0.0).set(c::SCOPE, scope::WORLD),
        rule("core:mob_spawn_limit", ck::INT, 0.0, 0.0, 1_000_000.0),
        number("core:simulation_distance", ck::INT, 8.0, 2.0, 64.0, 1.0).set(c::SCOPE, scope::WORLD),
        // chiacraft (fast-flight-server): simulated cubes a client generates the same are not sent
        // to it (its own copy stays); off sends them all, as upstream (A/B).
        number("core:skip_generated_cubes", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (import-edge-send, 12-10): in an imported world formula cubes are sent, never
        // skipped as the client's own (it makes none there); 0 = skipped as before.
        number("core:import_send_formula", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (import-edge-guess, 12-10): in an imported world the client still makes the
        // columns outside every saved index region (past the edge); 0 = none, as before.
        number("core:import_edge_guess", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-trees-past-import, 12-10): in an imported world our far trees stand past the
        // import's edge (outside its saved index regions), as the cubes' there do; 0 = none, as before.
        number("core:far_trees_past_import", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-trees-past-import, 12-10): the far forests' atlases are baked again with the
        // biome colours (the seasons) only once a colour they take has moved by this much (8-bit, any
        // channel) since the last bake. Before, any change of the table rebaked every atlas, and in an
        // imported world it is told every second (506 atlases in hv8full, 250-700 ms a bake, all run).
        // 0 or 1 = any move of a colour they take.
        number("core:forest_rebake_step", ck::INT, 2.0, 0.0, 32.0, 1.0),
        // chiacraft (fast-flight-server): flying faster than this (blocks a second) in creative or
        // spectator, the server simulates only the cubes right round the player; 0: never (A/B).
        number("core:fast_flight_speed", ck::INT, 40.0, 0.0, 1000.0, 1.0),
        // Entities are sent to players within this many blocks (at most the simulation
        // distance); their moves every tick within a third of it, every 2nd within two
        // thirds, every 4th beyond.
        number("core:entity_send_distance", ck::INT, 96.0, 16.0, 1024.0, 16.0).set(c::SCOPE, scope::WORLD),
        // Entities with no player this near tick their mods and paths only once in
        // `core:inactive_entity_interval` ticks; 0: all tick every tick.
        number("core:entity_activation_distance", ck::INT, 48.0, 0.0, 512.0, 16.0).set(c::SCOPE, scope::WORLD),
        number("core:inactive_entity_interval", ck::INT, 20.0, 1.0, 200.0, 1.0).set(c::SCOPE, scope::WORLD),
        // Most cubes mods' tickets keep loaded with no player near (`Host::force_load`).
        number("core:max_forced_cubes", ck::INT, 4096.0, 0.0, 1048576.0, 1.0).set(c::SCOPE, scope::WORLD),
        // chiacraft: off by default, as before upstream 86aad52d0: the hand and held item in view.
        number("core:first_person_model", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:show_avatars", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:skin_model", ck::CHOICE, 0.0, 0.0, 1.0, 0.0).set(c::CHOICES, ["classic", "slim"].map(String::from).to_vec()),
        number("core:occlusion_culling", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Off, what is behind the camera is drawn too: for shaders that bend the world around.
        number("core:frustum_culling", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Screen effects' half-size parts (`post_low`); off, every effect at full size, as before.
        number("core:post_low", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // The world drawn in 16-bit float (linear light past 1) with the screen effects after it and
        // the picture finished in one last pass (chiacraft, the HDR world); read at start. On by
        // default so a fresh install's first start shows the game's look (Ronald 11-24: the look
        // always on; a mod's first-start settings come after the engine has read this one).
        number("core:hdr_world", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Anti-aliasing: 0 off, 1 temporal (`post::Post`: the world drawn a fraction of a pixel
        // aside each frame and gathered over frames by where each pixel was, the motion image), 2
        // temporal from the camera alone (no motion image: cheaper on phones' tiled GPUs; leaves and
        // mobs left to the clipping). Read at start, as the world's pipelines then draw the motion
        // image too (1). On by default (Ronald, 11-06: "Yes, on by default"): 1, and 2 on a phone,
        // whose tiled GPU the motion image cost a third of its world pass.
        number("core:aa", ck::INT, if cfg!(target_os = "android") { 2.0 } else { 1.0 }, 0.0, 2.0, 1.0),
        // Temporal anti-aliasing: the least share of each new frame (0.1: about ten gathered;
        // less, smoother and slower to follow), live.
        number("core:taa_blend", ck::FLOAT, 0.1, 0.03, 0.5, 0.01),
        // DLSS, the renderer's temporal upscaler, in anti-aliasing's place (`weft_render::UpscaleMode`;
        // not `core:upscaler`, the spatial filter under a render scale): 0 off, 1 DLAA, 2 Quality,
        // 3 Balanced, 4 Performance, 5 Ultra Performance. Live; only where the renderer has it (the
        // `streamline` build on Windows with NVIDIA's files; `core:gpu_dlss*` say what runs), else off.
        number("core:dlss", ck::INT, 0.0, 0.0, 5.0, 1.0),
        // Its model for each mode (the upscaler's own numbers, `UpscalerInfo::models`; DLSS: 0
        // NVIDIA's pick, 5-6 E-F the CNN models, 10-13 J-M the transformer ones), live. 13 (M, the
        // newest transformer) by default (Ronald via Planner, 11-06: M clean where E dithered the
        // leaves); an upscaler without it uses its own default.
        number("core:dlss_model_dlaa", ck::INT, 13.0, 0.0, 31.0, 1.0),
        number("core:dlss_model_quality", ck::INT, 13.0, 0.0, 31.0, 1.0),
        number("core:dlss_model_balanced", ck::INT, 13.0, 0.0, 31.0, 1.0),
        number("core:dlss_model_performance", ck::INT, 13.0, 0.0, 31.0, 1.0),
        number("core:dlss_model_ultra_performance", ck::INT, 13.0, 0.0, 31.0, 1.0),
        // Ray Reconstruction (denoising with the upscaling, at the mode's sizes) and its model
        // (DLSS: 0 default, 4-6 D-F), live.
        number("core:dlss_rr", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:dlss_rr_model", ck::INT, 0.0, 0.0, 31.0, 1.0),
        // DLSS 5's neural rendering over the upscaled picture (not public yet: never runs), live.
        number("core:dlss5", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // NVIDIA Reflex's low latency (`Backend::set_low_latency`): 0 off, 1 on, 2 on with boost
        // (the GPU kept clocked up). Live; only where the upscaler has it (`core:gpu_reflex`).
        number("core:reflex", ck::INT, 1.0, 0.0, 2.0, 1.0),
        // Named GPU timestamps inside the parts (`Cmd::Probe`, `diag::probe`): a bench line then
        // also lists each one's ms (the path tracer's passes, the upscaler). Live; off by default.
        number("core:gpu_probes", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // Optional invasive breakdown: CPU terrain traversal and scissored sky draws.
        number("core:gpu_probe_split", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Spatial order is chosen at tile upload. The water switch is live.
        number("core:far_spatial", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:water_specialize", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:rc_reuse_cells", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Finer visibility inside dense, rigid terrain runs on indirect-count backends.
        number("core:far_clusters", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Choose tighter packed bounds for dense ground at tile upload.
        number("core:far_cluster_detail", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Test the actual rotating forest bounds against the current frustum.
        number("core:far_forest_bounds", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Refine ambiguous depth cells for settled terrain only.
        number("core:far_hiz_refine", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // The opaque and cutout cubes' depth laid first while the world's shader traces, so it
        // shades (and traces) each of their pixels once (`WorldRenderer::depth_prepass`). The same
        // picture. Live; on by default, 0 to compare.
        number("core:depth_prepass", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // The pack's frame look (`client::frame_look`) drawn again only when what it reads changed:
        // at once on a jump, else every few frames while things move, and kept while they stand
        // (sky-on-change, 12-05). The same picture. Live; on by default, 0 to compare.
        number("core:frame_look_keep", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // Entities hidden behind what the screen showed a few frames ago (the depth pyramid's
        // read-back, `world_render::hiz_cpu`) neither posed nor drawn; with sun shadows they still
        // cast theirs (entity-cull, 12-06). The same picture. Live; on by default, 0 to compare.
        number("core:entity_occlusion", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // chiacraft (farcost, 12-04): distant terrain's depth laid first, before the world's pass, so
        // its pixels are shaded once each: far hills drew over each other with the pack's whole far
        // light (hv7imp at Medium, 1080p: flat far pixels took 80-90% off distant terrain's share of
        // the world pass). The same picture. Live; where the pack has `fs_lod_depth` (not on a phone,
        // whose tiled GPU removes hidden pixels itself): 0 off, 1 (default) on, 2 on while it is the
        // faster (`LodPrepassAuto`, experimental: its timing tries dipped the laptop's 1% lows, and in
        // a cave, the far land hidden, the extra depth pass can cost the laptop's 3060 up to 3.5 ms;
        // the Manager 12-04: ship on, auto opt-in, a cheaper signal later). Since prepass-cost (12-05) 2 tries
        // only the tiles in the cubes' mask; the open and end tiles are always laid (they never lost, pp1).
        number("core:lod_prepass", ck::INT, 1.0, 0.0, 2.0, 1.0),
        // chiacraft (far-ground-draw, 12-07): the near cubes' opaque and cutout depth laid in the depth
        // prepass while the world is rastered too (`core:depth_prepass` lays it only while it traces),
        // before the far ground's: far ground behind the near cubes then fails the depth test early
        // instead of filling, and the cubes shade each pixel once (cutouts alpha-test in it, as
        // `fs_cutout` cuts). The same picture; 3060 Medium pw1b frame 21.2 -> 17.3 ms. 0 off (no extra
        // pipelines), 1 laid, 2 its pipelines made but not laid (for a live A/B against 1). On by default
        // on desktop Vulkan/DX12 (Windows, Linux); off on Apple (Metal) and Android, whose tile GPUs hide
        // surfaces themselves and often lose on a geometry prepass, until measured there. Its pipelines are made with the world shader: turning it on or off composes that
        // again, behind (`WorldRenderer::prepass_switch`).
        number(
            "core:prepass_cubes",
            ck::INT,
            if cfg!(any(target_os = "android", target_vendor = "apple")) { 0.0 } else { 1.0 },
            0.0,
            2.0,
            1.0,
        ),
        // DLSS frame generation, where the GPU has it (`core:gpu_frame_gen`, an RTX 40 or 50 on
        // Windows): on by default. Not read yet: its present path isn't built (`core:gpu_frame_gen_why`).
        number("core:frame_gen", ck::BOOL, 1.0, 0.0, 1.0, 1.0),
        // A stand-in upscaler that only scales the picture up, for checking the upscaler's path
        // where the renderer has none (the Linux PC); read at start.
        number("core:upscale_standin", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (a22-fixes, 12-05): every sampler in the form Arm's Mali keeps compact (the
        // same address mode on U, V and W, no anisotropy, max LOD unclamped; Arm's GPU Best
        // Practices, "Buffers and textures"): on on phones, off elsewhere (the desktop's
        // anisotropy kept); read at start. A debug setting, no menu row. Only where textures are
        // paged (no descriptor indexing): a bindless phone keeps anisotropy (phone-samplers, 12-06).
        number("core:compact_samplers", ck::BOOL, if cfg!(target_os = "android") { 1.0 } else { 0.0 }, 0.0, 1.0, 1.0),
        // chiacraft (a22-fixes): the block page where textures are paged (no descriptor indexing:
        // the Galaxy A22): block textures in one array, read through one binding. Off, as since
        // 63268318d (the A22's frames ~276 ms with it, against 55); on to time it again. Read at
        // start; a debug setting, no menu row.
        number("core:block_page", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // chiacraft (a22-fixes): surface pre-rotation (Android's guide "Handle device orientation
        // with Vulkan pre-rotation"): 0 off; 1 on, a phone held sideways drawing turned into a
        // swapchain the screen's own way round, so the compositor need not turn every frame; 2
        // on with 90° and 270° swapped; 3 a check on any machine (drawn upside down into an
        // upright window, captures turned back: a shot must match one with 0). Off until the
        // Galaxy A22 has shown it; read at start; a debug setting, no menu row.
        number("core:pre_rotate", ck::INT, 0.0, 0.0, 3.0, 1.0),
        // chiacraft (phone-passes 12-06): the swapchain's images, 0 the surface's least + 1 (as
        // before), else that many where the surface allows; for frame pacing on phones. Read at
        // start; a debug setting, no menu row.
        number("core:swapchain_images", ck::INT, 0.0, 0.0, 5.0, 1.0),
        // chiacraft (host-alloc, 12-07): count the Vulkan driver's own CPU memory through
        // allocation callbacks, logged every 5 s as `vk host memory:` (a diagnostic, off; read at
        // start; no menu row).
        number("core:vk_host_alloc", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (host-alloc, 12-07): mimalloc's purge delay 0 for the whole run, freed memory
        // back to the system at once (Windows only, off until an alone run shows no frame cost;
        // read at start; no menu row). rf2 (12-11): 2, a diagnostic, never back to the system (purge
        // delay -1): RF5's purge at once ended the stalls after the let-go; this checks they are
        // the purge's alone.
        number("core:alloc_purge", ck::INT, 0.0, 0.0, 2.0, 1.0),
        // chiacraft (rf2, 12-11): who allocates and frees in play: every 10 s the bytes freed and
        // allocated by thread name and size, and where some frees of 4 MB or more came from (a
        // diagnostic, off; read at start; no menu row).
        number("core:churn_probe", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (rf2, 12-11): a thread that sleeps 1 ms at a time logs each wake-up late past its
        // usual by 12 ms ("stall watchdog"): a stall of the whole process, against one of the frame
        // thread alone (a diagnostic, off; read at start; no menu row).
        number("core:stall_watchdog", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (rf2, 12-11): the saved far land's big frees (`lod let go`) on one long-lived thread,
        // 16,384 items at a time with a 2 ms rest and the heap's free pages handed back between, not all
        // at once on a thread each (off until proven; no menu row).
        number("core:lod_let_go_paced", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (rf2, 12-11): index regions let go near the players kept (emptied, their memory
        // kept) for the next regions read, up to the near ring's peak, instead of freed (`lod_pool`);
        // a 10 s commit line (`lod pool:`) with it (on since the fold, 12-11: RF14/RF14b; no menu row).
        number("core:lod_region_pool", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf2): seconds a region pool sits unused before it gives its memory back, a piece
        // a second (0: never; no menu row).
        number("core:lod_region_pool_trim_s", ck::INT, 60.0, 0.0, 3600.0, 1.0),
        // chiacraft (rf2, 12-11): buffers made and freed on every frame or job kept for the next (the
        // near reader's run files, the horizon cull's scratch, a tile's land tables), each bounded
        // to its usual use (`reuse`; on since the fold, 12-11: RF14/RF14b; read live; no menu row).
        number("core:alloc_reuse", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf2, 12-11): the horizon cull's runs on one long-lived thread, not a thread made and
        // ended for each (most frames in 20x flight) (on since the fold, 12-11: RF10b; read live; no menu row).
        number("core:horizon_worker", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf13, 12-11): the far fades' morph grids: a grid's own cells read from its tile's ground,
        // the group's index made only when needed (`morph_fast`), and bursts of 32 or more shared with frame helpers
        // (`morph_par`) (on since the fold, 12-11: RF13; read live; no menu row; the same grids).
        number("core:morph_fast", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:morph_par", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lc1, 12-11): a "lod pick flips" line every 10 s: picks that changed the wanted set,
        // tiles in and out, A-B-A flips, the cap's range (a diagnostic; off; no menu row).
        number("core:pick_flip_probe", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (cap1, 12-11): under `core:lod_drop_covered`, a split charged its children less the parent only
        // where both of the last two picks let the parent go (off until proven; read live; no menu row).
        number("core:drop_damp", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (rs1, 12-11): under `core:lod_drop_covered`, a refused far upload keeps every ancestor of the
        // refused tile from being let go for 10 s (off until proven; read live; no menu row).
        number("core:refused_keeps_parent", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (nu1, 12-11): the frame's staging is made ready before the near cube uploads, so their writes
        // are staged once, not copied into lists of their own first (off until proven; read live; no menu row).
        number("core:near_stage_first", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (nu1, 12-11): near re-meshes of cubes already drawn go to the front of the budgeted uploads,
        // their old mesh shown till then. Edits and first meshes still go at once.
        number("core:near_remesh_budget", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (nu1, 12-11): a "near uploads" line for each near upload part past 5 ms: meshes, from
        // batches, first meshes, faces, quads, MB, take and upload ms (a diagnostic; off; no menu row).
        number("core:near_probe", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (nu1, 12-11): 1 hashes each finished cube mesh on its worker and counts uploads whose mesh is
        // the one drawn already (the "mesh marks" line); 2 also skips those uploads (off until proven; read live;
        // no menu row).
        number("core:remesh_same", ck::INT, 0.0, 0.0, 2.0, 0.0),
        // chiacraft (nu1, 12-11): the neighbours a loading cube relights on the server are sent whole as before but
        // not as an edit, so a client doesn't hold the whole loading round to show it at once (off until proven;
        // read live; no menu row).
        number("core:load_light_quiet", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (jh1, 12-11): under `core:purge_paced`, a forced purge every 25 ms for 25 s after a world opens
        // (WD1a: it also purged the saved-LOD rebuild's working memory; off; read live; no menu row).
        number("core:join_pump", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (wd1, 12-11): each slow frame line adds the far let-gos and pool gives of the 3 s before
        // and mimalloc's purged bytes since its last reading (a diagnostic; off; no menu row).
        number("core:stall_probe", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Windows can decommit hundreds of MB on the frame thread after a region
        // unload. Use the background worker's ~32 MB steps and purge tail there.
        // This implies lod_let_go_paced. The separate join_pump stays opt-in.
        number("core:purge_paced", ck::BOOL, if cfg!(windows) { 1.0 } else { 0.0 }, 0.0, 1.0, 0.0),
        // A check of the path tracer's denoiser on today's frame, before the path tracer exists
        // (`denoise::test_on`; checks only, no menu row): today's picture as the albedo, a noisy light.
        number("core:pt_denoise_test", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // DLSS 5's strength (its intensity control), live.
        number("core:dlss5_intensity", ck::FLOAT, 0.5, 0.0, 1.0, 0.05),
        // The HDR world's bloom (chiacraft): 0 none, 1 a pyramid of 4 levels, 2 of 6 (wider glow);
        // live. Without the HDR world the pack's own bloom effect glows as before.
        number("core:bloom", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // chiacraft: a second bloom pyramid beside the first, whose first level the pack may
        // threshold (its down passes have `Pass::low` 1), its widest level given to the effects in
        // `Pass::spare`'s bits from 1 up (+ 1): RTX Remix's bloom for the pack's Remix grade
        // (`base:look_remix_grade`; Remix gap row 33), which keeps only light past a threshold
        // before it blurs. The first pyramid, the exposure and the look's own bloom stay as they
        // are. 0 off (as made); live.
        number("core:bloom_remix", ck::BOOL, 0.0, 0.0, 1.0, 1.0),
        // The mist as a volume read by every surface (`client::froxels`); off, each walks it. 2 (ultra,
        // not held to the Mac's budget): cells a quarter of the pixels each way instead of an eighth.
        number("core:froxels", ck::INT, 1.0, 0.0, 2.0, 1.0),
        // The ground's height about the camera for packs (`client::ground_map`; chiacraft's mist
        // banks turn it on with them), live.
        number("core:ground_map", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Experimental local diffuse light for raster shader packs. No preset enables it.
        number("core:radiance_cascades", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Opt-in compute solver, with the CPU path as reference and fallback.
        number("core:rc_gpu", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        number("core:radiance_distance", ck::INT, 17.0, 9.0, 33.0, 4.0),
        // chiacraft (lod-ab 11-29, fast flight; no page, for A/B runs): far tiles asked nearest first,
        // and tiles not made yet split on the height envelope (`client::lod`), live.
        number("core:lod_near_first", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // The cube disc drawn by far tiles until the cubes cover it (`client::lod` `hide_covered`), live.
        number("core:lod_hide_cover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-leaves): an imported world's distant columns stand on their own ground (the
        // highest block that shows and isn't a trunk) where the formula's is higher (`server::lod_tops`); off as before.
        number("core:lod_import_ground", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-float, 12-09): and a thin stack over air there (a flower head, a cap, a
        // lantern) isn't that ground but stands on it (`server::lod_tops` `imported_ground`); off as before.
        number("core:lod_import_float", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-09, PIL): and a stack of built or grown things standing on natural ground
        // (a giant flower's head on its stem on the grass, a cap on a stem not named a trunk, a house)
        // stands on that ground as spans in its own blocks' colours, not as ground of its top block's
        // colour down to its neighbours' (the garden's pillars at 20x). With `core:lod_import_float`.
        number("core:lod_natural_ground", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10, N1b): a thin terracotta (sandstone, ore) stack over known air with a build
        // right under it floats whatever the gap, not only over 8 (a concrete tower's mushroom cap stood as the
        // ground, a box in its colour to the land). Soil or rock over a build stays. In the saved far index's key.
        number("core:far_cap_float", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10, the rose window): the spans a stored far column keeps, 8 (as before)
        // to 32. A column through a window crosses more touching runs than 8 and its panes joined into one
        // bar of one colour. The far index is made again after a change. 16 by default since 12-10 (the rose
        // drawn round; the spc pair: memory, mesh time and frames as at 8, 3% more saved spans).
        number("core:far_max_spans", ck::INT, 16.0, 8.0, 32.0, 8.0),
        // chiacraft (lod-redesign, 12-10): the runs a cube column keeps in the world's run files, 6 (as before)
        // to 32. Written when cubes are saved or imported, so set it at the import and keep it for that world.
        number("core:far_max_runs", ck::INT, 6.0, 6.0, 32.0, 2.0),
        // chiacraft (lod-redesign, 12-10): a far column over its span budget joins neighbours of one block
        // first, and only then a run of another block (0: the smallest gap, as before). Far index key.
        number("core:far_span_join_same", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10; far-float's probe keys, no page, for runs): every imported column within
        // `core:lod_float_probe_r` blocks of x, z logged twice, its ground choice with all its runs and the column as
        // stored (`server::lod_tops` `float_probe`); r 0 off.
        number("core:lod_float_probe_x", ck::INT, 0.0, -30000000.0, 30000000.0, 1.0),
        number("core:lod_float_probe_z", ck::INT, 0.0, -30000000.0, 30000000.0, 1.0),
        number("core:lod_float_probe_r", ck::INT, 0.0, 0.0, 2048.0, 1.0),
        // chiacraft (lod-redesign, 12-10): a second probe disc (`_x2`, `_z2`, `_r2`; r2 0 off), so one run
        // probes two spots.
        number("core:lod_float_probe_x2", ck::INT, 0.0, -30000000.0, 30000000.0, 1.0),
        number("core:lod_float_probe_z2", ck::INT, 0.0, -30000000.0, 30000000.0, 1.0),
        number("core:lod_float_probe_r2", ck::INT, 0.0, 0.0, 2048.0, 1.0),
        // Near cubes made nearest the view's centre now first, and jobs for places left behind
        // dropped on the way (`client::terrain` `left_behind`), live.
        number("core:cube_queue_near", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (saved-guess, 12-07): a cube the client made itself goes once the server says it
        // has its own there (`client::terrain` `In::Saved`), the far land standing in till that comes;
        // off keeps the guess drawn till then (an imported world's 20x flight: our formula's peaks).
        number("core:drop_saved_guesses", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (saved-guess near, 12-07): a wrong guess this many columns (square) from the view's
        // centre stays drawn until the server cube arrives. Native worlds also keep the inner
        // half-view where the renderer can omit far tiles entirely.
        number("core:saved_keep_near", ck::INT, 3.0, 0.0, 16.0, 1.0),
        // chiacraft (saved-guess, 12-07): how many cubes past a player's view the server tells it which
        // cubes it has saved (`server::load::send_far`), so the client doesn't make them itself first; 0 as before.
        number("core:saved_ahead", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // How far ahead (ms of the flight) the loading queues look (`client::lod::ahead`; 0: none), live.
        number("core:load_ahead_ms", ck::INT, 400.0, 0.0, 1000.0, 50.0),
        // Near GPU generation. 0 = legacy, 1 = measure proposed limits only, 2 = enforce.
        number("core:stream_admission", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // Per-frame soft cap for fast-flight bursts. Zero keeps the outstanding-job limit alone.
        number("core:stream_burst", ck::INT, 384.0, 0.0, 4096.0, 128.0),
        number("core:stream_predict", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Optional uploads only. Critical edits, first near meshes and slot invalidations bypass these.
        number("core:stream_uploads", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:stream_tint_ms", ck::FLOAT, 0.5, 0.05, 5.0, 0.05),
        number("core:stream_tint_kib", ck::INT, 256.0, 16.0, 4096.0, 16.0),
        number("core:stream_mesh_kib", ck::INT, 2048.0, 64.0, 32768.0, 64.0),
        // chiacraft (mesh-once, 12-06): a cube already drawn and marked again for a new mesh waits until
        // no mark came for this long (at most four times it), so neighbours arriving one by one
        // make one new mesh (`client::world` `settling`; 0: at once, as before), live.
        number("core:remesh_settle_ms", ck::INT, 200.0, 0.0, 2000.0, 50.0),
        // chiacraft (n1-front-edge, 12-09): a batch held whole that waits for a cube's first mesh meshes
        // its drawn cubes marked again at once, not after `core:remesh_settle_ms`: the new cubes' meshes
        // waited in it up to 800 ms and the far tile stood in for their columns ahead of a flight
        // (`client::world` `Batch::first`). 0 = as before. Read once.
        number("core:batch_first_now", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-send, 12-08): ms a server tick may spend reading a player's saved cubes
        // from storage to send them (`server::load::send_far`, at most 4096 a tick). An imported
        // world's near cubes come only this way, and the old 256 a tick (5120/s) held a 20x flight
        // to about 90 b/s of loaded ground (tfall8: pinned at the cap the whole leg, the lock held
        // 20 ms a second warm, 100 cold). 0 = 256 a tick, as before.
        number("core:far_send_ms", ck::INT, 8.0, 0.0, 40.0, 1.0),
        // chiacraft (far-send async, 12-08): those saved cubes read by three far reader threads, the
        // storage lock held only to find each (`server::load::FarAsync`), the tick only sending what
        // they read, nearest the stretch the player flies next first. 0 = read on the tick
        // (`core:far_send_ms`).
        number("core:far_send_async", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-readers, 12-08): how many far reader threads (`server::load::far_reader`), read
        // at the first far read. A pair on the 5090 (Q4) left all three in one read each for 5.4 s
        // (the volume stalled: 4 KB header reads took up to 10 s while both games wrote thousands
        // of tile-cache files), with nothing read and 2048 waiting; more threads keep reads that
        // aren't stuck going. 0 = three, as before.
        number("core:far_readers", ck::INT, 8.0, 0.0, 32.0, 1.0),
        // chiacraft (far-readers, 12-08): a test: far tile meshes still read from the run's tile cache
        // but none written to it (`client::lod::cache::Entry::store`), to see whether its thousands of
        // new files a flight stall other file reads. 0 = written, as before.
        number("core:lod_cache_no_write", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-cache-rate, 12-09): far tile meshes written to the run's tile cache by one
        // background writer at most this many a second, the newest kept when it falls behind, the rest
        // dropped (made again on a later visit): M1b found the thousands of new tile files a flight
        // writes starve the server's region opens. 64 since pair K (K0: 0 stall s, 4956 reads/s with
        // the pack off); with the pack on (the default) it is unused. 0 = each written at once, as before.
        number("core:lod_cache_write_rate", ck::INT, 64.0, 0.0, 4096.0, 16.0),
        // chiacraft (tile-pack, 12-09): the far tile cache in one pack file written behind in batches,
        // held while the camera moves fast (`client::lod::cache_pack`). 0: a new file a tile, as before.
        number("core:lod_cache_pack", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (pack-size, 12-09): the tile pack's size in MB past which it is rewritten with its
        // most recently used half (`client::lod::cache_pack::pack_max`). K1w: at 512 a warm rerun of
        // one cold tfall run (about 500 MB of tiles) found half of them dropped. 512 = as before.
        number("core:lod_cache_pack_mb", ck::INT, if cfg!(target_os = "android") { 512.0 } else { 2048.0 }, 128.0, 16384.0, 128.0),
        // chiacraft (pack-early, 12-09): in an imported world a far tile made before its saved columns
        // came is not stored and may show its place's last tile meanwhile (`client::lod` `cache_early`);
        // PP: such tiles overwrote the whole ones. 0: stored and looked up as any other, as before.
        number("core:lod_cache_early", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (pack-reload, 12-10): textures built again (a resource pack on or off) make the
        // far terrain again (`client::lod` `pack_reload`); tfall: a pack that came after it was
        // described left the far land in the old colours all run, and split the tile cache's key.
        // 0: made once a world, as before.
        number("core:lod_pack_reload", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (mod-rev, 12-10): the far terrain's signature (the tile cache's key) takes each
        // mod's revision from its content: a zip's file names, sizes and checksums, a folder mod's
        // library (`modloader::content_revision_of`). TKb3: the same mods zipped again gave another
        // revision and every cached tile stale. 0: the mod file's size and time, as before.
        number("core:lod_mods_content", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (pack-form, 12-09): a far tile made in merged cells has its own place in the tile
        // pack, beside the same tile made a column wide (`client::lod::cache::form_place`); PE: the two
        // replaced each other near the camera on the leg. 0: one place a tile, as before.
        number("core:lod_cache_form_place", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (index-keep, 12-09): the saved LOD index is keyed by the code that makes its
        // columns, not by edits to `server/lod_tops.rs`'s marked bookkeeping blocks
        // (`server::lod_tops::index_key`): an update touching only those keeps every world's index
        // (an import's rebuild took 475-514 s under load). 0: by the whole file, as before.
        number("core:lod_index_key_rules", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (tile-key, 12-09): the far tile cache is keyed by the code that shapes a tile
        // (`client::lod::cache` `TILE_CODE`: `lod.rs` without its marked selection, view and probe
        // blocks, the lod modules, `terrain_gpu.rs`, comments left out), not every byte of `lod.rs`.
        // 0: by `WEFT_LOD_MESHER`, as before.
        number("core:lod_cache_code_rules", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-readers, 12-08): far reader threads above normal priority, as the pools beside
        // them (`server::load::far_readers_above`); at normal, Windows runs a thread under busy
        // above-normal ones only on its starvation boost (about every 4 s). 0 = normal, as before.
        number("core:far_readers_above", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-readers, 12-08): the `core:load_pool` threads' priority (`server::load::load_pool`):
        // 0 below normal, as before; 1 normal; 2 above normal, as the pools beside them. A test for
        // the pairs' generation stalls (0 cubes a second while the far readers stalled).
        number("core:load_pool_priority", ck::INT, 0.0, 0.0, 2.0, 1.0),
        // chiacraft (region-ro, 12-08): a region file opened to read a cube (far readers, cube loads)
        // opens one read-only handle, its write handles at its first save (`saves::region_read_only`);
        // Defender scans every open with write access. 0: three handles, two writable, as before.
        number("core:region_read_only", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (region-flight, 12-09): a region not open is opened by one reader, the others
        // needing it waiting on that open (`saves::region_single_flight`). 0: each opens it, as before.
        number("core:region_single_flight", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (region-lru, 12-09): open region files let go least recently used first, up to
        // 1024 (256 on Android; `saves::regions_open`). 0: the oldest opened first, at most 128, as before.
        number("core:region_lru", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (region-lru, 12-09): the header threads open a region as a reader would and hand
        // it over when it has saved cubes (`saves::region_header_handover`). 0: a header-only open, as before.
        number("core:region_header_handover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // How long a far tile fades into its finer or coarser level, and far tiles thin out over
        // a column the cubes just took (`client::lod` `fade_len`; 0: switched at once), live.
        number("core:lod_fade_ms", ck::INT, 250.0, 0.0, 1000.0, 50.0),
        // chiacraft (lod-coarsen, 12-07): a coarser tile taking over from finer ones always fades
        // over them (`client::lod` `change_frontier`), also where they covered only part of it (at
        // the reach's edge, after holes): there the finer tiles and their trees went in one frame
        // (ftc10, a row of horizon trees cut to bare hills). 0 = only whole groups fade, as before.
        number("core:lod_coarsen_fade", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (partfade, 12-09): a far tile split into children covering only part of it (at the
        // reach's edge or the hide disc) fades over them; 0 = it goes in one frame and they come in from
        // the fog, as before (tfallO1's 0.4 s horizon gap).
        number("core:lod_partial_refine_fade", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-coarsen, 12-07): a fade between far tiles lasts at least this many frames
        // as well as `core:lod_fade_ms` (at 30 fps 250 ms is 7 frames). 0 = by time only.
        number("core:lod_fade_min_frames", ck::INT, 15.0, 0.0, 60.0, 1.0),
        // chiacraft (lod-morph, 12-07): a coarse far cell's ground (level 2 up) is the highest of its middle
        // column and its four corners, not its middle alone, so crests don't sink at coarse levels
        // and jump at a level change (`client::lod` `prefilter`; LOD study #5a); tiles made after.
        number("core:lod_prefilter", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10): with the prefilter, a far cell (level 2 up) whose middle lies
        // under the sea keeps its own ground, so a shore corner cannot lift it to dry land over the
        // water the finer tiles draw. Far tiles made after a change. On by default since 12-12 (Ronald, from
        // PWs_shore_sheet: rivers and lakes drawn whole on generated land, the imported world unchanged). 0: as before.
        number("core:lod_prefilter_wet", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-redesign, 12-10): a debug `load` line per far tile (level 2 up) with cells a
        // shore corner lifts over the sea, and whether they were kept wet ("far wet ..."). 0: none.
        number("core:lod_wet_log", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (near lane, 12-12): the last 32 of the far request's 256 slots kept for tiles within 256
        // blocks of the camera, asked and started first (tfCEb1: the box under the camera stood 4.9 s while
        // farther tiles held every slot). 0: as before.
        number("core:lod_near_lane", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // With lod_near_lane, also prioritize the wanted siblings of the camera tile at
        // each split. They can hold the entire near view behind a distant missing tile.
        number("core:lod_near_siblings", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (soft tp, 12-12): for 2 s after a teleport the far memory's soft limit checks every 200 ms,
        // not once a second, so a share held down at the old spot comes back as soon as it fits. 0: as before.
        number("core:lod_soft_tp", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-morph, 12-07): a far tile fading in over its parent (or out to it) slides its ground
        // from the parent's instead of swapping it at the dither (`client::lod` `morph_on`, the world
        // shaders' `lod_morph`; LOD study #5b), live.
        number("core:lod_morph", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 12-01): debug, off: far tiles shown again within 2 s of leaving (`client::lod` `flap_log`).
        number("core:lod_flap_log", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (farcost, 12-04): debug: 0 keeps the far tiles but draws none of them, live, to
        // measure what the distant terrain costs the frame (`client::lod` `hidden`).
        number("core:lod_show", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (cavecost, 12-05): which far ground kinds `core:lod_prepass` lays first, live:
        // 1 the tiles in the cubes' mask, 2 those wholly outside it, 4 those toward the end.
        number("core:lod_prepass_kinds", ck::INT, 7.0, 0.0, 7.0, 1.0),
        // chiacraft (prepass-cost, 12-06, debug, 0 off): far ground kinds left out of every pass, bits as
        // `core:lod_prepass_kinds`: perfect culling of them, the ceiling finer Hi-Z boxes could reach where they are
        // hidden (only a pose whose shot stays the same tells that).
        number("core:lod_skip_kinds", ck::INT, 0.0, 0.0, 7.0, 1.0),
        // chiacraft (far ground cull, 12-06): leave out the in-mask far ground whose every pixel the cubes
        // hide (`WorldRenderer::draw`'s `covered`), live; the picture is the same, 0 only to compare.
        number("core:lod_cull_covered", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (horizon cull, 12-06): leave out far tiles that nearer far land hides
        // (`world_render::horizon`), live: 1 on (the same picture), 0 off, 2 drawn but counted.
        number("core:lod_horizon", ck::INT, 1.0, 0.0, 2.0, 1.0),
        // chiacraft (gate-cache-probe, 12-07): a warm asks the driver's cache for each pipeline first,
        // and one found there starts without waiting for memory (`weft_render::crumb::cache_probe`),
        // live; 0: every one waits its turn as before.
        number("core:compile_cache_probe", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (prepass-warm, 12-07): the rastered cube prepass (`core:prepass_cubes`) warmed behind
        // and drawn once in, never made on the main thread; 0 as before.
        number("core:prepass_warm", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 12-01): a far tile split now stays split up to this share over the split budget
        // (`client::lod` `select`); 0: no gap, as before.
        number("core:lod_split_keep", ck::FLOAT, 0.125, 0.0, 0.5, 0.025),
        // chiacraft (view-all, 12-06): far-tile detail by distance all around the camera, the frustum only
        // ordering what is asked first (`client::lod::all_around`); off: only tiles in view split, as before.
        number("core:lod_all_around", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lodturn, 12-07): with `core:lod_all_around`, a turn in place keeps the far tiles' pick (`client::lod`
        // `turn_free`): the same tiles, none picked again each frame of a turn.
        number("core:lod_turn_free", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lodall turn fog, 12-08): a pick after a turn past 90 degrees keeps the shown far tiles
        // all around the camera (facing only: shows them at once) instead of fading every one out of the fog
        // (`client::lod::cut_keep`). Off: as before.
        number("core:lod_cut_keep", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lodall 12-08): the minute's `lod memory:` walk over the merged cells and saved columns
        // on a thread of its own, not the frame's (147-336 ms frames on hv8full). Off: as before.
        number("core:lod_memory_off_thread", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farpath, 12-07): far tiles not made yet split on the conservative height envelope
        // within two tile sizes of the flight path, this many ms of the current velocity ahead
        // (`client::lod` `select_in`), so the land ahead is asked at its final level at once instead of
        // one level per round trip; 0: only under the camera, as before.
        number("core:lod_path_ms", ck::INT, 3000.0, 0.0, 10000.0, 250.0),
        // chiacraft (fardist, 12-07): all around the camera a far tile's level from its distance alone
        // (Distant Horizons' rule, a one-level band against flapping; `client::lod::by_distance`): turning,
        // stopping or zooming never changes far detail; off: the screen-area split under a leaf budget.
        number("core:lod_by_distance", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (fardist): the distance rule's first band in blocks and its growth per level; 0 by reach
        // (DH's MEDIUM 192 / 2 up to 2048 blocks of far view, its HIGH 256 / 2.2 past it).
        number("core:lod_unit", ck::INT, 0.0, 0.0, 2048.0, 32.0),
        number("core:lod_base", ck::FLOAT, 0.0, 0.0, 4.0, 0.1),
        // chiacraft (farevict, 12-07, LOD study #2): far tiles no longer wanted stay until the far memory is 75%
        // full, oldest used first (`client::lod` `trim`); off: a few spares by count, as before.
        number("core:lod_keep_spares", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farevict): far-tile face memory in MiB; 0 by the GPU (`world_render::lod_face_bytes`:
        // a sixteenth of its memory, 192 MiB to 2 GiB; 512 where unknown; 192 on a phone).
        // Automatic mode also reserves up to 256 MiB for revisiting tiles on 4-8 GiB discrete GPUs.
        number("core:lod_face_mb", ck::INT, 0.0, 0.0, 8192.0, 64.0),
        // chiacraft (lod-block-ring): blocks past the cubes' end within which distant terrain is
        // level 0, 1-block cells (`client::lod` `block_ring`); 0 off. Off on a phone (android-shaders,
        // 12-04): at its view the band lies in the fog (ring 96/48/32/0 flown on the 5090 at a
        // phone's settings matched to under 0.7% of pixels), and on an Infinix X6725 it was 137k of
        // 289k distant quads, GPU world 56 ms to 43 ms.
        number("core:lod_block_ring", ck::INT, if phone { 0.0 } else { 96.0 }, 0.0, 256.0, 16.0),
        // chiacraft (lod-ab, 12-01): a far tile shown within this long is not dropped as a spare (`trim`); 0: as before.
        number("core:lod_trim_recent_ms", ck::INT, 3000.0, 0.0, 10000.0, 500.0),
        // Those fades' dither moving each frame (`Scene::taa_frame` w), so the temporal blend
        // averages it into a cross-fade; off, keep each pixel’s threshold fixed.
        number("core:lod_fade_moving", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 12-01): the fades' dither moves only where frames are gathered (TAA on, no
        // upscaler); 0: moving whenever `core:lod_fade_moving` says, as before.
        number("core:lod_fade_still", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 11-29): blocks over which the cubes dither into far tiles before where
        // they end (`client::world_render::fade_band`; 0: they end on a line), live.
        number("core:cube_fade_band", ck::INT, 32.0, 0.0, 96.0, 8.0),
        // chiacraft (lod-ab, 11-29): a merged-cell far tile come into the cubes' reach stays until its
        // remake lands, unless the cubes show all its ground (`client::lod::keep_crossing`), live.
        number("core:lod_keep_crossing", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (load-priority, 12-06): a coarse far tile within the cubes' reach whose ground the
        // cubes don't show yet (after a teleport) is made in whole cells, not one-block posts, and
        // made again one-column once they show it (`client::lod::stand_in`), live.
        number("core:lod_stand_in", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover, 12-06): the coarsest far tiles (made on the GPU) draw a canopy where
        // trees grow, at their crowns' height in their leaves' colour (`client::lod::far_tree_cover_on`), live.
        number("core:far_tree_cover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (forest-floor, 12-07): far tiles' ground takes the floor patches decorations lay
        // over it (a forest's leaf litter, moss, dirt), mixed by their share (`client::lod` `far_forest_floor_on`).
        number("core:far_forest_floor", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farwalls, 12-09): far tiles from this level up draw a riser's foot as grass over it
        // (the "grass canopy" band, `client::lod` `canopy_level`); finer ones draw it as the cubes do, the top
        // block's side over dirt with its shading; only under a grass top, others keep the band at every level.
        // 0: every level (as before). Far tiles made again on a change.
        number("core:lod_canopy_level", ck::INT, 2.0, 0.0, 8.0, 1.0),
        // chiacraft (cover-batch, 12-10): the far cover's texels for textures not yet uploaded decoded at
        // once in parallel, only their small mips kept, and the distant terrain made after the join's
        // texture preload (at most 20 s). 0: as before, each read and decoded whole on its own.
        number("core:cover_texels_batch", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (join-textures, 12-10): while a world opens, textures are read and decoded off the
        // main thread and uploaded when in; 0 = on the main thread, as before (a 3.3 s frame in kX3).
        number("core:join_textures_async", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover #9, 12-07): with the cover on, the coarsest far tiles also draw their
        // trees as groves (`client::lod::far_tree_layer_on`); off, only the canopy's colour. New tiles.
        number("core:far_tree_layer", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover, 12-07): a far tile replaces the one in its place only once its
        // groves are in (`lod.rs` `Lod::showable`, at most 1.5 s); off, as soon as its ground is.
        number("core:far_grove_wait", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (load-priority, 12-06): the generation queue ranks, re-ranks and drops (`server::load_queue`);
        // off, cubes go to workers in the order they were asked, as before, live.
        number("core:load_queue", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (server-load, 12-07, no page): threads of the server's own cube-load pool, below
        // normal, a twin of every load job beside `background`'s (0: none, as before); and a save
        // copying the LOD runs a rebuild shares without the storage lock (`saves::unshare_runs`).
        number("core:load_pool", ck::INT, 2.0, 0.0, 16.0, 1.0),
        number("core:save_unshare", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (headers-async, 12-07, no page): region headers a view needs read off the server's
        // tick and the storage lock, its cubes held back till theirs are in (`load::send_far`); off,
        // read under the lock as before. Read once.
        number("core:headers_async", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (headers-ahead, 12-09, no page): the lead in blocks the dimension's other region
        // headers are read ahead along the flight, nearest that stretch first, 64 at a time behind
        // the view's own (`load::send_far`, `Storage::headers_ahead`); 0: only the view's, as before.
        number("core:headers_ahead", ck::INT, 1536.0, 0.0, 8192.0, 128.0),
        // chiacraft (frame-passes, 12-07, no page): translucent cubes past 24 blocks sorted again only
        // after the eye moved this many blocks (0: every block, as before), and the near shadow
        // cascade's see-through records handed to the tint pass (off: walked again). Read once.
        number("core:sort_far_step", ck::INT, 4.0, 0.0, 16.0, 1.0),
        number("core:shadow_list_share", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (load-priority, 12-06): a worker passes over a queued cube whose column's starts another
        // worker is working out and takes the next best (`features::skip_busy`: the server's generation queue and the client's finish queue), read once.
        number("core:load_skip_busy", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 11-29): how long a cube just meshed skips the GPU cull's test against the
        // last frame's depth (`client::world_render::fresh_for`; 0: tested at once), live.
        number("core:cube_fresh_ms", ck::INT, 500.0, 0.0, 2000.0, 100.0),
        // chiacraft (n3-glass, 12-09): a world cube's see-through draws skip that test too for
        // `core:cube_fresh_ms` after it is put (`client::world_render` `trans_put`): a rose window's
        // glass was culled for a frame by the far tile's depth while its stone showed. 0 = as before. Read once.
        number("core:trans_fresh", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (turn-stutter, 12-06): a frame drawn without the draw cap (a turn) issues only what the
        // cubes in its frustum could write (`client::world_render::turn_bound`), live.
        number("core:turn_bound", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (tint-stall, 12-06): columns' biome colors blended on a thread of their own, not on the
        // shared pool with the frame thread waiting (`client::world::tint_thread`), live.
        number("core:tint_thread", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-flight, 12-07, review #1): the far tiles' own upload time a frame, in ms, not
        // taken by the near uploads: with a near backlog those took the whole frame budget and the far
        // tiles got one upload a frame (`client::lod_upload_floor`; 0: what the near left), live.
        number("core:lod_upload_floor_ms", ck::FLOAT, 1.0, 0.0, 4.0, 0.25),
        // chiacraft (lod-flight, 12-07, review #2): the far tiles the GPU made are meshed on a pool of their
        // own, not behind the tile starts on `background` (`client::lod::made_pool`), live.
        number("core:lod_mesh_pool", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farstart, 12-07): far tiles start (columns, cache, features) on a small pool of their own,
        // not behind the server's generation backlog on `background` (`client::lod::start_pool`); off as before.
        number("core:lod_start_pool", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farstart): the far start and far mesh pools at normal priority, above the cube pools
        // (`client::lod::far_priority`); read when the pools start (a restart to change).
        number("core:lod_far_priority", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-job-priority, 12-09, review L3): the far meshes and starts wait in one queue in front of
        // their pools, each free thread taking the best job now: meshes first, then starts in view, then the rest,
        // nearest the lead point first (`client::lod::jobs`); off: each pool first-in-first-out, as before. Live.
        number("core:lod_job_priority", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-flight, 12-07, review #7): a change of the eye's cube re-checks only the columns it
        // can change for the far tiles' mask, not every loaded one (`client::world::eye_marks_few`), live.
        number("core:eye_marks_few", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-flight, 12-07, review #8): how far, in blocks, the camera may move in a frame and the
        // cubes still be tested against the last frame's depth (`client::world_render::occlusion_move`;
        // upstream 8), live.
        number("core:occlusion_move", ck::FLOAT, 32.0, 0.0, 256.0, 4.0),
        // chiacraft (lod-flight, 12-07, review #10): a new column's tint slot is cleared until its blend comes,
        // and blends go nearest first (`client::world::tints_cleared`), live.
        number("core:tints_cleared", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-flight, 12-07, review #19): the loading budgets fit one frame at the fps cap or the
        // display's refresh, not a fixed 16 ms (`client::frame_target`), live.
        number("core:frame_target_auto", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-flight, 12-07): a loading batch's cubes are made ready a budget at a time, not all
        // at its end (`client::world::ClientWorld::settle`), live.
        number("core:end_batch_budget", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // How long a made near cube waits for a neighbour still to come before it is shown without
        // it, the neighbour's side drawn as open for now (`client::terrain` `release_held`; 0: waits
        // until it comes), live.
        number("core:cube_hold_ms", ck::INT, 250.0, 0.0, 2000.0, 50.0),
        // chiacraft (near cubes, 11-30): a column's ground band, coming before the cubes over it, lit
        // as under open sky from the band's top (`client::terrain` `band_sky`; off: no sky light
        // until the cube above comes, the band drawn dark meanwhile), live.
        number("core:band_sky", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (pit, 12-01): a lake's surface cube with some floor in it counts as the column's
        // ground only once the cube under its water is drawn too (`client/world.rs` `shows_ground`'s
        // `wet`): the far tile was cut over undrawn lake floor, sky-blue pits near the camera at
        // 20x under the pack. 0 = before.
        number("core:pit_floor", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 12-02): a ground cube with air in it (a treetop, a bank's top) counts as the
        // column's ground only once the cube under it is here and drawn too (`shows_ground`'s `open`):
        // the far tile was cut over cubes not here yet, sky-blue rectangles in lakes at 20x. 0 = before.
        number("core:pit_open", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-handover, 12-07): far tiles give way to the cubes cube by cube, not by
        // whole columns: a far pixel is left out only inside a drawn cube that rests on drawn
        // cubes or is ground itself (`Lod::update_mask`), so the rest of a half-drawn column
        // still shows its tile (the "bed of nails" after a /tp). 0 = by column, as before.
        number("core:lod_cube_handover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (cube-ground, 12-08): by cube, a column's cubes take over from its far tile only
        // once its ground is complete (`ClientWorld::column_shown`: every cube from the view's top
        // down to the first ground here and drawn, or known air). Before, a drawn cube anywhere in
        // a half-arrived column hid the far land in its layers: black voids and flat far-water
        // rectangles over near land at 20x (sbs8, gw1A frames 359-364). 0 = per cube at once.
        number("core:lod_cube_ground", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (cube-fade-in, 12-08): cubes new to a column dither in as the far tile's exact
        // complement while its fade runs (`core:lod_fade_ms`), each cube that joins a column already
        // shown (a castle tower's upper cubes) fading on its own (`Lod::update_mask`'s new bits,
        // `world.wgsl`'s `cube_fading_in`). Before, cubes drew whole on their first frame where nothing
        // of the far tile stood to thin out (shorelines, towers popping at 20x, tfallnw10). 0 = as before;
        // off until its 20x pair is proven.
        number("core:lod_cube_fade_in", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (cube-ground, 12-08): in an imported world (the save has a far grid), the client
        // makes no cubes of its own (`client::terrain` `request`): our formula's guesses are wrong
        // there by construction (grey walls, islands, snowy forest at 20x); the far land stands in
        // till the server's cubes come. Our own worlds keep their guesses. 1 = guesses, as before.
        number("core:import_guesses", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (cube-ground, 12-08): after a join or a change of dimension, how long (ms) the
        // client makes no guesses while it waits for the server to say whether the world is
        // imported (`ToClient::LodFar`); it stops waiting as soon as that comes. 0 = no wait, as before.
        number("core:import_wait_ms", ck::INT, 2000.0, 0.0, 10000.0, 100.0),
        // chiacraft (import-hold, 12-08): in an imported world, our impostor scatter in level-0 far
        // tiles (`client::lod` `far_import_scatter`): the import's land carries its own trees, and
        // over columns not in yet ours stood on the formula's ground (the shore's posts). 1 = as before.
        number("core:far_import_scatter", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover, 12-09): far plant records a coarse cell (level 1 and up) may
        // carry, one at each of the cover hooks' samples with a plant, at its own block
        // (`client::lod` `far_plant_samples`): a coarse cell's single plant halved the ground's cover
        // at each level (ftc43: d2 and d1 banks bare). 1 = one at the cell's middle, as before.
        number("core:far_plant_samples", ck::INT, 1.0, 1.0, 4.0, 1.0),
        // chiacraft (far-tree-cover, 12-09): no far plant record at or under the water beside it
        // (`client::lod` `far_plant_wet_guard`); off only to show where they were.
        number("core:far_plant_wet_guard", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover, 12-09): a saved plant over a water bed (an imported world's seagrass,
        // kelp) stands on the bed under the water, past the water checks (`client::lod`
        // `far_water_plants_on_bed`); off, on the water's top as before. Ronald 12-09: "Under the water".
        number("core:far_water_plants_on_bed", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-tree-cover, 12-09): no far plant records on a level whose plants stand under
        // this many pixels tall in the middle of its distance band (`client::lod` `far_plant_levels`);
        // 0 off. Ronald 12-09: a plant under a pixel isn't drawn.
        number("core:far_plant_min_px", ck::FLOAT, 1.0, 0.0, 4.0, 0.25),
        // chiacraft (far-tree-cover, 12-09): how much the cover hooks' plants tint the far ground as
        // floor (`client::lod::cover` `plant_floor`), so cover past the tufts' levels reads as grass
        // and scrub (ftc47: records past level 2 are under a pixel). 0 = off, the default for now.
        number("core:far_plant_tint", ck::FLOAT, 0.0, 0.0, 1.0, 0.05),
        // chiacraft (import-hold, 12-08): in an imported world, the longest (ms) a far tile over a
        // saved index region still on its way waits for it while something else is drawn there
        // (`client::lod` `request`). 0 = made at once from the formula, as before.
        number("core:far_import_hold_ms", ck::INT, 8000.0, 0.0, 30000.0, 500.0),
        // chiacraft (import-guards, 12-09): in an imported world, a saved cube whose region could
        // not be opened or read is read again (three tries) before anything else is made
        // (`server::load` `load_checked`). 0 = made at once, as before.
        number("core:import_load_retry", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (import-guards, 12-09): in an imported world, a cube missing from an imported
        // chunk (Minecraft's air), or saved and never read, is made as air on the server, never
        // from our formula; past the import's edge the formula still makes the land. 0 = from the
        // formula, as before.
        number("core:import_air", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (import-guards, 12-09): in an imported world, a cube the server said it has and
        // that has not come yet is never taken as sky over the cube under it (`client::terrain`
        // `around_of`): that cube waits, and the far tile stands in till the column's surface is
        // here, instead of its underground stone showing. 0 = as before.
        number("core:lod_saved_not_sky", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (import-guards, 12-09), test only: in an imported world, every other saved cube
        // the server sends (by position) is kept back on the client this many seconds before it is
        // taken, so columns arrive part by part as under M1c's slow far reads (`client::terrain`
        // `test_stall_hold`). Logged each second. 0 = off, as before.
        number("core:test_cube_send_stall", ck::FLOAT, 0.0, 0.0, 30.0, 0.5),
        // chiacraft (import-hold, 12-09): the hold above also where nothing is drawn yet (a hole
        // for a moment rather than the formula's land). Off (pair O): it held ~1100 tiles after the
        // corner /tp (5 without), 12 past the limit, longest 12 s, and the shore posts it aimed at
        // came from elsewhere. 1 = held too.
        number("core:far_import_hold_holes", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-handover, 12-07): a far tile shown for the first time, with no coarser or
        // finer tile of its own to fade from (the reach's edge, after a /tp), comes out of the fog
        // colour over this many ms (`Lod::draw_frontier`). 0 = at once, as before.
        // chiacraft (firstfade150, 12-09): 150 ms, Ronald's pick (FD2 clip); was 500.
        number("core:lod_first_fade_ms", ck::INT, 150.0, 0.0, 3000.0, 50.0),
        // chiacraft (firstfog, 12-09): a far tile's first fade starts fully fogged in its first frame
        // (`client::lod` `first_frame_fogged`); off, that frame drew the tile whole and unfogged (the
        // one-frame towns over the horizon at 20x).
        number("core:lod_first_frame_fogged", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (memsoft, 12-10): a failed far-tile upload frees spares and tiles off screen and
        // lowers the pick's share, instead of raising the memory floor for the whole view
        // (`client::lod` `memory_soft_fail`). On by default since 12-10 (decided). Off: the floor, as before.
        number("core:lod_memory_soft", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (pickcost, 12-10): the far-tile pick counts each tile at its real cost (a GPU-made
        // far tile its fixed buffer) and leaves room for stand-ins and fades (`client::lod` `pick_cap`).
        // Off: the level-mean guess and the share alone, as before.
        number("core:lod_pick_real_cost", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (split order, 12-10): the distance pick splits tiles nearest first by their near edge
        // (`client::lod` `select_by_distance`), so a large tile reaching to just ahead is split before
        // smaller ones with nearer centres. Off: by the tile's centre, as before.
        number("core:lod_split_near_edge", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf1, 12-11): each biome's floor for the far description made at set-up on a thread
        // of its own (`client::lod` `TileTerrain::make_floors_early`); the first far dispatch waits for it
        // instead of making it on the frame (tfallCAPn1 187.4 s, a 66 ms `record`). Off: as before.
        // On since the fold (claude/lod-fold, 12-11: 5090 on1/on2 and RFLK1/2, laptop tlRD1ac/bc/x3, all four rf1 keys together).
        number("core:lod_desc_early", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf1, 12-11): the far merged cells go stale by their store blocks' change versions
        // (`client::lod::merge` `changed_after`), not by a mark written into the cells for every change
        // (~7M over an imported world's intake, the cell maps' growth in 25-32 ms frames; it also missed
        // the crown cells). Off: marks, as before.
        // On since the fold (claude/lod-fold, 12-11: 5090 on1/on2 and RFLK1/2, laptop tlRD1ac/bc/x3, all four rf1 keys together).
        number("core:lod_merge_versions", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf1, 12-11): the saved far columns made into the store (block rebuilds, the swap's
        // writes, the pager) on a thread of their own (`client::lod::intake`); the frame swaps its copy
        // of the store in and does the bookkeeping (13-31 ms frames every second of an imported world's
        // intake before). Off: on the frame, as before.
        // On since the fold (claude/lod-fold, 12-11: 5090 on1/on2 and RFLK1/2, laptop tlRD1ac/bc/x3, all four rf1 keys together).
        number("core:lod_column_intake", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (rf1 D, 12-11): a far tile a whole list of saved columns marks stale, slice by slice, is
        // held with its old mesh shown and made again once the list has passed its columns, after 300 ms
        // with no new hit (2 s at most) or when the list is done (`client::lod` `release_list_holds`);
        // tfallTP1f1: L7 0 1 made 133 times over one 17 s list. Off: a make each slice, as before.
        // On since the fold (claude/lod-fold, 12-11: 5090 on1/on2 and RFLK1/2, laptop tlRD1ac/bc/x3, all four rf1 keys together).
        number("core:lod_list_remake_hold", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (ancestor drop, 12-10): the far-tile pick lets go of a split tile's mesh once its
        // children have all been shown 2 s (`client::lod` `pick`, the roots and their children kept), charges
        // a split with its parent while it still covers, and climbs the share back by its own estimate.
        // Off: every ancestor of every shown tile stays resident and a split is charged children less parent.
        number("core:lod_drop_covered", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (standin-local, 12-10): a far root the pick needs that isn't ready gets stand-ins over its own
        // quad only, and memsoft never frees a root (`client::lod` `pick`, `gap_free`). Off: one missing root put
        // stand-ins over the whole view and its arrival rebuilt the whole shown set in one frame. On by default
        // since 12-12 (DF pair, tfDF0a/0b against 1a/1b: fill, frames and memory no worse; Manager).
        number("core:lod_standin_local", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (landrate, 12-10): four times a second with `load` debug, the far tiles drawn ahead
        // by distance band and level beside the level the distance rule wants (`client::lod`
        // `log_levels`, "lod levels ahead"). Off: no line.
        number("core:lod_level_log", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (holeprobe, 12-09): a far tile's first fade comes in by the dither of a fade in, not
        // out of the fog colour (`client::lod` `first_fade_dither`). On (Ronald 12-09); 0: from the fog, as before.
        number("core:lod_first_fade_dither", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (holeprobe, 12-09): with the `load` debug log, once a second the far tiles in view with
        // nothing shown where they go, and why (`client::lod` `log_holes`). Log only.
        number("core:lod_hole_probe", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (reachflap, 12-09): a far group drawn by its children keeps them while a child new to
        // the picture is made, instead of falling back to the parent (which drew land past the reach for a
        // few frames: towns popping in and out at 20x; `client::lod` `cover`). Off: as before.
        number("core:lod_keep_partial", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (TP1, 12-11): a shown far tile made again stays as it is till the new one's ground and groves
        // are both in, then swaps in one frame (`client::lod` `remake_hold`). Off: the new ground went in at once and
        // waited for its groves hidden, and its whole group fell back to a coarser tile meanwhile (tfallTP1d1 197.2 s).
        number("core:lod_remake_swap", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (TP1, 12-11): `core:lod_keep_partial` also holds a group drawn within the last 2 s, not only last
        // frame (`client::lod` `cover`). Off: after one frame's fallback the group waited for its missing tile (10 s+).
        // Off by default since tfallTP1sA/sB (12-11, Manager): A alone is clean, B alone changed nothing, and A+B showed
        // f3b's near checkerboard.
        number("core:lod_keep_recent", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (merge hold, 12-11): a tile the pick merged to that isn't made yet keeps last frame's finer tiles
        // under it till it is (`client::lod` `cover`). Off: its first made ancestor took every shown tile under it
        // (tlHYac 646.035 s: 442 tiles, 103 within 512 b).
        // Off by default since tlMHac (x10 cold slabs; the fix, 017351c10, is still to prove).
        number("core:lod_merge_hold", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (masked parent, 12-11): a parent not drawn last frame whose children cover only part of it no longer
        // takes over its drawn descendants: it draws only the quadrants none of its children draws (`client::lod`
        // `cover`, `lod_draw` MASKED). Off: it took them all (tfEOc1c: a new L7 took 410 drawn L0s at the corner).
        number("core:lod_masked_parent", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (pick cost, 12-11): a far tile made covers again on the last pick's tree; the whole pick runs
        // again for tiles made at most every 250 ms, and its parts are leaner (`client::lod` `pick`). Off: every tile
        // made picked the whole tree again (tlHYac at rest: a pick nearly every frame, 1.5-1.7 ms).
        // Off by default since tlPC1ac/tlPC8ac (near tiles later, 10x coverage worse); refresh_ms 0 to judge.
        number("core:lod_pick_lean", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Reuse the stationary all-around distance plan on tile arrivals. Residency and cover stay live.
        number("core:lod_stable_plan", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (pick cost, 12-11): blocks the camera moves before the far tiles are picked again (2: as before;
        // an L0 tile is 32 b). Judged on film: it changes when splits come in motion (`client::lod` `update`).
        number("core:lod_pick_step", ck::INT, 2.0, 1.0, 32.0, 1.0),
        // chiacraft (pick cost, 12-11): under `core:lod_pick_lean`, the longest the far tree trails tiles made (ms);
        // 0: a tile made picks the whole tree at once as before, the leaner parts kept. tlPC1ac: 250 made near tiles
        // later (asked-to-shown p50 26 -> 44 ms at 3x) and 10x coverage worse (`client::lod` `pick_refresh`).
        number("core:lod_pick_refresh_ms", ck::INT, 250.0, 0.0, 1000.0, 50.0),
        // Select and order distance LODs on a worker. Keep the last accepted tree live between results.
        number("core:lod_pick_thread", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (column settle, 12-11): a made far tile stale by newly saved columns only is asked again once no
        // column under it changed for this long (ms), its old copy shown meanwhile; 0: at once, as before
        // (`client::lod` `column_settle`). tfallTP1sA/sB: an L6 made 7-11 times in 6-9 s as columns landed under it.
        number("core:lod_column_settle_ms", ck::INT, 0.0, 0.0, 2000.0, 100.0),
        // chiacraft (column settle, 12-11): the longest such a tile waits from its first column mark (ms), so one
        // under columns that never settle (20x flight) is still made every this often.
        number("core:lod_column_settle_cap_ms", ck::INT, 4000.0, 500.0, 15000.0, 500.0),
        // chiacraft (free cover, 12-11): memory frees' margin for the camera's move grows with its speed and the
        // tiles' asked-to-shown time (64 b to 512 b; `client::lod` `gap_free`). Off: 64 b at any speed.
        number("core:lod_free_cover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        number("core:hide_reach", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (turnback-eye, lod code review 12-07 #6): the far pick's `hide` held (shrinks at once,
        // grows by 64 blocks or after 0.5 s) and kept out of the turn-back tiles' clearing
        // (`client::lod` `held_hide`). 0 = before: each 16-block step cleared them and re-picked.
        number("core:hide_keep", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (turnback-eye, lod code review 12-07 #7's second half): `core:pit_floor` and
        // `core:pit_open` read once a frame for the far mask, not by name per column
        // (`client::world` `pit_switches`). 0 = before.
        number("core:pit_once", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (turnback-eye 12-07, #7): a far-mask column stops asking the cubes per layer once
        // its lowest shown cube is found (all above are shown anyway; `|=` asked every layer, 129 at
        // view 64). The same mask. 0 = before.
        number("core:mask_short", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (turnback-eye 12-07, #7): ms a frame the far mask may spend redoing columns
        // (nearest first, from a queue; a range change shifts its bits). 0 = all at once, as before.
        number("core:mask_budget", ck::FLOAT, 1.0, 0.0, 8.0, 0.25),
        // chiacraft (farbook 12-07, CPU offload item 3): far-tile bookkeeping. `quad_src_set`: the
        // once-a-minute `quad_src` trim against a set, not a scan of `wanted` per entry (review 13).
        // 0 = before.
        number("core:quad_src_set", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lodspikes 12-08): an index region read near the players is put in memory a part
        // a tick within the tick's budget, not whole (185-527 ms ticks on the 5090's x20 leg). 0 = whole.
        number("core:near_put_split", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lodspikes 12-08): a finished far rebuild is put in without the server thread
        // walking its 4 million columns or freeing the old maps (332-363 ms once). 0 = as before.
        number("core:rebuild_handover", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-07, R6): the far inbox is sorted again only when tiles came in, a pick
        // changed what is shown, or the camera or the lead crossed 16 blocks. 0 = every frame.
        number("core:inbox_sort_once", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-07, review 15): a frame's first far upload that needs room lets go of
        // spares down to 75% of the budget in one batch, not to 85% again on every upload. 0 = before.
        number("core:room_batch", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-07, review 14): the pick's per-level quad means kept as tiles are made,
        // not summed over every made tile per pick. 0 = before.
        number("core:level_sums", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-07): the hole log's dropped-tile test (`core:hole_log`) against a set of
        // the next shown tiles' ancestors, not a scan per dropped tile. The same cuts. 0 = before.
        number("core:cut_log_set", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-08): a far tile new to the shown set is checked against one set of the
        // tiles fades bring in, not every fade searched per tile (`first_shown`). The same. 0 = before.
        number("core:first_shown_set", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (farbook 12-08): a far fade's morph grid looks each fine tile's ground up once, not
        // once per cell (`morph_grid`). The same grid. 0 = before.
        number("core:morph_hoist", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (asyncsave 12-08): an autosave writes on a thread of its own, gathered on the tick
        // (`Server::save_all`), and the tick only tries the storage (`saved_in`). 0 = before.
        number("core:save_off_tick", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (asyncsave 12-08): the far files of a save built a region a hold of the storage
        // lock and packed and written without it (`saves::flush_shared`). 0 = before.
        number("core:flush_off_lock", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (cubesave 12-08): a saved cube's region write, run region read and region open, and the
        // world's small files, made without the storage lock (`saves::save_shared`, `flush_shared`). 0 = before.
        number("core:save_io_off_lock", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes, 11-30): cubes either way of a column's ground asked first (`client::terrain`
        // `band_of`); 0 is a test of `band_sky`'s correction (its guesses wrong under trees), live.
        number("core:band_margin", ck::INT, 2.0, 0.0, 4.0, 1.0),
        // chiacraft (near cubes, 11-30): a debug log, `pit:` lines (`ClientWorld::pit_report`).
        number("core:pit_log", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (coarsepatch, 12-06): a debug log, every 5 s the nearest columns of the far tiles' hide
        // disc the cubes don't show yet, each cube of them from the top down (`ClientWorld::hole_report`).
        number("core:hole_log", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, 12-01): checks only, each world pass drawn in its own flat colour (`pass_tint`).
        number("core:pass_colour", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // Far tiles over what the screen showed a few frames ago asked first (a small read-back of
        // the depth pyramid, `client::world_render::Occlusion::read_feedback`), live.
        number("core:lod_feedback", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-backpressure, 12-07, study #3: Voxy, DH, Cesium): far tiles finer than one level past the
        // cubes' reach (`client::lod::backpressure`) asked fewer a frame as the queue fills, `32 * (1 - pending/256)^2`, live.
        number("core:lod_fine_throttle", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Above this camera speed (blocks a second; 0: never) nothing finer than one level coarser than the
        // tiles just past the cubes' reach is asked, live. 40 at Low and Phone, 0 from Medium up (base video::apply).
        number("core:lod_fine_speed", ck::FLOAT, if phone { 40.0 } else { 0.0 }, 0.0, 400.0, 5.0),
        // Coarse cover first: tiles that would leave a hole (nothing drawn over them, no made parent) asked
        // ahead of every finer tile, live.
        number("core:lod_cover_first", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // Above this camera speed (blocks a second; 0: never) finer tiles that would be off screen or behind
        // when they arrive (the camera moved on by its velocity times the measured ask-to-made time) are not
        // asked (Cesium's cullRequestsWhileMoving), live.
        number("core:lod_cull_moving", ck::FLOAT, 20.0, 0.0, 400.0, 5.0),
        // chiacraft (lod-error-order, 12-11): far tiles asked holes on screen first, then by the error of what is
        // drawn over them now (the nearest made tile's size over the distance), biggest first, on screen before off;
        // the fine throttle's quota no longer applies (`client::lod::Lod::error_ranked`), live. Off: cover first,
        // then the pick's order with the quota.
        number("core:lod_error_order", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (far-slab, 12-07, no page): the GPU-made far tiles (level 5 and up) in slots of
        // shared pages (a buffer made for 32 tiles, not one a tile), drawn with one bind a page and
        // only those whose height range is in view; off: a buffer, a bind and a draw for every tile,
        // as upstream. New tiles take it at once, drawing at once.
        number("core:far_slab", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (lod-ab, testkit only, no page): the leg a script measures in flight (`client::lod::flight`;
        // 0: none), live.
        number("core:flight_measure", ck::INT, 0.0, 0.0, 99.0, 1.0),
        // chiacraft (light-compact, 12-05): a cube's light in the narrowest exact form (sky only
        // 2 KiB, four bits a channel 8 KiB) instead of 32 bits a block (16 KiB); off: 32-bit words
        // as upstream (`world::cube::Light`), for new light from then on.
        number("core:light_compact", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (light-compact, 12-06, no page): cubes with equal biome arrays share one copy
        // (`world::cube::share_biomes`, FerriteCore's dedup); off: a copy per cube as upstream.
        number("core:biome_share", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes, 11-30, no page): each near cube's time from asked to shown by stage,
        // and the near pools' busy time, every 5 s on the `load` channel (`client::cube_times`), live.
        number("core:load_times", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes G1, 11-30, no page): the client shows a cube it made before its buried
        // ore veins, which come later on low-priority threads (`client::phase_b`); off: all at once, as
        // upstream. Read as each cube is finished. Off by default: on the 5090 it gained nothing (12-01:
        // phase A is 0.1 ms, phase B meshes 15-18 % of its cubes again); kept for weaker CPUs.
        number("core:finish_two_phase", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes U1, 12-01, no page): a GPU-made cube left behind is dropped before it
        // is copied out and its column's starts are worked out (`terrain_gpu::cubes`); off: after, as
        // before. Read as each column is unpacked. Off by default (Manager 12-01): at 20x the 0.5 s
        // frames show holes near the camera at other moments than dev's, not fewer.
        number("core:unpack_drop_first", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes, 12-01, no page): cube columns back from the GPU unpacked nearest the
        // stretch the camera flies first (`terrain_gpu::UNPACKING`, as finishing's `FINISHING`); off:
        // in the batch's order, as before. Under `core:cube_queue_near`, live. Off by default (nc31, 12-01:
        // Ultra 20x p95 1241 -> 846 ms, but the 0.5 s frames moved the holes near the camera, not fewer).
        number("core:unpack_near_first", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (unpack order U1, 12-01, no page): the unpacking and finishing queues' scores
        // worked out again for the stretch now when it moved 16 blocks (`client::terrain_gpu::
        // rescore`), not kept as when the cube came back; off: as before. Order only. Read once.
        number("core:queue_rescore", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (U1, no page): a batch back from the GPU copied out at once on a thread of its
        // own, so the GPU's buffer goes back (`client::terrain_gpu::readback_copying`); off: held
        // until each of its columns' unpack has started, as before. Read once.
        number("core:readback_copy", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (U2, no page): where a cube column's starts are worked out
        // (`client::terrain_gpu::unpack_column`): 1 in its unpack, before its cubes go on (as
        // before); 2 on a pool of their own, nearest the flight first, its cubes handed on at once;
        // 0 by its first cube to be finished. The same starts either way. 2 by default since U4 (nc57,
        // Ultra 20x: 20x total 256/591 -> 202/545 ms p50/p95, the unpack queue 140-190 -> 5 ms). Read once.
        number("core:unpack_warm", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // chiacraft (U2, no page): single terrain columns worked out kept, so one asked again is
        // not worked out again (`server::terrain::Terrain::column`); the same columns. On since U4
        // (with `core:warm_single_columns`: about 40 % of the columns they work out were repeats).
        number("core:column_memo", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (column-cheap, no page): a terrain column worked out on the CPU works out only
        // the fields its features read, and a rule's only once the column's height is in the
        // rule's range (`server::terrain::Terrain::compute_with`); the same columns. base's snow
        // and ridge fields were ~1.6 of a column's ~5.6 us (`column_time`). Read once. On since
        // nc94/nc97 (the engine's part of a column worked out in the game 7-35 % less).
        number("core:lazy_fields", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (cpu-terrain, no page): a whole cube column of terrain worked out on the CPU
        // (`server::terrain::Terrain::columns`) with its expressions compiled (`weft_noise::expr`)
        // and run for its 256 columns at once, noise of the position on the cube column's grid
        // (`fixed::fbm_grid`); the same columns (`core:terrain_check` compares). Read once.
        number("core:terrain_cpu_compiled", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (U3, no page): while a cube column's starts are worked out, a terrain column
        // not yet known worked out alone instead of with its whole cube column
        // (`server::terrain::warm_single`); the same columns. On since U4 (nc57: with the memo and
        // `core:unpack_warm` 2 the same speed at about half the warm pool's CPU). Read once.
        number("core:warm_single_columns", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes, 12-01, no page): threads unpacking cube columns back from the GPU and
        // working out their grid sites (`terrain_gpu::unpacking`); 4 as before. At view 32 and 20x the 4
        // were all busy (nc34). Read once when the pool starts, so set at launch.
        number("core:unpack_threads", ck::INT, 4.0, 1.0, 32.0, 1.0),
        // chiacraft (near-threads, 12-06, no page): the client's terrain finishing pool's threads
        // (`finish_threads`; 0: cores less 2, as before) and the warm pool's (`warm_threads`; 0: as
        // the unpacking pool's). Read once when the pool starts, so set at launch.
        number("core:finish_threads", ck::INT, 0.0, 0.0, 128.0, 1.0),
        number("core:warm_threads", ck::INT, 0.0, 0.0, 64.0, 1.0),
        // chiacraft (near-threads, IDEAS:31, no page): a finish task takes, of the best 64 queued, a
        // cube whose column's starts are made, else one whose starts nobody works out, before
        // waiting on another thread's (`terrain_gpu::pop_finishing`). Off: the load-priority pick.
        number("core:finish_ready_first", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near-order, LOD code review #3, no page): near cubes meshed and uploaded nearest
        // the stretch from the camera to the lead point first, the finish queue's one score
        // (`client::world`). Off: meshed by plain distance, uploaded oldest first, as before.
        number("core:mesh_lead_order", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes X4, 12-01, no page): working out a cube column's grid sites, a terrain
        // column not in a cache takes its CPU-made features' heights (base's land: rivers, lakes,
        // mesas) from the cube jobs that already worked them out (`server::terrain::JobCustoms`);
        // off: runs their code again. Read once.
        number("core:site_customs", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes, warm A): grid cells kept per grid feature (Weft: 4096); read at
        // the first start worked out.
        // chiacraft (near cubes B, 12-01, no page): a grid site (trees) reads its surface block from the
        // terrain, one column, where nothing before its stage can change whether it fits
        // (`features::site_surface`); off: from a snapshot cube made on the CPU, as Weft. Read once.
        number("core:site_surface", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (near cubes C, 12-01, no page): a cube column's mods' heights (the jobs' "custom"
        // stage) run on the finish pool before any cube waiting to be finished (`terrain_gpu::
        // spawn_custom`), nearest the flight first (custom stage C3); off: in turn behind them. On by
        // default since 12-02 (nc59/nc61, Ultra 20x popQ, 2 runs each: 20x total 215-240/663-677 ->
        // 91-106/517-573 ms p50/p95, near (<128) 258-271/483-524 -> 65-70/131-144). Read once.
        number("core:custom_first", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (finish pool F4, 12-02, no page): cube-wide features (decorations) share one
        // buffer per cube and their writes are taken 64 cells at a time (`features::place_range`):
        // the same blocks; off: as before. F0's counters had the engine's part at about 5.5 us a
        // decoration call (Ultra 20x, nc60 f0a). On by default since 12-02 (nc64, Ultra 20x popQ,
        // 2 runs each: 20x total p50/p95 off 108/637 -> 103/570 and 103/555; features 298 -> 240-243
        // us a cube decorated). Read once.
        number("core:decoration_fast", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (finish pool S2, 12-02, no page): a snapshot read of one block (decorations'
        // ground in the cube below, rock faces') from the terrain alone where only buried ore veins
        // come before its stage and the terrain's block is none they replace (`generation::
        // Snapshot::read_unveined`), instead of the whole cube made (nc65: 65k at ~1.15 ms each);
        // off: as before. Exact by construction; `core:terrain_check` compares (nc68 qk: 91.6k
        // points, 0 differ). On by default since 12-02 (nc68, Ultra 20x popQ, 2 runs each: 20x
        // total p50+p95 off 753 and 672 -> 713 and 659; snapshot cubes made 69.3k/64.4k ->
        // 36.8k/33.2k). 2 (finish pool S3, 12-02): the point first, before the cache, and before a
        // stage with only grid features after the veins (decorate's reads of the cube below) their
        // starts within reach written onto it. 2 by default since 12-02 (nc70, Ultra 20x popQ, 2 runs
        // each against 1: 20x total p50+p95 776 and 904 -> 684 and 557; exact on popQ and the seed-1
        // old growth, 4.18M points, 0 differ; snapshot cubes made 36.3k -> 12.5k/9.6k). Read once.
        number("core:snapshot_point", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // chiacraft (finish pool S5b, 12-02, no page): the one-block far tiles' tree check (does a
        // tree's block survive generation, `client::lod::detail`) reads the block as a point, as
        // it stands before decoration, where no feature after the trees may write into its cube
        // (`generation::Snapshot::spares_trees`: each says `spares_trees`, or its `touches` answers
        // no), instead of the cube of every feature made (nc72 d0: 11.3k cubes, 23.8 s on the LOD
        // workers a popQ run). Off: as before. Exact by construction where the features say true;
        // `core:terrain_check` compares and names the feature that wrote a differing block. Read once.
        // On by default since tree-point-on (12-02, Manager: x5/x6 0 differ, popQ q1 vs q0 536 vs 681,
        // t1 vs t0 499 vs 577 with base:tarn_touch; the default pair and the tropical/coral gate nc81).
        number("core:tree_point", ck::INT, 1.0, 0.0, 1.0, 1.0),
        // chiacraft (terrain-check-ci, 12-02, no page): to prove `core:terrain_check` catches a mod's
        // `touches` declared too narrowly: every feature's `touches` taken as no, whatever it answers
        // (`generation::Snapshot::spares_trees`), so the distant trees read as points where a later
        // feature wrote over them. Never for play: the far tiles then draw such trees. Read each time.
        number("core:touches_narrow", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (terrain thread T1, 12-01, no page): the client terrain thread lights cubes
        // with the light pool instead of waiting on it (`client::terrain::helped`), on (nc40:
        // 20x p95 ~190 ms better in both runs); off: as before. The same results in the same
        // order. Read once.
        number("core:terrain_helps", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (terrain thread T2, 12-01, no page): the ground bands of the next columns to
        // ask worked out ahead on the light pool, columns already known taken from the GPU's, the
        // cache or the cube jobs' heights (`client::terrain::find_bands_ahead`); off: worked out
        // while the terrain thread waits, as before. The same bands. Read once.
        number("core:bands_ahead", ck::BOOL, 0.0, 0.0, 1.0, 0.0),
        // chiacraft (mesh wait L2, 12-01, no page): a near cube goes to the client world once lit,
        // not held until the 26 around it are here too (`client::terrain::hand_over_lit`); the
        // client still meshes it once its own 26 are there. Off: held, as upstream. Read once.
        // 2 (L2b, the default since nc46): sent once lit and once settled, not on every light
        // change in between.
        number("core:hand_over_lit", ck::INT, 2.0, 0.0, 2.0, 1.0),
        // chiacraft (L2, no page): set to a new number, the client world compares every near cube
        // with the terrain thread's and logs it (`ClientWorld::near_check`); scripts, after a leg.
        number("core:near_check", ck::INT, 0.0, 0.0, 1000.0, 1.0),
        // chiacraft (generation order G1, 12-01, no page): the view's columns asked in squares of
        // this many a side, so a cube's neighbours are asked together (`client::terrain::ask_groups`);
        // 0 or 1: one column at a time, as before. 2 by default (nc47: no loss anywhere; 3 is
        // better at 20x but a little worse at 5x). Read once.
        number("core:ask_groups", ck::INT, 2.0, 0.0, 8.0, 1.0),
        number("core:start_cells", ck::INT, 4096.0, 1024.0, 4194304.0, 1024.0),
        // chiacraft (gpu-land, 12-01, no page): a CPU landform with a GPU twin (`Landform::gpu`:
        // base's land) worked out in the GPU's terrain pass from per-area tables, instead of mods'
        // heights carried in every cube and tile job; off: on the CPU, as before. With
        // `core:terrain_check` each cube column's heights are compared with the CPU's, which are
        // kept on any difference. Read once.
        number("core:gpu_land", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (gpu-land tiles, 12-01; on 12-02 after gl10): the same for lod tiles (far
        // tiles keep the CPU's heights, B5): each sample
        // reads its group's tables (`land::gpu::tables_groups`) instead of CPU-made heights. With
        // `core:terrain_check` the tiles carry the CPU's heights too, the GPU counts the samples
        // that differ and draws the CPU's. Read once; needs the GPU landform (`core:gpu_land`'s
        // shader), which it compiles in by itself.
        number("core:gpu_land_tiles", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (G2 GPU ores, 12-06, no page): the GPU puts the dimension's first ore veins
        // (`features::gpu_ores`: buried random walks in every biome, coal to diamond in base's
        // overworld) into the cubes it makes, after their blocks (`terrain.wgsl` `ores`); the CPU
        // finishes from the next feature. Off: all on the CPU, as before. `core:terrain_check`
        // compares the finished cubes. Read once.
        number("core:terrain_gpu_ores", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (sounds-freeze, 11-30): the game's music opened on the sound files' thread and
        // `name*` sound files listed from the asset index, not the disk (`audio::off_thread`); off:
        // both on the frame's thread as upstream (a 165-209 ms frame when a track started), live.
        number("core:sound_off_thread", ck::BOOL, 1.0, 0.0, 1.0, 0.0),
        // chiacraft (sound-start, 12-08): the frame's budget for starting queued sounds (`audio::start_budget`);
        // past it the rest start next frame (tfallnw10: one 263 ms frame in `sounds/queued` at 20x). 0: no limit.
        number("core:sound_start_ms", ck::FLOAT, 4.0, 0.0, 50.0, 0.5),
        number("core:sound_starts_per_frame", ck::INT, 32.0, 0.0, 512.0, 1.0),
        // chiacraft (sound-index, 12-08): MiB of small sound files (up to 256 KiB each, compressed)
        // the sound files' thread keeps in memory after joining, so their first plays never wait on
        // the disk (`audio::keep_cap`). 0: none. Lower on phones. Read when a world is joined.
        number(
            "core:sound_keep_mb",
            ck::INT,
            if cfg!(any(target_os = "android", target_os = "ios")) { 8.0 } else { 32.0 },
            0.0,
            256.0,
            1.0,
        ),
        number("core:allow_avatars", ck::BOOL, 1.0, 0.0, 1.0, 0.0).set(c::SCOPE, scope::WORLD),
        number("core:keep_inventory", ck::BOOL, 0.0, 0.0, 1.0, 0.0).set(c::SCOPE, scope::WORLD),
        rule("core:ship_thrust", ck::FLOAT, 7.0, 0.0, 64.0),
        rule("core:ship_water_drag", ck::FLOAT, 1.8, 0.0, 16.0),
        rule("core:ship_water_side_drag", ck::FLOAT, 0.4, 0.0, 2.0),
        // Vanilla's: more than this many pushing on one hurt it (0: never).
        rule("core:max_entity_cramming", ck::INT, 24.0, 0.0, 1000.0),
        // Deaths a player has before staying a spectator (0: no end); 1 is hardcore.
        rule("core:lives", ck::INT, 0.0, 0.0, 100.0),
        // Set when the world is made, nobody changes the rules after.
        rule("core:rules_locked", ck::BOOL, 0.0, 0.0, 1.0),
    ];
    out.extend(
        keys.iter()
            .map(|(action, key)| string(&format!("core:key.{action}"), key)),
    );
    // The settings pages, in the order they show (`PAGES`).
    let pages = PAGES;
    let percent = ["core:sensitivity", "core:brightness", "core:fov_effects", "core:render_scale"];
    // Applied on the way, the scale would move the slider under the cursor.
    let on_release = ["core:gui_scale"];
    out.into_iter()
        .map(|e| {
            let at = pages.iter().find_map(|(page, names)| {
                names
                    .iter()
                    .position(|n| e.name.strip_prefix("core:") == Some(*n))
                    .map(|i| (*page, i as i32))
            });
            let e = if percent.contains(&e.name.as_str()) { e.tag(c::PERCENT) } else { e };
            let e = if on_release.contains(&e.name.as_str()) { e.tag(c::ON_RELEASE) } else { e };
            match at {
                Some((page, order)) => e.set(c::PAGE, page.to_string()).set(c::ORDER, order),
                None => e,
            }
        })
        .collect()
}

/// The settings pages and their rows, in the order they show; a `#name` starts a group with its
/// heading (`settings.group.<name>`, `page_headings`). chiacraft (settings-menu, 12-02): render
/// scale, distant terrain, VSync, the frame limit and the view distance are set on base's Graphics
/// screen alone (its presets and costs; render scale there waits for the next start, where the
/// slider here changed it mid-game), so they left Settings and Video; Video is "Display", grouped.
const PAGES: [(&str, &[&str]); 6] = [
    // What anyone changes now and then; the rest is a page away.
    ("core:settings", &["fov"]),
    (
        "core:video",
        &[
            "#screen",
            "gui_scale",
            "brightness",
            "fullscreen",
            "#clouds",
            "cloud_height",
            "cloud_distance",
            "cloud_impostor_distance",
            "#advanced",
            "lod_detail",
            "lod_merge",
            "lod_prepass",
            "lod_memory",
            "renderer",
            "terrain_gpu",
        ],
    ),
    ("core:controls", &["sensitivity", "invert_y", "auto_jump", "touch_haptics", "touch_opacity"]),
    ("core:accessibility", &["fov_effects", "camera_bob"]),
    ("core:profile", &["skin_model", "first_person_model", "show_avatars"]),
    ("core:chat_settings", &["chat_width", "chat_height", "chat_height_closed", "chat_opacity", "chat_visibility"]),
];

/// The group headings on settings page `page`: (the order of the first row under it, its key).
pub fn page_headings(page: &str) -> Vec<(i32, String)> {
    PAGES
        .iter()
        .filter(|(p, _)| *p == page)
        .flat_map(|(_, names)| names.iter().enumerate())
        .filter_map(|(i, n)| {
            n.strip_prefix('#')
                .map(|h| (i as i32, format!("settings.group.{h}")))
        })
        .collect()
}

/// A world rule (`/rule`).
pub fn rule(name: &str, kind: u32, default: f64, min: f64, max: f64) -> RawEntry {
    let step = if kind == ck::FLOAT { 0.0 } else { 1.0 };
    number(name, kind, default, min, max, step).set(weft_abi::comp::config::SCOPE, scope::WORLD)
}

/// A volume setting in percent, on the sound page.
pub fn volume(name: &str) -> RawEntry {
    number(name, ck::INT, 100.0, 0.0, 100.0, 1.0).set(weft_abi::comp::config::PAGE, "core:sound".to_string())
}

fn number(name: &str, kind: u32, default: f64, min: f64, max: f64, step: f64) -> RawEntry {
    use weft_abi::comp::config as c;
    RawEntry::engine(ek::CONFIG, name)
        .set(c::KIND, kind)
        .set(c::DEFAULT, default)
        .set(c::RANGE, [min, max])
        .set(c::STEP, step)
}

fn string(name: &str, default: &str) -> RawEntry {
    number(name, ck::TEXT, 0.0, 0.0, 0.0, 0.0)
        .set(weft_abi::comp::config::TEXT, default.to_string())
        .tag(weft_abi::comp::config::HIDDEN)
}

/// A setting from its entry. The engine's defaults stand as written; a mod's are made to fit.
pub fn bake(e: &Entry, errors: &mut Vec<String>) -> ConfigDef {
    use weft_abi::comp::config as c;
    let [min, max] = e.or(c::RANGE, [0.0, 1.0]);
    let mut d = ConfigDef {
        name: e.name.clone(),
        kind: e.or(c::KIND, ck::BOOL),
        default: e.or(c::DEFAULT, 0.0),
        min,
        max,
        step: e.or(c::STEP, 0.0),
        choices: e.or(c::CHOICES, Vec::new()),
        flags: e.flags(crate::tag_bits::config::TAGS),
        scope: e.or(c::SCOPE, scope::CLIENT),
        text: e.text(c::TEXT).unwrap_or_default().to_string(),
        page: e.text(c::PAGE).unwrap_or_default().to_string(),
        order: e.or(c::ORDER, 0),
        logarithmic: e.has("config.logarithmic"),
    };
    if d.kind == ck::TEXT && d.scope != scope::CLIENT {
        errors.push(format!("setting {}: text settings are the client's own", d.name));
        d.scope = scope::CLIENT;
    }
    if e.owner != crate::registry::ENGINE {
        d.default = d.fit(d.default);
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setting as the engine bakes it from its entry (`number`).
    fn num_def(name: &str, kind: u32, default: f64, min: f64, max: f64, step: f64) -> ConfigDef {
        let f = crate::entries::fold("setting", vec![number(name, kind, default, min, max, step)], &|_| String::new(), &mut Vec::new());
        bake(&f.entries[0], &mut Vec::new())
    }

    /// A text setting as the engine bakes it from its entry (`string`).
    fn text_def(name: &str, default: &str) -> ConfigDef {
        let f = crate::entries::fold("setting", vec![string(name, default)], &|_| String::new(), &mut Vec::new());
        bake(&f.entries[0], &mut Vec::new())
    }

    /// A content switch that adds a setting before `core:name` (a package's key, which made a
    /// joining player nameless) keeps the name and every other value where it was.
    #[test]
    fn a_content_switch_keeps_values_by_name() {
        let old =
            [text_def("core:debug_lines", "fps=always"), text_def("core:name", "Steve"), num_def("core:zoom", ck::INT, 1.0, 0.0, 9.0, 1.0)];
        let bits = [0f64.to_bits(), 0f64.to_bits(), 7f64.to_bits()];
        let texts = ["fps=always".to_string(), "bob".to_string(), String::new()];
        let new = [
            old[0].clone(),
            text_def("core:key.bell.ping", "N"),
            old[1].clone(),
            num_def("core:new", ck::INT, 3.0, 0.0, 9.0, 1.0),
            old[2].clone(),
        ];
        let (b, t) = rekeyed(&old, &bits, &texts, &new);
        assert_eq!(t[2], "bob", "core:name keeps the player's name");
        assert_eq!(t[1], "N", "a setting the new content adds starts at its default");
        assert_eq!((f64::from_bits(b[3]), f64::from_bits(b[4])), (3.0, 7.0));
        // And back: the added ones go, the rest stay.
        let (b2, t2) = rekeyed(&new, &b, &t, &old);
        assert_eq!((t2[1].as_str(), f64::from_bits(b2[2])), ("bob", 7.0));
    }

    /// A saved value outside a setting's range loads as its default, not the nearest end:
    /// Ronald's `core:render_scale = 0` (the 4 Nov "Auto") is 1.0, not 0.25 (12-02).
    #[test]
    fn a_saved_value_out_of_range_is_its_default() {
        let scale = num_def("core:render_scale", ck::FLOAT, 1.0, 0.25, 1.0, 0.05);
        assert_eq!(saved_value(&scale, "0"), Some(1.0));
        assert_eq!(saved_value(&scale, "7.5"), Some(1.0));
        assert_eq!(saved_value(&scale, "0.65"), Some(0.65));
        assert_eq!(saved_value(&scale, "0.25"), Some(0.25));
        assert_eq!(saved_value(&scale, "blurry"), None);
        let view = num_def("core:view_distance", ck::INT, 12.0, 2.0, 64.0, 1.0);
        assert_eq!((saved_value(&view, "1"), saved_value(&view, "99"), saved_value(&view, "16")), (Some(12.0), Some(12.0), Some(16.0)));
    }

    #[test]
    fn values_fit_their_setting() {
        let f = crate::entries::fold("setting", vec![number("t:x", ck::INT, 5.0, 0.0, 10.0, 2.0)], &|_| String::new(), &mut Vec::new());
        let d = bake(&f.entries[0], &mut Vec::new());
        assert_eq!((d.fit(3.2), d.fit(99.0), d.fit(f64::NAN)), (4.0, 10.0, 5.0));
        let c = ConfigDef { kind: ck::CHOICE, choices: vec!["low".into(), "high".into()], ..d.clone() };
        assert_eq!((c.parse("high"), c.parse("mid"), c.show(0.0)), (Some(1.0), None, "low".into()));
        let logarithmic = ConfigDef { max: 1_048_576.0, step: 16.0, logarithmic: true, ..d.clone() };
        for value in [0.0, 16.0, 32.0, 256.0, 2048.0, 1_048_576.0] {
            assert_eq!(logarithmic.slider_value(logarithmic.slider_position(value)), value);
        }
        assert!(logarithmic.slider_position(2048.0) < 0.5);
        let b = ConfigDef { kind: ck::BOOL, ..d };
        assert_eq!((b.parse("on"), b.show(1.0)), (Some(1.0), "true".into()));
    }

    /// `/rule core:mob_spawning false` was refused as not a whole number, and `2` was clamped to
    /// true: a switch takes its words and 0/1, a number its range, and nothing else.
    #[test]
    fn typed_values_are_read_or_refused() {
        let b = num_def("t:mobs", ck::BOOL, 1.0, 0.0, 1.0, 0.0);
        assert_eq!([b.read("false"), b.read("0"), b.read("true"), b.read("1")], [Some(0.0), Some(0.0), Some(1.0), Some(1.0)]);
        assert_eq!([b.read("2"), b.read("no"), b.read("")], [None, None, None]);
        let n = num_def("t:dist", ck::INT, 8.0, 2.0, 64.0, 1.0);
        assert_eq!([n.read("12"), n.read("1"), n.read("65"), n.read("far")], [Some(12.0), None, None, None]);
    }
}

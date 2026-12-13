//! A line script language on the client mod API:
//!
//! ```text
//! wait 2.5            # seconds
//! loaded [secs]       # until the world around the player is meshed (60 s at most, or secs)
//! idle                # until nothing is left to generate, light, send or mesh
//! press core:inventory
//! hold core:forward 1.5  # held 1.5 s, the next line after it; `hold core:forward 1.5 nowait` goes on at once
//! click 0             # mouse button; `click 0 1.5` holds it that long (drag meanwhile)
//! cursor 0.5 0.4      # mouse at fractions of the window
//! scroll -3
//! type /give dia      # text into the focused field
//! key Tab             # a key by its settings name; `key ShiftLeft 0.5` holds it that long
//! look 90 -20         # yaw, pitch in degrees: a negative pitch looks DOWN, a positive one up
//! chat /give stone 10
//! chatf ticket.txt /banlist follow {}   # chat, with `{}` replaced by that file's text (waits for it)
//! say_config testmod:x  # a config's value as this client has it, into the chat
//! view 32             # view distance, for measuring: tests and scripts start at 12
//! clouds 6144         # cloud render distance in blocks, 0 to hide them
//! vsync off           # the same for vsync
//! occlusion off       # and for occlusion culling, to compare
//! shot name.png       # into run/screenshots (or --shot-dir); logs the 30 frames before it: gpu and frame ms
//! bench 5 label       # BENCH line over 5 seconds; starts no sooner than 60 s after the last load, /tp or setting change
//! host ticket.txt     # host, write the join ticket there
//! join ticket.txt     # join with the ticket from that file (waits for it)
//! open name           # leave this world and open (or make) the saved world called name
//! open_shots name ls 4 20  # the same, with a shot (ls_1.png ..) every 20 frames, 4 of them, while it loads
//! leave               # leave the world for the title screen
//! tap screen query    # once `screen` is open, clicks the element `query` (`id:x`, `text:x`) until it closes or the element goes
//! tap_once screen query  # the same, one click (a text field, a button that stays)
//! tap_beside screen query 2.46  # one click that far right of the element, in its own widths (a row's button: rows have no ids)
//! screen core:multiplayer  # opens a screen by name (an engine screen or a mod's)
//! peek base:forge     # opens a screen, lets it lay out, closes it; one that won't open is noted, not a stop (the text-fit sweep, `fit_gen.py`)
//! mark path           # writes the file (a signal to another copy's await_file)
//! await_file path 120 # until the file exists, at most 120 s
//! origin              # later via points are relative to where the player stands now
//! where label        # logs the player's position
//! clight x0 y0 z0 x1 y1 z1  # logs the client's sky light over a box, a line per y and z, a hex digit per x ('.' not loaded)
//! entities 16        # logs every entity within 16 blocks as the server and this client have it
//! rec start|stop     # logs a marker; tools/rec.ps1 presses the OBS hotkeys on it
//! via x y z yaw pitch # a camera waypoint (eye position), or: via x y z @ tx ty tz (look at a point)
//! travel 8            # fly through the waypoints in 8 s: spline, eased, a little hand shake
//! travel 8 linear     # the same at one constant speed from the first frame to the last, no shake
//!                     # (fast-flight pop-in: the real speed all the way); logs its blocks per second
//! fly                 # creative, flying on, checked (`fly off`: flying off, still creative)
//! allow_death         # a death from here on is part of the test (see below); `allow_death off`
//! glide yaw pitch 3   # turn smoothly in place over 3 s
//! expect <condition>  # checks it now; a miss fails the run (with its line) and the script goes on
//! until <condition> [within 30]  # waits for it, seconds (warmed: 600 without it); not in time stops the run
//! op trace 0 4 0 9 6 9 40   # a testkit server operation (`/tk`), its answer into the log
//! respawn             # back from the death screen (the server ignores it while alive)
//! aim 8               # face the nearest living creature within 8 blocks (its middle), if any
//! aim_block 0 0 -1 0.05 # look at the block 1 north of the player's, its middle, 0.05 up it (a thin thing on the ground)
//! aim_block 0 -1 -1 1 1.45 # the top of the ground under the block north, from between a standing and a crouched eye
//! live cmd.txt 20     # runs each line later appended to cmd.txt as a step (results in cmd.txt.out),
//!                     # until a `quit` line, a `stop` file beside it or 20 minutes with no new line
//! reload_pack dir     # copies dir's .wgsl and pack.cfg into the shader pack in use (only a variant,
//!                     # `chiacraft_<x>`, never chiacraft itself) and reloads it
//! quit
//! ```
//!
//! Conditions (`~` is the player's feet, `~3` three blocks off them):
//!
//! ```text
//! block x y z name    # `stone`, `base:stone` or `base:furnace[lit=true]`
//! near x y z [r]      # the player within r blocks (1.5)
//! on_ground | alive | dead | flying
//! mode survival|creative|spectator
//! health < 8          # the engine's health points; < <= > >= = !=
//! fps > 30
//! chat text           # a chat line on screen contains it (any case)
//! screen name         # the top screen (`none` in the world)
//! players 2           # at least 2 players in the world (the host's view)
//! pack_ready          # a shader pack is chosen and in use (not held back compiling, no reload waiting)
//! warmed              # nothing compiling behind: no pack, calm, switched or prewarm compile, no reload;
//!                     # `until` wants it 2 s in a row (gaps of a frame between two compiles)
//! compiling 0         # how many compiles go on behind (one per kind, see above); `compiling < 2`
//! ```
//!
//! A death stops a script: once the player is dead (the engine's DEAD flag, on as long as the
//! death screen shows) the run logs `VOID: player died at <t> s ...`, fails and the game quits with
//! exit code 3, so no later shot or bench measures the death screen (lod-ab's ffa/ffs, 11-29).
//! A script that dies on purpose (`/tk hurt_me`, a fall test) says `allow_death` before.
//!
//! A setting given at launch (`--config a=b`, `--view`, `--no-vsync`, `--renderer`) holds for the
//! run: the engine ignores any change of it. A script line that would change one (`set_config`,
//! `view`, `vsync`, `clouds`, `occlusion`) to another value fails the script before it starts,
//! naming the key and the launch's value; the same value only notes it.
//!
//! Command levels: the `op` step, the `block` and `players` conditions and the `entities` step
//! ask the server through `/tk` (level 2), and testkit's own client commands (`/compare`,
//! `/probe`, `/tk_freeze`) are level 2 too. A script's player is the host, level 4, on a world
//! with cheats on; on a world made with cheats off (level 0) or as a joiner that isn't an operator
//! they're refused and the step fails. Joiners: `--config testkit:op_joiners=true` on the host.
//!
//! `/tk time <ticks>` sets the world's whole clock (day 0 + ticks), so it also undoes a `/season`
//! before it: set the time first, then the season (or use `/time set`, which keeps the day).
//!
//! Before the first step the whole script is read: an unknown command or a condition that can't
//! be read fails the run at once, with every bad line, instead of minutes in.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use weft_sdk::client::client_flags as cf;
use weft_sdk::launch_option;

use crate::runner::{R, T};

/// The step being run (`line N: text`), for the watchdog to name when the game stops.
pub static STEP: Mutex<String> = Mutex::new(String::new());

/// The start of a run's error when the player died (`DeathWatch`): the run says nothing.
pub const VOID: &str = "VOID: ";

thread_local! {
    /// `allow_death`: a death is part of this script (it hurts or drops the player on purpose).
    static ALLOW_DEATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs a script's steps and stops them the frame the player is found dead, unless the script
/// said `allow_death`: a dead player's shots and benches measure the death screen.
struct DeathWatch<F> {
    t: T,
    steps: std::pin::Pin<Box<F>>,
    from: Duration,
}

impl<F: std::future::Future<Output = R>> std::future::Future for DeathWatch<F> {
    type Output = R;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<R> {
        let me = &mut *self;
        if me.t.flag(cf::DEAD) && !ALLOW_DEATH.with(|a| a.get()) {
            let s = me.t.state();
            let msg = format!(
                "{VOID}player died at {:.1} s into the script, during {}, at {:.1} {:.1} {:.1}; the run stops here (allow_death if it is meant)",
                (crate::runner::script_clock() - me.from).as_secs_f32(),
                STEP.lock().map(|s| s.clone()).unwrap_or_default(),
                s.pos.x,
                s.pos.y,
                s.pos.z
            );
            weft_sdk::warn!("{msg}");
            return std::task::Poll::Ready(Err(msg));
        }
        me.steps.as_mut().poll(cx)
    }
}

/// Every command `run_lines` knows; a new one goes here too (the test `every_command_is_listed`
/// reads this file). Some come from branches not merged yet (`await_ui` to `await_file` from
/// Phase 3's portal checks, `chatf` from Phase 4's), so the check doesn't reject their scripts.
const COMMANDS: &[&str] = &[
    "wait",
    "loaded",
    "idle",
    "press",
    "hold",
    "click",
    "cursor",
    "motion",
    "facing",
    "scroll",
    "type",
    "key",
    "look",
    "chat",
    "say_config",
    "set_config",
    "compare",
    "hour",
    "shot",
    "bench",
    "bench_bg",
    "host",
    "join",
    "open",
    "leave",
    "tap",
    "tap_once",
    "tap_beside",
    "origin",
    "clight",
    "where",
    "entities",
    "rec",
    "via",
    "travel",
    "glide",
    "expect",
    "until",
    "quit",
    "await_ui",
    "screen",
    "peek",
    "type_file",
    "close",
    "mark",
    "await_file",
    "chatf",
    "op",
    "respawn",
    "aim",
    "aim_block",
    "live",
    "reload_pack",
    "lod_settled",
    "fly",
    "allow_death",
    // Run by `run_lines` all along but missing here, so the check before the run refused them
    // as unknown (11-29).
    "view",
    "clouds",
    "vsync",
    "occlusion",
    "capture",
    "open_shots",
];
/// Commands that mean nothing without an argument.
const NEED_ARGS: &[&str] = &[
    "op",
    "clight",
    "wait",
    "press",
    "hold",
    "type",
    "key",
    "look",
    "chat",
    "say_config",
    "set_config",
    "compare",
    "hour",
    "shot",
    "host",
    "join",
    "open",
    "tap",
    "tap_once",
    "tap_beside",
    "via",
    "expect",
    "until",
    "live",
    "peek",
    "capture",
    "open_shots",
];

/// Every problem the script has before it runs: unknown commands, missing arguments, conditions
/// that can't be read.
pub fn preflight(src: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let pins = launch_pins();
    for (n, raw) in src.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        if !COMMANDS.contains(&cmd) {
            bad.push(format!("line {}: unknown command '{cmd}'", n + 1));
        } else if NEED_ARGS.contains(&cmd) && rest.is_empty() {
            bad.push(format!("line {}: '{cmd}' needs an argument", n + 1));
        } else if cmd == "expect" || cmd == "until" {
            let (cond, _) = split_within(rest);
            if let Err(e) = Cond::parse(cond) {
                bad.push(format!("line {}: {e}", n + 1));
            }
        } else if let Some(e) = refused_by_launch(cmd, rest, &pins) {
            bad.push(format!("line {}: {e}", n + 1));
        }
    }
    bad
}

/// Settings this run's launch holds (`config::override_for_run` in the engine): the setting, its
/// value as given and the option that gave it.
pub fn launch_pins() -> Vec<(String, String, String)> {
    pins_from(&std::env::args().collect::<Vec<_>>())
}

/// `launch_pins` from a command line, as the game reads it: `--no-vsync`, `--view n`,
/// `--renderer r`, then the last `--config a=b,c=d` (one list: a second `--config` replaces it).
fn pins_from(args: &[String]) -> Vec<(String, String, String)> {
    let mut pins: Vec<(String, String, String)> = Vec::new();
    let mut config = None;
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--no-vsync" => pins.push(("core:vsync".into(), "false".into(), "--no-vsync".into())),
            "--view" => {
                pins.push(("core:view_distance".into(), next.clone(), format!("--view {next}")));
                i += 1;
            }
            "--renderer" => {
                pins.push(("core:renderer".into(), next.clone(), format!("--renderer {next}")));
                i += 1;
            }
            "--config" => {
                config = Some(next);
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    for (k, v) in config
        .iter()
        .flat_map(|l| l.split(','))
        .filter_map(|kv| kv.split_once('='))
    {
        let (k, v) = (k.trim(), v.trim());
        pins.push((k.to_string(), v.to_string(), format!("--config {k}={v}")));
    }
    pins
}

/// The setting a script line changes and the value it gives, for lines that change one.
fn sets(cmd: &str, rest: &str) -> Option<(String, String)> {
    let rest = rest.trim();
    Some(match cmd {
        "set_config" => {
            let (name, value) = rest.split_once(' ').unwrap_or((rest, "0"));
            (name.trim().to_string(), value.trim().to_string())
        }
        "view" => ("core:view_distance".into(), rest.into()),
        "clouds" => ("core:cloud_distance".into(), rest.into()),
        "vsync" => ("core:vsync".into(), (rest == "on").to_string()),
        "occlusion" => ("core:occlusion_culling".into(), (rest == "on").to_string()),
        _ => return None,
    })
}

/// Two setting values as the same: numbers by value, `true`/`on` as 1 and `false`/`off` as 0.
fn same_value(a: &str, b: &str) -> bool {
    let num = |v: &str| match v.trim().to_lowercase().as_str() {
        "true" | "on" => Some(1.0),
        "false" | "off" => Some(0.0),
        t => t.parse::<f64>().ok(),
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => a.trim() == b.trim(),
    }
}

/// Why a line that changes a setting the launch holds is refused: the engine would keep the
/// launch's value and the run go on as if it took (11-27, d44a's view 32 stayed 16; 11-29).
fn refused_by_launch(cmd: &str, rest: &str, pins: &[(String, String, String)]) -> Option<String> {
    let (name, value) = sets(cmd, rest)?;
    let (_, held, by) = pins.iter().rev().find(|p| p.0 == name)?;
    (!same_value(held, &value)).then(|| {
        format!("'{cmd} {rest}' changes {name}, which the launch holds at {held} ({by}): the engine would ignore it; drop it from the launch or from the script")
    })
}

/// Lines that run but probably don't do what was meant: a click or use while the last `look`
/// pointed up (a positive pitch is up, so a script aiming at the ground clicks the sky).
pub fn lint(src: &str) -> Vec<String> {
    let mut warn = Vec::new();
    let mut up: Option<(usize, f32)> = None;
    for (n, raw) in src.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "look" => {
                let pitch = rest
                    .split_whitespace()
                    .nth(1)
                    .and_then(|p| p.parse::<f32>().ok())
                    .unwrap_or(0.0);
                up = (pitch > 0.0).then_some((n + 1, pitch));
            }
            "via" | "travel" | "glide" => up = None,
            "click" | "press" | "hold" => {
                let aims = cmd == "click" || rest.contains("core:attack") || rest.contains("core:use");
                if let (true, Some((at, pitch))) = (aims, up) {
                    warn.push(format!(
                        "line {}: '{line}' while looking UP (pitch +{pitch} at line {at}); a negative pitch looks down",
                        n + 1
                    ));
                }
            }
            _ => {}
        }
    }
    warn
}

/// `cond within 12` → (`cond`, 12 s); 30 s without it.
fn split_within(rest: &str) -> (&str, f32) {
    match rest.rsplit_once(" within ") {
        Some((c, s)) if s.trim().parse::<f32>().is_ok() => (c.trim(), s.trim().parse().unwrap_or(30.0)),
        _ => (rest, 30.0),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Cmp {
    fn parse(s: &str) -> Option<Cmp> {
        Some(match s {
            "<" => Cmp::Lt,
            "<=" => Cmp::Le,
            ">" => Cmp::Gt,
            ">=" => Cmp::Ge,
            "=" | "==" => Cmp::Eq,
            "!=" => Cmp::Ne,
            _ => return None,
        })
    }
    fn holds(self, a: f32, b: f32) -> bool {
        match self {
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Gt => a > b,
            Cmp::Ge => a >= b,
            Cmp::Eq => (a - b).abs() < 1e-3,
            Cmp::Ne => (a - b).abs() >= 1e-3,
        }
    }
}

/// A coordinate: a number, or `~` / `~n` off the player's feet.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Coord {
    At(f64),
    Off(f64),
}

impl Coord {
    fn parse(s: &str) -> Option<Coord> {
        match s.strip_prefix('~') {
            Some("") => Some(Coord::Off(0.0)),
            Some(n) => n.parse().ok().map(Coord::Off),
            None => s.parse().ok().map(Coord::At),
        }
    }
    fn at(self, feet: f64) -> f64 {
        match self {
            Coord::At(v) => v,
            Coord::Off(d) => feet + d,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Cond {
    Block([Coord; 3], String),
    Near([Coord; 3], f64),
    Flag(&'static str, u32, bool),
    Mode(u32),
    Health(Cmp, f32),
    Fps(Cmp, f32),
    Chat(String),
    Screen(String),
    Players(u32),
    /// Nothing compiling behind (`ClientState::shaders_compiling` 0).
    Warmed,
    Compiling(Cmp, f32),
}

impl Cond {
    fn parse(text: &str) -> Result<Cond, String> {
        let w: Vec<&str> = text.split_whitespace().collect();
        let what = w.first().copied().unwrap_or("");
        let coords = |from: usize| -> Option<[Coord; 3]> {
            Some([Coord::parse(w.get(from)?)?, Coord::parse(w.get(from + 1)?)?, Coord::parse(w.get(from + 2)?)?])
        };
        let cmp = || -> Option<(Cmp, f32)> { Some((Cmp::parse(w.get(1)?)?, w.get(2)?.parse().ok()?)) };
        let bad = |form: &str| format!("condition '{text}': want {form}");
        Ok(match what {
            "block" => match (coords(1), w.get(4)) {
                (Some(p), Some(name)) => Cond::Block(p, name.to_string()),
                _ => return Err(bad("block x y z name")),
            },
            "near" => match coords(1) {
                Some(p) => Cond::Near(p, w.get(4).and_then(|r| r.parse().ok()).unwrap_or(1.5)),
                None => return Err(bad("near x y z [r]")),
            },
            "on_ground" => Cond::Flag("on the ground", cf::ON_GROUND, true),
            "flying" => Cond::Flag("flying", cf::FLYING, true),
            "dead" => Cond::Flag("dead", cf::DEAD, true),
            "alive" => Cond::Flag("alive", cf::DEAD, false),
            "pack_ready" => Cond::Flag("pack ready", cf::PACK_READY, true),
            // chiacraft (index-wait, 12-09): no saved LOD (far index) rebuild running; give `within`.
            "lod_index_built" => Cond::Flag("lod index built", cf::LOD_INDEX_BUILT, true),
            "warmed" => Cond::Warmed,
            // `compiling 0` or `compiling < 2`.
            "compiling" => match (w.get(1).and_then(|v| v.parse().ok()), cmp()) {
                (Some(v), _) if w.len() == 2 => Cond::Compiling(Cmp::Eq, v),
                (_, Some((c, v))) => Cond::Compiling(c, v),
                _ => return Err(bad("compiling n | compiling <op> n")),
            },
            "mode" => match w.get(1).copied() {
                Some("survival") => Cond::Mode(0),
                Some("creative") => Cond::Mode(1),
                Some("spectator") => Cond::Mode(2),
                _ => return Err(bad("mode survival|creative|spectator")),
            },
            "health" => cmp()
                .map(|(c, v)| Cond::Health(c, v))
                .ok_or_else(|| bad("health <op> n"))?,
            "fps" => cmp()
                .map(|(c, v)| Cond::Fps(c, v))
                .ok_or_else(|| bad("fps <op> n"))?,
            "chat" if w.len() > 1 => Cond::Chat(text["chat".len()..].trim().to_lowercase()),
            "screen" if w.len() == 2 => Cond::Screen(w[1].to_string()),
            "players" => match w.get(1).and_then(|n| n.parse().ok()) {
                Some(n) => Cond::Players(n),
                None => return Err(bad("players n")),
            },
            _ => return Err(format!("unknown condition '{text}'")),
        })
    }

    /// Whether it holds now, and what was there instead.
    async fn check(&self, t: &T) -> Result<(bool, String), String> {
        let s = t.state();
        let feet = [s.pos.x.floor(), s.pos.y.floor(), s.pos.z.floor()];
        Ok(match self {
            Cond::Block(p, want) => {
                let at = [p[0].at(feet[0]) as i32, p[1].at(feet[1]) as i32, p[2].at(feet[2]) as i32];
                let got = t.block(at).await?;
                (block_matches(&got, want), format!("{got} at {} {} {}", at[0], at[1], at[2]))
            }
            Cond::Near(p, r) => {
                let at = [p[0].at(s.pos.x), p[1].at(s.pos.y), p[2].at(s.pos.z)];
                let d = ((s.pos.x - at[0]).powi(2) + (s.pos.y - at[1]).powi(2) + (s.pos.z - at[2]).powi(2)).sqrt();
                (d <= *r, format!("at {:.2} {:.2} {:.2}, {d:.2} away", s.pos.x, s.pos.y, s.pos.z))
            }
            Cond::Flag(_, f, want) => (t.flag(*f) == *want, format!("flags {:#x}", s.flags)),
            Cond::Mode(m) => (s.mode == *m, format!("mode {}", s.mode)),
            Cond::Health(c, v) => (c.holds(s.health, *v), format!("health {}", s.health)),
            Cond::Fps(c, v) => (c.holds(s.fps, *v), format!("fps {:.1}", s.fps)),
            Cond::Chat(want) => {
                let mut last = String::new();
                for i in 0..100 {
                    let line = t.c().chat_line(i);
                    if line.is_empty() {
                        break;
                    }
                    if line.to_lowercase().contains(want.as_str()) {
                        return Ok((true, line));
                    }
                    if i == 0 {
                        last = line;
                    }
                }
                (false, format!("last chat line '{last}'"))
            }
            Cond::Screen(name) => {
                let now = t.c().screen();
                let shown = if now.is_empty() { "none".to_string() } else { now };
                (shown == *name, format!("screen {shown}"))
            }
            Cond::Players(n) => {
                let got: u32 = t.op("players").await?.trim().parse().unwrap_or(0);
                (got >= *n, format!("{got} players"))
            }
            Cond::Warmed => (s.shaders_compiling == 0, shader_note(t)),
            Cond::Compiling(c, v) => (c.holds(s.shaders_compiling as f32, *v), shader_note(t)),
        })
    }

    /// How long `until` waits without `within`: `warmed` 600 s, the others 30. A pack's shaders not
    /// yet in the pipeline cache compile cold for minutes (a launch with `core:hdr_world=false`, whose
    /// variants the cache lacked, took 38 s on the 5090's quiet batch and failed a 30 s wait by one
    /// second, hv1202 12-02; the whole pack cold took 7 minutes, 11-29).
    fn default_within(&self) -> f32 {
        match self {
            Cond::Warmed => 600.0,
            Cond::Flag(_, cf::LOD_INDEX_BUILT, _) => 600.0,
            _ => 30.0,
        }
    }

    /// How long it must hold in a row for `until`: `warmed` 2 s, so a frame between one compile
    /// ending and the next starting (the calm variants after the pack's swap) is not taken for done.
    fn settle(&self) -> Duration {
        match self {
            Cond::Warmed => Duration::from_secs(2),
            _ => Duration::ZERO,
        }
    }
}

/// The shader state as a script sees it, for `until` and `expect` lines.
fn shader_note(t: &T) -> String {
    let s = t.state();
    format!("{} compiling behind, pack {}", s.shaders_compiling, if s.flags & cf::PACK_READY != 0 { "ready" } else { "not ready" })
}

/// `want` names the block the server reports (`base:furnace[facing=north,lit=true]`): the whole
/// name, the name without its namespace, or the name with some of its properties.
fn block_matches(got: &str, want: &str) -> bool {
    let (g_name, g_props) = got.split_once('[').unwrap_or((got, ""));
    let (w_name, w_props) = want.split_once('[').unwrap_or((want, ""));
    let name_ok = g_name == w_name || (!w_name.contains(':') && g_name.rsplit(':').next() == Some(w_name));
    let have: Vec<&str> = g_props.trim_end_matches(']').split(',').collect();
    name_ok
        && w_props
            .trim_end_matches(']')
            .split(',')
            .filter(|p| !p.is_empty())
            .all(|p| have.contains(&p))
}

pub async fn run(t: T, src: String) -> R {
    // Warnings first: they matter most when the script also has errors to fix.
    for w in lint(&src) {
        weft_sdk::warn!("script: {w}");
    }
    for (name, value, by) in launch_pins() {
        weft_sdk::info!("script: the launch holds {name} = {value} ({by}) for the run");
    }
    let bad = preflight(&src);
    if !bad.is_empty() {
        return Err(format!("the script has {} bad line(s): {}", bad.len(), bad.join("; ")));
    }
    ALLOW_DEATH.with(|a| a.set(false));
    let watch = DeathWatch { t: t.clone(), steps: Box::pin(run_lines(t, src)), from: crate::runner::script_clock() };
    // A step that stops the run names its line (a death names it in its own words).
    watch
        .await
        .map_err(|e| if e.starts_with(VOID) { e } else { format!("{}: {e}", STEP.lock().map(|s| s.clone()).unwrap_or_default()) })
}

/// Until the player is in the world (at once once joined). An imported world at view 64 can take
/// minutes to enter on a cold disk, so the wait is long.
async fn joined(t: &T) -> R {
    if t.flag(cf::JOINED) {
        return Ok(());
    }
    t.until("the world joined", Duration::from_secs(900), |t| t.flag(cf::JOINED))
        .await
}

/// A `bench` starts no sooner than this after the last world load (`loaded`, `idle`, `open`,
/// `join`), teleport (`chat /tp`) or setting change (`set_config`, `view`): a shorter settle
/// measured the first arm of a pair slow (bench windows 12-06: three 10 s pairs after 20 s, the
/// first arm 0.05-0.07 ms slower every time at 6.4 ms a frame). `bench_bg` (in flight) doesn't wait.
const BENCH_SETTLE_S: f32 = 60.0;

/// The commands after which a bench waits out [`BENCH_SETTLE_S`].
fn unsettles(cmd: &str, rest: &str) -> bool {
    match cmd {
        "loaded" | "idle" | "open" | "open_shots" | "join" | "set_config" | "view" => true,
        "chat" | "chatf" => {
            let text = if cmd == "chatf" { rest.split_once(' ').map_or("", |(_, t)| t) } else { rest };
            let text = text.trim_start();
            text.starts_with("/tp ") || text.starts_with("/teleport ") || text.starts_with("/tk tp ")
        }
        _ => false,
    }
}

async fn run_lines(t: T, src: String) -> R {
    let started = Instant::now();
    let mut settle_from: Option<(Instant, usize)> = None;
    let mut via: Vec<[f64; 5]> = Vec::new();
    let mut origin = [0.0f64; 3];
    let mut compare_on = false;
    for (n, line) in src.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(mut s) = STEP.lock() {
            *s = format!("line {} '{line}'", n + 1);
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let nums: Vec<f32> = rest
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();
        let num = |i: usize, d: f32| nums.get(i).copied().unwrap_or(d);
        match cmd {
            "wait" => t.secs(num(0, 1.0)).await?,
            "loaded" => {
                t.loaded_within(num(0, 60.0)).await?;
                weft_sdk::info!("script: loaded at {:.2} s", started.elapsed().as_secs_f32());
                // `--config testkit:compare_mode=1`: compare mode from the first load on.
                if crate::compare::COMPARE_MODE.get() && !compare_on {
                    compare_on = true;
                    weft_sdk::info!("script: {}", crate::compare::apply(&t.c(), true, ""));
                }
            }
            // `compare on [overrides]` / `compare off`: compare mode (`compare.rs`).
            "compare" => {
                let (state, overrides) = rest.split_once(' ').unwrap_or((rest, ""));
                compare_on = state == "on";
                weft_sdk::info!("script: {}", crate::compare::apply(&t.c(), compare_on, overrides));
            }
            // `hour 18`: the clock to that hour and frozen there, the sky settled (`/time set`,
            // a second, `/tick freeze`, 8 s): the hour-shot recipe in one step.
            "hour" => {
                t.c().say("/tick unfreeze");
                t.c()
                    .say(&format!("/time set {}", crate::compare::hour_ticks(num(0, 12.0))));
                t.secs(1.0).await?;
                t.c().say("/tick freeze");
                t.secs(8.0).await?;
            }
            "idle" => {
                t.idle().await?;
                let s = t.state();
                weft_sdk::info!("script: idle at {:.2} s", started.elapsed().as_secs_f32());
                weft_sdk::info!(
                    "load: {} cubes on client ({} of them made on the GPU, {} differing from the CPU), server generated {} ({:.0} us each on a worker), inserted {} ({:.0} us each on the server thread)",
                    s.cubes,
                    s.gpu_cubes,
                    s.gpu_mismatches,
                    s.generated,
                    s.gen_us,
                    s.inserted,
                    s.insert_us
                );
            }
            // `lod_settled [secs]`: waits, up to secs (default 120), until every far tile the
            // view wants is made, and logs how long that took; past the limit it logs so and goes
            // on (chiacraft, lod-ab: shots independent of the PC's load). The near cubes too:
            // meshed, the server idle and the client's cube count still for 2 s (lu23 on23b: a
            // busy PC's `idle` let shots go with a fifth of the cubes missing, caves showing).
            "lod_settled" => {
                let limit = Duration::from_secs_f32(num(0, 120.0));
                let from = std::time::Instant::now();
                let (mut lod_at, mut cubes_at) = (None, None);
                let (mut count, mut still, mut both) = (u32::MAX, std::time::Instant::now(), false);
                while !both && from.elapsed() < limit {
                    t.frames(1).await?;
                    let cubes = t.state().cubes;
                    if cubes != count {
                        (count, still) = (cubes, std::time::Instant::now());
                    }
                    if lod_at.is_none() && t.flag(cf::LOD_SETTLED) {
                        lod_at = Some(from.elapsed().as_secs_f32());
                    }
                    let near = t.flag(cf::LOADED) && t.flag(cf::IDLE) && still.elapsed() >= Duration::from_secs(2);
                    if cubes_at.is_none() && near {
                        cubes_at = Some(from.elapsed().as_secs_f32());
                    }
                    // Both at once: cubes still arriving after an early quiet spell keep it waiting.
                    both = near && t.flag(cf::LOD_SETTLED);
                }
                let took = from.elapsed().as_secs_f32();
                let at = |x: Option<f32>| x.map_or("NOT".to_string(), |s| format!("{s:.2} s"));
                if both {
                    weft_sdk::info!(
                        "script: lod settled after {took:.2} s (far tiles {}, near cubes {}, {count} cubes)",
                        at(lod_at),
                        at(cubes_at)
                    );
                } else {
                    weft_sdk::info!(
                        "script: lod NOT settled after {took:.2} s (limit; far tiles {}, near cubes {}, {count} cubes)",
                        at(lod_at),
                        at(cubes_at)
                    );
                }
                // chiacraft (lod-ab 11-29): the same counted from the last `rec ... stop`, if any.
                if let Some(w) = crate::runner::STOP_WATCH.with(|w| w.borrow_mut().take()) {
                    weft_sdk::info!(
                        "script: from the stop: far tiles {}, cube count last changed {:.2} s ({} cubes){}",
                        at(w.far),
                        w.last_change,
                        w.cubes,
                        if both { "" } else { " (not settled)" }
                    );
                }
            }
            "press" => t.hold(rest, 0.0),
            // Holds for its seconds before the next line, unless `nowait` (then the next lines run
            // while it is held: steering while walking).
            "hold" => {
                let mut w = rest.split_whitespace();
                let action = w.next().unwrap_or("");
                let secs: f32 = w.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
                let nowait = w.next() == Some("nowait");
                t.hold(action, secs);
                if !nowait {
                    t.secs(secs).await?;
                }
            }
            "click" => t.c().input_click(num(0, 0.0) as u32, num(1, 0.0)),
            "cursor" => t.c().input_cursor(num(0, 0.5), num(1, 0.5)),
            // chiacraft (mouse-look 12-06): a raw mouse move in device counts; `facing` logs the look.
            "motion" => t.c().input_motion(num(0, 0.0), num(1, 0.0)),
            "facing" => {
                let s = t.state();
                weft_sdk::info!("script: facing yaw {:.3} pitch {:.3} {rest}", s.yaw.to_degrees(), s.pitch.to_degrees());
            }
            "scroll" => t.c().input_scroll(num(0, -1.0)),
            "type" => t.c().input_type(rest),
            "key" => {
                let (name, secs) = rest
                    .split_once(' ')
                    .map_or((rest, 0.0), |(n, s)| (n, s.trim().parse().unwrap_or(0.0)));
                if !t.c().input_key(name, secs) {
                    t.fail(format!("unknown key {name}"));
                }
            }
            "look" => t.c().set_look(num(0, 0.0), num(1, 0.0)),
            // A command said before the player is in the world was lost (join-speed 12-03: a script's
            // first `chat /tk mode spectator` ran during the join, the player stayed in survival and
            // fell): chat and op wait for the join first.
            "chat" => {
                joined(&t).await?;
                t.c().say(rest)
            }
            "chatf" => {
                joined(&t).await?;
                let (file, text) = rest.split_once(' ').unwrap_or((rest, ""));
                let mut content = String::new();
                t.until("chat file", Duration::from_secs(120), |_| {
                    content = std::fs::read_to_string(file)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    !content.is_empty()
                })
                .await?;
                t.c().say(&text.replace("{}", &content));
            }
            "op" => {
                joined(&t).await?;
                let answer = t.op(rest).await?;
                weft_sdk::info!("op {rest}:\n{answer}");
            }
            // `view 64 vsync off`-like settings, past what `same_conditions` fixed.
            "view" => weft_sdk::settings::VIEW_DISTANCE.set(rest.parse().map_err(|_| "view: a number")?),
            "clouds" => weft_sdk::settings::CLOUD_DISTANCE.set(rest.parse().map_err(|_| "clouds: a distance in blocks")?),
            "vsync" => weft_sdk::settings::VSYNC.set(rest == "on"),
            "occlusion" => {
                static OCCLUSION: weft_sdk::Config<bool> = weft_sdk::Config::named("core:occlusion_culling");
                OCCLUSION.set(rest == "on");
            }
            "say_config" => {
                let cfg = weft_sdk::Config::<f64>::named(Box::leak(rest.to_string().into_boxed_str()));
                t.c().say(&format!("config {rest} = {}", cfg.get()));
            }
            // `set_config base:fx_reflect 0`: changes a setting mid-run, so one run benches each
            // effect on and off over the same loaded world (Research round 16).
            // A value that isn't a number sets a text setting (`set_config core:resource_packs mcpack`):
            // read as a number it was 0, and the pack never loaded (the Look and Far view test packs, 11-05).
            "set_config" => {
                // Caught before the run starts too (`preflight`); here for `live` lines.
                if let Some(e) = refused_by_launch(cmd, rest, &launch_pins()) {
                    t.fail(e);
                    t.frames(1).await?;
                    continue;
                }
                let (name, value) = rest.split_once(' ').unwrap_or((rest, "0"));
                let name: &'static str = Box::leak(name.trim().to_string().into_boxed_str());
                // On and off as numbers (setting-costs 12-04): `set_config core:vsync false` went to
                // the text path, which a switch ignores, and logged "= false" while vsync stayed on.
                let number = match value.trim().to_lowercase().as_str() {
                    "true" | "on" => Ok(1.0),
                    "false" | "off" => Ok(0.0),
                    v => v.parse::<f64>(),
                };
                match number {
                    Ok(v) => {
                        let cfg = weft_sdk::Config::<f64>::named(name);
                        cfg.set(v);
                        let now = cfg.get();
                        weft_sdk::info!("set_config {} = {}", name, now);
                        // A launch flag (`--view 16` holds core:view_distance) or the setting's
                        // range keeps another value: say so, or the run goes on as if it took
                        // (11-27, RTX parity d44a's view 32 stayed 16 and lost a run).
                        if (now - v).abs() > 1e-9 {
                            weft_sdk::warn!(
                                "set_config {name} {v} did not take: still {now} (held by a launch flag such as --view or --config, or out of the setting's range)"
                            );
                        }
                    }
                    Err(_) => {
                        let cfg = weft_sdk::TextConfig::named(name);
                        cfg.set(value.trim());
                        let now = cfg.get();
                        weft_sdk::info!("set_config {} = {}", name, now);
                        if now != value.trim() {
                            weft_sdk::warn!(
                                "set_config {name} {} did not take: still {now} (held by a launch flag such as --config, or not an allowed value)",
                                value.trim()
                            );
                        }
                    }
                }
            }
            "shot" => {
                // The frame times over the 30 frames before each shot, so every look run gives
                // the costs of what it shows (Material maps, 11-27: the alone benches waited hours).
                let (mut gpu, mut frame, mut n) = (0.0f32, 0.0f32, 0u32);
                for _ in 0..30 {
                    t.frames(1).await?;
                    let st = t.state();
                    gpu += st.gpu_ms;
                    frame += st.frame_ms;
                    n += 1;
                }
                t.note(format!("shot {rest}: gpu {:.2} ms, frame {:.2} ms (30 frames)", gpu / n as f32, frame / n as f32));
                let path = match launch_option("shot-dir") {
                    Some(d) => format!("{d}/{rest}"),
                    None => rest.to_string(),
                };
                t.c().screenshot(&path);
            }
            // chiacraft: `capture start <name> [fps]` / `capture stop`: a clip of what is presented
            // (mp4 through ffmpeg, else PNG frames), written as the `--capture-*` options say.
            "capture" => {
                if !t.c().capture(rest) && rest.starts_with("start") {
                    t.fail(format!("line {}: capture {rest}: couldn't start (see the log)", n + 1));
                }
            }
            // A bench that goes on while the next lines run: for measuring while flying.
            "bench_bg" => {
                let (secs, label) = rest.split_once(' ').unwrap_or((rest, ""));
                t.c().bench(secs.parse().unwrap_or(5.0), label.trim());
            }
            "bench" => {
                let (secs, label) = rest.split_once(' ').unwrap_or((rest, ""));
                if let Some((from, at)) = settle_from {
                    let left = BENCH_SETTLE_S - from.elapsed().as_secs_f32();
                    if left > 0.05 {
                        weft_sdk::info!(
                            "script: bench {} waits {left:.1} s more: {BENCH_SETTLE_S:.0} s after line {} (a load, /tp or setting change) before it measures",
                            label.trim(),
                            at + 1
                        );
                        t.secs(left).await?;
                    }
                }
                t.bench(secs.parse().unwrap_or(5.0), label.trim()).await?;
            }
            "host" => {
                t.c().world_host();
                t.until("hosting", Duration::from_secs(60), |t| t.flag(cf::HOSTING))
                    .await?;
                let _ = std::fs::write(rest, t.c().ticket());
            }
            // chiacraft (ui-speed): `open_shots <world> <name> <n> <frames>`: `open`, with n shots
            // of the loading screens (<name>_1.png ..), one each <frames> frames, while the world opens.
            "open_shots" => {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                let [world, name, count, every] = parts[..] else {
                    return Err(format!("line {}: open_shots <world> <name> <n> <frames>", n + 1));
                };
                let (count, every): (u32, u64) = (count.parse().unwrap_or(4), every.parse().unwrap_or(20));
                t.c().world_open(world, 1);
                for i in 1..=count {
                    t.frames(every.max(1)).await?;
                    let path = match launch_option("shot-dir") {
                        Some(d) => format!("{d}/{name}_{i}.png"),
                        None => format!("{name}_{i}.png"),
                    };
                    t.note(format!("open_shots {name}_{i}: screen {}", t.c().screen()));
                    t.c().screenshot(&path);
                }
                t.until("the world open", Duration::from_secs(60), |t| t.flag(cf::JOINED))
                    .await?;
                t.loaded().await?;
            }
            "open" => {
                t.c().world_open(rest, 1);
                // The old world's client is gone by the next frames; then wait for the new one.
                t.frames(3).await?;
                t.until("the world open", Duration::from_secs(60), |t| t.flag(cf::JOINED))
                    .await?;
                t.loaded().await?;
            }
            "tap" => {
                // Clicked again while a rebuilding screen may have lost the click; done once the
                // screen changes or the element is gone (a button that did its job).
                let (screen, query) = rest.split_once(' ').ok_or("tap: a screen and an element")?;
                t.screen(screen).await?;
                if !t.click_ui(query, 0) {
                    continue;
                }
                for _ in 0..9 {
                    t.frames(15).await?;
                    if t.c().screen() != screen || !t.c().ui_click(query, 0) {
                        break;
                    }
                }
            }
            // One click, for what stays on screen and must happen once (a text field, "Ask").
            "tap_once" => {
                // Only the screen's name: a focused text field keeps a screen from ever being
                // "ready" (its caret redraws it).
                let (screen, query) = rest
                    .split_once(' ')
                    .ok_or("tap_once: a screen and an element")?;
                let name = screen.to_string();
                t.until(&format!("screen {screen}"), Duration::from_secs(60), move |t| t.c().screen() == name)
                    .await?;
                t.frames(15).await?;
                t.click_ui(query, 0);
                t.frames(15).await?;
            }
            // One click beside an element, `k` of its own widths from its left edge, across its
            // middle: a settings row's ‹ › buttons, which carry no id of their own, from its label.
            "tap_beside" => {
                let mut w = rest.split_whitespace();
                let screen = w
                    .next()
                    .ok_or("tap_beside: a screen, an element and a width")?
                    .to_string();
                let k: f32 = rest
                    .rsplit(' ')
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("tap_beside: a width last")?;
                let query = rest[screen.len()..rest.len() - rest.rsplit(' ').next().unwrap_or("").len()]
                    .trim()
                    .to_string();
                let name = screen.clone();
                t.until(&format!("screen {screen}"), Duration::from_secs(60), move |t| t.c().screen() == name)
                    .await?;
                t.frames(15).await?;
                match t.c().ui_rect(&query) {
                    Some(r) => {
                        t.c().input_cursor(r.x + r.w * k, r.y + r.h / 2.0);
                        t.frames(2).await?;
                        t.c().input_click(0, 0.0);
                    }
                    None => t.fail(format!("no UI element {query} on {screen}")),
                }
                t.frames(15).await?;
            }
            // Open, laid out (twice: bound texts fill in), closed; never a stop (the text-fit
            // sweep opens screens that may want a block or a creature behind them).
            "peek" => {
                let name = rest.to_string();
                if !t.c().menu_open(weft_sdk::Menu::generated(name.clone())) {
                    t.note(format!("peek: no screen {name}"));
                } else {
                    let end = t.state().frame + 240;
                    let want = name.clone();
                    t.until(&format!("peek {name}"), Duration::from_secs(30), move |t| t.c().screen() == want || t.state().frame >= end)
                        .await?;
                    if t.c().screen() != name {
                        t.note(format!("peek: {name} did not open"));
                    }
                    t.frames(20).await?;
                    t.c().input_key("Escape", 0.0);
                    t.frames(10).await?;
                    // A screen Escape doesn't close (death, loading): closed outright.
                    if t.c().screen() == name {
                        t.c().menu_close();
                        t.frames(10).await?;
                    }
                }
            }
            "screen" => {
                let screen = weft_sdk::Menu::generated(rest.to_string());
                if !t.c().menu_open(screen) {
                    t.fail(format!("no screen {rest}"));
                }
                t.screen(rest).await?;
            }
            "mark" => {
                if let Err(e) = std::fs::write(rest, "1") {
                    t.fail(format!("mark {rest}: {e}"));
                }
            }
            "await_file" => {
                let (path, secs) = rest.rsplit_once(' ').unwrap_or((rest, "120"));
                let path = path.to_string();
                let secs = secs.parse().unwrap_or(120.0);
                t.until(&format!("file {path}"), Duration::from_secs_f32(secs), move |_| std::path::Path::new(&path).exists())
                    .await?;
            }
            "leave" => {
                t.c().world_leave();
                t.screen("core:title").await?;
            }
            "join" => {
                let mut ticket = String::new();
                t.until("ticket file", Duration::from_secs(120), |_| {
                    ticket = std::fs::read_to_string(rest)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    !ticket.is_empty()
                })
                .await?;
                t.c().world_join(&ticket);
            }
            "origin" => origin = (t.state().pos).to_array(),
            "clight" => {
                let v: Vec<i32> = rest
                    .split_whitespace()
                    .filter_map(|w| w.parse().ok())
                    .collect();
                if v.len() != 6 {
                    t.fail(format!("clight wants x0 y0 z0 x1 y1 z1: '{line}'"));
                } else {
                    let c = t.c();
                    for y in v[1].min(v[4])..=v[1].max(v[4]) {
                        for z in v[2].min(v[5])..=v[2].max(v[5]) {
                            let row: String = (v[0].min(v[3])..=v[0].max(v[3]))
                                .map(|x| {
                                    c.light([x, y, z])
                                        .map_or('.', |l| char::from_digit((l & 0xFF).min(15), 16).unwrap_or('?'))
                                })
                                .collect();
                            weft_sdk::info!("clight y {y} z {z} x {} {row}", v[0].min(v[3]));
                        }
                    }
                }
            }
            "where" => {
                let s = t.state();
                weft_sdk::info!("script: where {:.3} {:.3} {:.3} {rest}", s.pos.x, s.pos.y, s.pos.z);
            }
            "entities" => entities(&t, num(0, 16.0)).await?,
            "rec" => {
                weft_sdk::info!("REC {rest}");
                // chiacraft (lod-ab 11-29): `rec leg <name> start|stop` times the leg's frames.
                let words: Vec<&str> = rest.split_whitespace().collect();
                if words.first() == Some(&"leg") && words.last() == Some(&"start") {
                    crate::runner::leg_start(&words[1..words.len() - 1].join(" "));
                }
                if words.first() == Some(&"leg") && words.last() == Some(&"stop") {
                    crate::runner::leg_stop();
                }
                // chiacraft (lod-ab 11-29): a leg's stop starts the stop watch `lod_settled` reads.
                if rest.split_whitespace().any(|w| w == "stop") {
                    let cubes = t.state().cubes;
                    crate::runner::STOP_WATCH.with(|w| {
                        *w.borrow_mut() =
                            Some(crate::runner::StopWatch { from: std::time::Instant::now(), far: None, cubes, last_change: 0.0 })
                    });
                }
            }
            "via" => match waypoint(origin, rest) {
                Some(mut w) => {
                    for k in 0..3 {
                        w[k] += origin[k];
                    }
                    via.push(w)
                }
                None => t.fail(format!("bad waypoint '{line}'")),
            },
            "travel" => {
                let eye = t.c().entity(0).map_or(1.62, |e| e.size.eye as f64);
                let s = t.state();
                let mut pts = vec![[s.pos.x, s.pos.y + eye, s.pos.z, (s.yaw as f64).to_degrees(), (s.pitch as f64).to_degrees()]];
                pts.append(&mut via);
                let linear = rest.split_whitespace().any(|w| w == "linear");
                fly(&t, pts, num(0, 5.0) as f64, eye, linear).await?;
            }
            "glide" => {
                let s = t.state();
                let from = [s.pos.x, s.pos.y + 0.0, s.pos.z];
                let eye = t.c().entity(0).map_or(1.62, |e| e.size.eye as f64);
                let a = [from[0], from[1] + eye, from[2], (s.yaw as f64).to_degrees(), (s.pitch as f64).to_degrees()];
                let b = [a[0], a[1], a[2], num(0, 0.0) as f64, num(1, 0.0) as f64];
                fly(&t, vec![a, b], num(2, 2.0) as f64, eye, false).await?;
            }
            "expect" => {
                let cond = Cond::parse(rest)?;
                let (ok, seen) = cond.check(&t).await?;
                if ok {
                    weft_sdk::info!("script: line {} expect {rest}: ok ({seen})", n + 1);
                } else {
                    t.fail(format!("line {} expect {rest}: {seen}", n + 1));
                }
            }
            "until" => {
                let (text, secs) = split_within(rest);
                let cond = Cond::parse(text)?;
                let secs = if text == rest { cond.default_within() } else { secs };
                let waited = crate::runner::script_clock();
                let deadline = waited + Duration::from_secs_f32(secs);
                let mut since: Option<Duration> = None;
                loop {
                    let (now, seen) = cond.check(&t).await?;
                    // Held `settle` in a row (`warmed`), at once for the others.
                    let ok = now && crate::runner::script_clock() - *since.get_or_insert_with(crate::runner::script_clock) >= cond.settle();
                    if !now {
                        since = None;
                    }
                    let index = matches!(cond, Cond::Flag(_, cf::LOD_INDEX_BUILT, _));
                    if ok {
                        weft_sdk::info!(
                            "script: line {} until {text}: met after {:.1} s ({:.1} s into the script; {seen})",
                            n + 1,
                            (crate::runner::script_clock() - waited).as_secs_f32(),
                            started.elapsed().as_secs_f32()
                        );
                        // chiacraft (index-wait): one line to grep, so a slow rebuild shows in the run.
                        if index {
                            weft_sdk::info!(
                                "script: lod index built at {:.1} s (waited {:.1} s)",
                                started.elapsed().as_secs_f32(),
                                (crate::runner::script_clock() - waited).as_secs_f32()
                            );
                        }
                        break;
                    }
                    if crate::runner::script_clock() > deadline {
                        if index {
                            return Err(format!(
                                "lod index NOT built within {secs} s: the saved LOD rebuild is still running; the run stops here ({seen})"
                            ));
                        }
                        return Err(format!("until {text}: not within {secs} s ({seen})"));
                    }
                    t.secs(0.25).await?;
                }
            }
            "respawn" => t.c().respawn(),
            "aim" => aim(&t, num(0, 8.0)),
            "aim_block" => aim_block(&t, [num(0, 0.0), num(1, 0.0), num(2, -1.0)], num(3, 0.5), num(4, 1.62)),
            "live" => {
                let (file, mins) = rest.split_once(' ').unwrap_or((rest, ""));
                live(&t, file.trim(), mins.trim().parse().unwrap_or(20.0)).await?;
            }
            "reload_pack" => {
                let msg = reload_pack(&t, rest)?;
                weft_sdk::info!("script: {msg}");
                // The engine holds the reload until the world is settled; then the pipelines build.
                t.secs(3.0).await?;
            }
            "allow_death" => {
                let on = rest != "off";
                ALLOW_DEATH.with(|a| a.set(on));
                weft_sdk::info!("script: allow_death {}", if on { "on: a death goes on with the script" } else { "off: a death stops it" });
            }
            // Creative, flying on, and checked: test flights (Ronald prefers creative to spectator;
            // a spectator is left out of the server's world visits, `w.players()`).
            "fly" => {
                let on = rest != "off";
                if t.state().mode != 1 {
                    t.op("mode creative").await?;
                    t.until("creative", Duration::from_secs(10), |t| t.state().mode == 1)
                        .await?;
                }
                // Physics lands a flying player who stands on the ground (its next tick), and a mode
                // just changed may undo it once its flight comes a tick later: lifted half a block,
                // and set again until it has held 10 frames (g6, 11-29: one set on the ground was
                // undone).
                let (mut held, deadline) = (0u32, crate::runner::script_clock() + Duration::from_secs(10));
                while held < 10 {
                    if crate::runner::script_clock() > deadline {
                        return Err(format!(
                            "fly: {} not held within 10 s (flags {:#x}, mode {})",
                            if on { "flying" } else { "not flying" },
                            t.state().flags,
                            t.state().mode
                        ));
                    }
                    if t.flag(cf::FLYING) == on {
                        held += 1;
                    } else {
                        held = 0;
                        let s = t.state();
                        let lift = if on && t.flag(cf::ON_GROUND) { 0.5 } else { 0.0 };
                        let m = weft_sdk::abi::control_mask::FLYING
                            | if on { weft_sdk::abi::control_mask::POS | weft_sdk::abi::control_mask::VEL } else { 0 };
                        t.c().control(&weft_sdk::abi::PlayerControl {
                            mask: m,
                            flying: on as u32,
                            pos: [s.pos.x, s.pos.y + lift, s.pos.z].into(),
                            vel: [0.0; 3].into(),
                            ..weft_sdk::abi::PlayerControl::DEFAULT
                        });
                    }
                    t.frames(1).await?;
                }
                let s = t.state();
                weft_sdk::info!(
                    "script: fly {}: mode {} flying {} at {:.1} {:.1} {:.1}",
                    if on { "on" } else { "off" },
                    s.mode,
                    t.flag(cf::FLYING),
                    s.pos.x,
                    s.pos.y,
                    s.pos.z
                );
            }
            "quit" => return Ok(()),
            _ => t.fail(format!("unknown script line '{line}'")),
        }
        if unsettles(cmd, rest) {
            settle_from = Some((Instant::now(), n));
        }
        // One step per frame.
        t.frames(1).await?;
    }
    Ok(())
}

/// The live mode (`live <file> [minutes]`): the game stays open and each line appended to `file`
/// runs as a script step, its result appended to `<file>.out` (`> line`, then `ok` or `err ...`).
/// A failing line is reported and the next one runs. It ends on a `quit` line or after `mins`
/// minutes with no new line, and the script goes on with its next step (a `quit`, for the run to
/// end). Lines already in the file when it starts are skipped: only new ones run. For tuning a
/// look by hand on the PC without a launch per change (Planner, 11-23).
async fn live(t: &T, file: &str, mins: f32) -> R {
    use std::io::Write;
    let out_path = format!("{file}.out");
    let say = |msg: &str| {
        weft_sdk::info!("live: {msg}");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&out_path)
        {
            let _ = writeln!(f, "{msg}");
        }
    };
    let mut seen = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let mut last = Instant::now();
    let idle = Duration::from_secs_f32(mins.max(0.5) * 60.0);
    say(&format!("ready: reading {file} from byte {seen}, {mins} min idle ends it"));
    loop {
        t.secs(0.5).await?;
        if last.elapsed() > idle {
            say("idle: no new line, live mode ends");
            return Ok(());
        }
        // A `stop` file beside the command file ends it too (Tester 2's way to stop a live game).
        if std::path::Path::new(file).with_file_name("stop").exists() {
            say("stop: the stop file is there, live mode ends");
            return Ok(());
        }
        let Ok(text) = std::fs::read(file) else { continue };
        if (text.len() as u64) < seen {
            // The file was replaced: from its start.
            seen = 0;
        }
        let new = &text[seen as usize..];
        // Whole lines only: a line still being written waits for its newline.
        let Some(end) = new.iter().rposition(|&b| b == b'\n') else { continue };
        let lines = String::from_utf8_lossy(&new[..=end]).into_owned();
        seen += end as u64 + 1;
        last = Instant::now();
        for line in lines.lines() {
            let l = line.split('#').next().unwrap_or("").trim();
            if l.is_empty() {
                continue;
            }
            say(&format!("> {l}"));
            if l == "quit" {
                say("quit: live mode ends");
                return Ok(());
            }
            if let Some(bad) = preflight(l).first() {
                say(&format!("err {bad}"));
                continue;
            }
            let step: std::pin::Pin<Box<dyn std::future::Future<Output = R>>> = Box::pin(run_lines(t.clone(), l.to_string()));
            match step.await {
                Ok(()) => say("ok"),
                Err(e) => say(&format!("err {e}")),
            }
            last = Instant::now();
        }
    }
}

/// `reload_pack <dir>`: the pack files in `dir` (`*.wgsl`, `pack.cfg`) over the shader pack in use,
/// then a reload. Only a variant (`chiacraft_<x>`, `--shader-pack chiacraft_live`): chiacraft's
/// own folder is the game's, written again at each start.
fn reload_pack(t: &T, dir: &str) -> Result<String, String> {
    let pack = weft_sdk::settings::SHADER_PACK.get();
    if !pack.starts_with("chiacraft_") {
        return Err(format!("reload_pack: the pack in use is '{pack}', not a variant (run with --shader-pack chiacraft_live)"));
    }
    let to = std::path::Path::new(&t.c().run_dir())
        .join("shaderpacks")
        .join(&pack);
    let mut n = 0;
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("reload_pack: {dir}: {e}"))?
        .flatten()
    {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".wgsl") || name == "pack.cfg" {
            std::fs::copy(&p, to.join(&name)).map_err(|e| format!("reload_pack: {name}: {e}"))?;
            n += 1;
        }
    }
    t.c().reload_assets();
    Ok(format!("reload_pack: {n} file(s) from {dir} into {}, reloading", to.display()))
}

/// Every entity within `r` blocks, one line each: where the server has it and where this client
/// does (or that it doesn't), the client's block under its feet and light there. For "the server
/// has it, the client draws nothing".
/// Faces the nearest living creature within `r` the client knows (more than 1 health at most:
/// not items, arrows or graves), at its middle: a scripted fighter's aim.
/// `aim_block <dx> <dy> <dz> [h] [eye]`: look at the middle of the block that far from the
/// player's own (its x and z middle, `h` of the way up it), so a thin thing on the ground there (a
/// fallen branch, a bone, 1-2 px tall) is hit wherever in its block the player stands; a fixed
/// `look` pitch lands past it unless the player is centred. `eye`: the eye's height, 1.62
/// standing, 1.27 crouching (aim after the sneak has begun).
fn aim_block(t: &T, d: [f32; 3], h: f32, eye_height: f32) {
    let me = t.state().pos;
    let eye = me + weft_sdk::Vec3 { x: 0.0, y: eye_height as f64, z: 0.0 };
    let at = weft_sdk::Vec3 {
        x: me.x.floor() + d[0] as f64 + 0.5,
        y: me.y.floor() + d[1] as f64 + h as f64,
        z: me.z.floor() + d[2] as f64 + 0.5,
    };
    let v = at - eye;
    let yaw = (-v.x).atan2(-v.z).to_degrees();
    let pitch = v.y.atan2((v.x * v.x + v.z * v.z).sqrt()).to_degrees();
    weft_sdk::info!(
        "script: aim_block at {:.2} {:.2} {:.2} from {:.2} {:.2} {:.2}: yaw {yaw:.1} pitch {pitch:.1}",
        at.x,
        at.y,
        at.z,
        eye.x,
        eye.y,
        eye.z
    );
    t.c().set_look(yaw as f32, pitch as f32);
}

fn aim(t: &T, r: f32) {
    let me = t.state().pos;
    let eye = me + weft_sdk::Vec3 { x: 0.0, y: 1.62, z: 0.0 };
    let c = t.c();
    let Some(at) = c
        .entities()
        .into_iter()
        .filter_map(|id| c.entity(id))
        .filter(|e| e.max_health > 1.0 && e.health > 0.0)
        .map(|e| e.pos + weft_sdk::Vec3 { x: 0.0, y: e.size.height as f64 * 0.5, z: 0.0 })
        .filter(|p| (*p - me).length_squared() <= (r as f64).powi(2))
        .min_by(|a, b| {
            (*a - me)
                .length_squared()
                .total_cmp(&(*b - me).length_squared())
        })
    else {
        return;
    };
    let d = at - eye;
    // Yaw 0 faces -z, 90 faces -x; a positive pitch looks up.
    let yaw = (-d.x).atan2(-d.z).to_degrees();
    let pitch = d.y.atan2((d.x * d.x + d.z * d.z).sqrt()).to_degrees();
    c.set_look(yaw as f32, pitch as f32);
}

async fn entities(t: &T, r: f32) -> R {
    let me = t.state().pos;
    let near = t
        .op(&format!("near {:.0} {:.0} {:.0} {r}", me.x.floor(), me.y.floor(), me.z.floor()))
        .await?;
    let mut ids: Vec<u64> = near
        .split_whitespace()
        .filter_map(|p| p.split(':').next()?.parse().ok())
        .collect();
    let c = t.c();
    let mine = c.entities();
    let close = |p: weft_sdk::Vec3| (p - me).length_squared() <= (r as f64).powi(2);
    let only_mine: Vec<u64> = mine
        .iter()
        .copied()
        .filter(|id| !ids.contains(id) && c.entity(*id).is_some_and(|e| close(e.pos)))
        .collect();
    ids.extend(only_mine);
    weft_sdk::info!(
        "entities: me at {:.2} {:.2} {:.2}, server {} within {r}, client knows {} in all",
        me.x,
        me.y,
        me.z,
        near.split_whitespace().count(),
        mine.len()
    );
    for id in ids {
        let server = t
            .op(&format!("entity {id}"))
            .await
            .unwrap_or_else(|e| format!("none ({e})"));
        // Under it as the server has it.
        let under = match server
            .split_whitespace()
            .skip(1)
            .take(3)
            .map(|v| v.parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(p) if p.len() == 3 => {
                let at = format!("{:.0} {:.0} {:.0}", p[0].floor(), p[1].floor() - 1.0, p[2].floor());
                let block = t.op(&format!("get {at}")).await.unwrap_or_default();
                let light = t
                    .op(&format!("light {:.0} {:.0} {:.0}", p[0].floor(), p[1].floor(), p[2].floor()))
                    .await
                    .unwrap_or_default();
                format!(", under {block}, light {light}")
            }
            _ => String::new(),
        };
        let client = match c.entity(id) {
            Some(e) => {
                let feet = [e.pos.x.floor() as i32, e.pos.y.floor() as i32, e.pos.z.floor() as i32];
                let below = [feet[0], feet[1] - 1, feet[2]];
                format!(
                    "at {:.2} {:.2} {:.2}, health {}, size {:?}, block under {:?}, light {:?}, cube shown {}",
                    e.pos.x,
                    e.pos.y,
                    e.pos.z,
                    e.health,
                    e.size,
                    c.block(below).map(weft_sdk::block_name),
                    c.light(feet),
                    c.cube_shown(feet)
                )
            }
            None => "MISSING".into(),
        };
        weft_sdk::info!("entities: {id} server [{server}{under}] client [{client}]");
    }
    Ok(())
}

fn waypoint(origin: [f64; 3], rest: &str) -> Option<[f64; 5]> {
    let (head, at) = match rest.split_once('@') {
        Some((h, a)) => (h, Some(a)),
        None => (rest, None),
    };
    let n: Vec<f64> = head
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .collect();
    match at {
        Some(a) => {
            let m: Vec<f64> = a
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if n.len() < 3 || m.len() < 3 {
                return None;
            }
            let d = [m[0] - n[0], m[1] - n[1], m[2] - n[2]];
            let _ = origin;
            let yaw = (-d[0]).atan2(-d[2]).to_degrees();
            let pitch = d[1].atan2((d[0] * d[0] + d[2] * d[2]).sqrt()).to_degrees();
            Some([n[0], n[1], n[2], yaw, pitch])
        }
        None if n.len() >= 5 => Some([n[0], n[1], n[2], n[3], n[4]]),
        None => None,
    }
}

fn catmull(p: [&[f64; 5]; 4], u: f64) -> [f64; 5] {
    let mut out = [0.0; 5];
    for i in 0..5 {
        let (a, b, c, d) = (p[0][i], p[1][i], p[2][i], p[3][i]);
        out[i] = 0.5 * (2.0 * b + (-a + c) * u + (2.0 * a - 5.0 * b + 4.0 * c - d) * u * u + (-a + 3.0 * b - 3.0 * c + d) * u * u * u);
    }
    out
}

/// Flies the camera through `pts` (eye position, yaw and pitch in degrees) in `secs`: constant
/// speed along a spline, eased at both ends, with a slow uneven drift on the aim like a hand.
/// `linear`: one speed from the first frame to the last, by the script clock (frame hitches don't
/// stretch it), without the drift: fast-flight pop-in measured at the speed it says.
async fn fly(t: &T, mut pts: Vec<[f64; 5]>, secs: f64, eye: f64, linear: bool) -> R {
    // Yaw takes the short way round between neighbours.
    for i in 1..pts.len() {
        let mut d = (pts[i][3] - pts[i - 1][3]) % 360.0;
        if d > 180.0 {
            d -= 360.0;
        } else if d < -180.0 {
            d += 360.0;
        }
        pts[i][3] = pts[i - 1][3] + d;
    }
    let n = pts.len();
    let at = |i: isize| &pts[i.clamp(0, n as isize - 1) as usize];
    let mut dense: Vec<([f64; 5], f64)> = Vec::new();
    let mut len = 0.0;
    for seg in 0..n.saturating_sub(1) {
        for k in 0..64 {
            let p = catmull([at(seg as isize - 1), at(seg as isize), at(seg as isize + 1), at(seg as isize + 2)], k as f64 / 64.0);
            if let Some((q, _)) = dense.last() {
                len += ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
            }
            dense.push((p, len));
        }
    }
    dense.push((pts[n - 1], len + 1e-9));
    // Pure turns have no length: spread them over the samples instead.
    let turn = len < 1e-3;
    let last = dense.len() - 1;
    let mut elapsed = 0.0;
    let begun = crate::runner::script_clock();
    if linear {
        weft_sdk::info!("script: travel linear: {len:.1} blocks in {secs:.2} s, {:.2} blocks/s", len / secs.max(1e-6));
    }
    while elapsed < secs {
        t.frames(1).await?;
        if linear {
            elapsed = (crate::runner::script_clock() - begun).as_secs_f64();
        } else {
            elapsed += (t.state().dt as f64).min(0.1);
        }
        let u = (elapsed / secs).min(1.0);
        // Keep a stationary pan monotone. The flight drift can reverse direction near an endpoint.
        let e = if linear {
            u
        } else if turn {
            u * u * (3.0 - 2.0 * u)
        } else {
            let e = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
            (e + 0.012 * (std::f64::consts::PI * u).sin() * (u * secs * 1.7).sin()).clamp(0.0, 1.0)
        };
        // A turn has no distance to interpolate by. Interpolate by sample index instead,
        // including the final waypoint, even if several frames land in the same interval.
        let sample = e * last as f64;
        let i = if turn {
            (sample.ceil() as usize).min(last)
        } else {
            let want = e * len;
            dense.partition_point(|(_, l)| *l < want).min(last)
        };
        let (a, la) = dense[i.saturating_sub(1)];
        let (b, lb) = dense[i];
        let f = if turn {
            sample - i.saturating_sub(1) as f64
        } else if lb > la {
            ((e * len - la) / (lb - la)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut p = [0.0; 5];
        for k in 0..5 {
            p[k] = a[k] + (b[k] - a[k]) * f;
        }
        let tm = elapsed;
        let shake = if linear || turn { 0.0 } else { (u * std::f64::consts::PI).sin().min(1.0) };
        p[3] += shake * (0.45 * (tm * 0.9).sin() + 0.25 * (tm * 2.3 + 1.0).sin());
        p[4] += shake * (0.35 * (tm * 0.7 + 2.0).sin() + 0.2 * (tm * 1.9).sin());
        let c = t.c();
        c.control(&weft_sdk::abi::PlayerControl {
            mask: weft_sdk::abi::control_mask::POS | weft_sdk::abi::control_mask::VEL | weft_sdk::abi::control_mask::LOOK,
            pos: [p[0], p[1] - eye, p[2]].into(),
            vel: [0.0; 3].into(),
            yaw: p[3].to_radians() as f32,
            pitch: p[4].to_radians() as f32,
            ..weft_sdk::abi::PlayerControl::DEFAULT
        });
    }
    if linear {
        weft_sdk::info!("script: travel linear done in {:.2} s (asked {secs:.2} s)", (crate::runner::script_clock() - begun).as_secs_f64());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_listed() {
        let src = include_str!("script.rs");
        let body = src.split("async fn run_lines").nth(1).unwrap();
        for line in body.lines() {
            let l = line.trim();
            if let Some(name) = l
                .strip_prefix('"')
                .and_then(|r| r.split_once("\" =>"))
                .map(|(n, _)| n)
            {
                assert!(COMMANDS.contains(&name), "script command '{name}' is missing from COMMANDS");
            }
        }
    }

    #[test]
    fn preflight_finds_bad_lines() {
        let bad = preflight("loaded\nwiat 2\nexpect block 1 2\nuntil on_ground within 5\nshot\n# note\nexpect chat hello\n");
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(bad[0].starts_with("line 2:"));
        assert!(bad[1].starts_with("line 3:"));
        assert!(bad[2].starts_with("line 5:"));
    }

    #[test]
    fn conditions_read() {
        assert_eq!(
            Cond::parse("block ~ ~-1 ~2 stone"),
            Ok(Cond::Block([Coord::Off(0.0), Coord::Off(-1.0), Coord::Off(2.0)], "stone".into()))
        );
        assert_eq!(Cond::parse("health <= 8"), Ok(Cond::Health(Cmp::Le, 8.0)));
        assert_eq!(Cond::parse("chat You Joined"), Ok(Cond::Chat("you joined".into())));
        assert!(Cond::parse("health about 8").is_err());
        assert_eq!(split_within("players 2 within 90"), ("players 2", 90.0));
        assert_eq!(split_within("on_ground"), ("on_ground", 30.0));
        assert_eq!(Cond::Warmed.default_within(), 600.0);
        assert_eq!(Cond::parse("on_ground").map(|c| c.default_within()), Ok(30.0));
    }

    #[test]
    fn new_conditions_read() {
        assert_eq!(Cond::parse("pack_ready"), Ok(Cond::Flag("pack ready", cf::PACK_READY, true)));
        assert_eq!(Cond::parse("warmed"), Ok(Cond::Warmed));
        assert_eq!(Cond::parse("compiling 0"), Ok(Cond::Compiling(Cmp::Eq, 0.0)));
        assert_eq!(Cond::parse("compiling < 2"), Ok(Cond::Compiling(Cmp::Lt, 2.0)));
        assert!(Cond::parse("compiling").is_err());
        assert!(preflight("fly\nallow_death\ntravel 8 linear\nuntil warmed within 600\n").is_empty());
    }

    #[test]
    fn launch_pins_refuse_other_values() {
        let args: Vec<String> =
            ["weft", "--view", "16", "--no-vsync", "--config", "core:shader_pack=x", "--config", "core:path_traced=1,core:lod_distance=0"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        let pins = pins_from(&args);
        // The second --config replaced the first.
        assert!(!pins.iter().any(|p| p.0 == "core:shader_pack"));
        assert!(refused_by_launch("view", "32", &pins).is_some());
        assert!(refused_by_launch("view", "16", &pins).is_none());
        assert!(refused_by_launch("vsync", "on", &pins).is_some());
        assert!(refused_by_launch("vsync", "off", &pins).is_none());
        assert!(refused_by_launch("set_config", "core:path_traced 0", &pins).is_some());
        assert!(refused_by_launch("set_config", "core:path_traced true", &pins).is_none());
        assert!(refused_by_launch("set_config", "core:fov 90", &pins).is_none());
    }

    #[test]
    fn lint_warns_on_clicking_upwards() {
        let w = lint("look 0 85\nclick 0\nlook 0 -85\npress core:attack\nlook 10 20\nhold core:use 1\nhold core:forward 2\n");
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].starts_with("line 2:"));
        assert!(w[1].starts_with("line 6:"));
    }

    #[test]
    fn block_names_match() {
        let got = "base:furnace[facing=north,lit=true]";
        assert!(block_matches(got, "base:furnace"));
        assert!(block_matches(got, "furnace"));
        assert!(block_matches(got, "furnace[lit=true]"));
        assert!(!block_matches(got, "furnace[lit=false]"));
        assert!(!block_matches(got, "base:stone"));
        assert!(!block_matches("animals:furnace", "base:furnace"));
    }

    #[test]
    fn bench_settle_starts_after_loads_tps_and_settings() {
        assert!(unsettles("loaded", ""));
        assert!(unsettles("set_config", "core:dlss 0"));
        assert!(unsettles("chat", "/tp 0.5 250 0.5"));
        assert!(unsettles("chat", "/tk tp 0 100 0"));
        assert!(unsettles("chatf", "ticket.txt /tp {}"));
        assert!(!unsettles("chat", "/time set 6000"));
        assert!(!unsettles("chat", "/tpa someone"));
        assert!(!unsettles("look", "30 -10"));
        assert!(!unsettles("bench_bg", "10 fly"));
    }
}

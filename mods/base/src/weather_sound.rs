//! What the weather sounds like where the player stands (`notes/SYSTEMS.md`, weather sound): five
//! looped beds (light rain, heavy rain, rain on a roof, wind in the open, wind in the trees) whose
//! volumes ease toward the levels `vitals::weather_sound` gives for the weather now and the cover
//! over the player. The engine already routes each real discharge through its
//! positional soundscape, including travel time, occlusion and reflections.
//!
//! Sample shelter a few times a second around the listener.

use std::sync::Mutex;

use vitals::weather_sound::{self as ws, Cover, Levels};
use weft_sdk::*;

static RAIN: Sound = Sound::named("weather.rain");
static RAIN_HEAVY: Sound = Sound::named("weather.rain_heavy");
static RAIN_ROOF: Sound = Sound::named("weather.rain_roof");
static WIND: Sound = Sound::named("weather.wind");
static WIND_TREES: Sound = Sound::named("weather.wind_trees");
static THUNDER_NEAR: Sound = Sound::named("weather.thunder_near");
static THUNDER_FAR: Sound = Sound::named("weather.thunder_far");

/// Seconds between looks at the cover; each change eases over `EASE`.
const LOOK: f32 = 0.25;
const EASE: f32 = 0.8;
/// A bed fades in over this many seconds when it starts, out over `FADE_OUT` when it ends.
const FADE_IN: f32 = 2.0;
const FADE_OUT: f32 = 3.0;
/// Quieter than this a bed is stopped, giving its voice back.
const SILENT: f32 = 0.01;
/// Seconds between log lines while a bed plays (for scripts: `weather sound:`).
const LOG_EVERY: f32 = 10.0;
/// The head above the feet, blocks.
const EYE: f64 = 1.62;

struct State {
    /// Rain, heavy rain, roof, wind, trees.
    beds: [SoundHandle; 5],
    next_look: f32,
    next_log: f32,
    /// A bed played at the last log line: the line after they all stop says so once.
    logged_playing: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The cover last found over the player (open sky before the first look), for the ambience.
static COVER: Mutex<Cover> = Mutex::new(Cover { open: 1.0, roof: 0.0, leaves: 0.0 });

pub(crate) fn cover_now() -> Cover {
    *COVER.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn register(r: &mut Registry) {
    use sound_categories::AMBIENT;
    // Beds over footsteps and creatures: the weather is never crowded out by a herd.
    for (s, file, volume) in [
        (&RAIN, "weather/rain1", 0.9),
        (&RAIN_HEAVY, "weather/rain_heavy1", 1.3),
        (&RAIN_ROOF, "weather/rain_roof1", 0.9),
        (&WIND, "weather/wind1", 0.8),
        (&WIND_TREES, "weather/wind_trees1", 0.8),
    ] {
        r.sound(s)
            .files(&[file])
            .category(&AMBIENT)
            .volume(volume)
            .priority(50)
            .voices(2);
    }
    // Keep the registered samples available to other effects, including meteors.
    r.sound(&THUNDER_NEAR)
        .files(&["weather/thunder_near1", "weather/thunder_near2"])
        .category(&AMBIENT)
        .pitch(0.9, 1.05)
        .priority(60)
        .voices(3);
    r.sound(&THUNDER_FAR)
        .files(&["weather/thunder_far1", "weather/thunder_far2", "weather/thunder_far3", "weather/thunder_far4"])
        .category(&AMBIENT)
        .priority(60)
        .voices(3);
    r.client_frame(frame);
}

fn frame(c: &Client) {
    let st = c.state();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if st.flags & client::client_flags::JOINED == 0 {
        *guard = None;
        return;
    }
    let s = guard.get_or_insert_with(|| State {
        beds: [SoundHandle::default(); 5],
        next_look: 0.0,
        next_log: 0.0,
        logged_playing: false,
    });
    s.next_look -= st.dt.clamp(0.0, 0.5);
    if s.next_look > 0.0 {
        return;
    }
    let eye = [st.pos.x, st.pos.y + EYE, st.pos.z];
    let cover = base_api::hearing::cover(c, eye);
    *COVER.lock().unwrap_or_else(|e| e.into_inner()) = cover;
    s.next_look = LOOK;
    let speed = (st.wind[0] * st.wind[0] + st.wind[1] * st.wind[1]).sqrt();
    let l = ws::levels(st.rain, st.thunder, speed, st.snowing, cover);
    beds(c, s, &l);
    s.next_log -= LOOK;
    let playing = s.beds.iter().any(|b| b.playing(c));
    if (playing || s.logged_playing) && s.next_log <= 0.0 {
        s.next_log = LOG_EVERY;
        s.logged_playing = playing;
        // `enclosed` is the one cover value the muffle follows (1 - open).
        info!(
            "weather sound: rain {:.2} heavy {:.2} roof {:.2} wind {:.2} trees {:.2} (enclosed {:.2}, open {:.2} roof {:.2} leaves {:.2}, rain {:.2} thunder {:.2} snow {:.2}, wind {speed:.1} m/s, muffle {:.0} Hz){}",
            l.rain,
            l.heavy,
            l.roof,
            l.wind,
            l.trees,
            1.0 - cover.open,
            cover.open,
            cover.roof,
            cover.leaves,
            st.rain,
            st.thunder,
            st.snowing,
            l.lowpass,
            if playing { "" } else { ", all beds quiet" }
        );
    }
}

/// Eases each bed to its level, starting it when it should be heard and stopping it when not.
fn beds(c: &Client, s: &mut State, l: &Levels) {
    let wanted: [(&Sound, f32, Option<f32>, bool); 5] = [
        (&RAIN, l.rain, None, true),
        (&RAIN_HEAVY, l.heavy, None, true),
        // The roof is heard from inside, clear.
        (&RAIN_ROOF, l.roof, None, false),
        (&WIND, l.wind, Some(l.wind_pitch), true),
        (&WIND_TREES, l.trees, Some(l.wind_pitch), true),
    ];
    for (bed, (sound, level, pitch, muffled)) in s.beds.iter_mut().zip(wanted) {
        let on = bed.playing(c);
        if level < SILENT {
            if on {
                bed.stop(c, FADE_OUT);
                *bed = SoundHandle::default();
            }
            continue;
        }
        if !on {
            *bed = c.start_sound(sound, None, level, true, FADE_IN);
        } else {
            bed.volume(c, level, EASE);
        }
        if let Some(p) = pitch {
            bed.pitch(c, p, EASE);
        }
        bed.muffle(c, if muffled { l.lowpass } else { 20_000.0 }, EASE);
    }
}

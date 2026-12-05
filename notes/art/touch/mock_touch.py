"""Phone controls (12-04): a mock-up of the touch controls on a phone shot, placed with the
engine's own numbers (`crates/engine/src/touch.rs`: dp sizes, `default_at`, the HUD's opacity),
to judge before a phone build. Two frames per phone: at rest, and in use (a thumb steering from
where it landed, jump held).

    python3 notes/art/touch/mock_touch.py <textures dir> <shot.png> <out.png> <W> <H> <gui scale> <px per dp>
"""
import math
import sys

from PIL import Image, ImageDraw

TEX, SHOT, OUT = sys.argv[1:4]
W, H, SCALE, DP = int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]), float(sys.argv[7])
G = DP / SCALE  # GUI px per dp
MARGIN, TOP_RIGHT_CLEAR = 6, 76
SAFE_B = math.ceil(20 * DP / SCALE)
OPACITY = 0.8
REST, DOWN = 0.85 * OPACITY, max(OPACITY, 0.9)
SIZES = {"jump": 72, "sneak": 56, "inventory": 56, "pause": 48, "chat": 48, "grid": 48}
STICK, REACH = 120, 0.3


def gui(dp):
    return max(1, round(dp * G))


def tex(name, side, alpha):
    im = Image.open(f"{TEX}/{name}.png").convert("RGBA")
    # As the engine draws a picture (`ui.wgsl` `sharp_uv`): crisp texels when enlarged, filtered when smaller.
    im = im.resize((side, side), Image.NEAREST if side >= im.size[0] else Image.BILINEAR)
    a = im.getchannel("A").point(lambda v: round(v * alpha))
    im.putalpha(a)
    return im


def button(frame, icon, x, y, side, down):
    """x, y: top left in GUI px."""
    s = side * SCALE
    face = tex("touch_button_pressed" if down else "touch_button", s, DOWN if down else REST)
    frame.alpha_composite(face, (x * SCALE, y * SCALE))
    # As `touch::icon_side`: 16 texels at a whole number of screen pixels each.
    i = 16 * max(1, round(s * 0.5 / 16))
    ic = tex(icon, i, 1.0 if down else min(1.0, REST * 1.4))
    frame.alpha_composite(ic, (x * SCALE + (s - i) // 2, y * SCALE + (s - i) // 2 + (SCALE if down else 0)))


def frame(shot, use):
    f = shot.copy()
    gw, gh = W / SCALE, H / SCALE
    bottom = gh - MARGIN - SAFE_B
    # The joystick: home bottom left; in use, floated up and right under the thumb, knob pushed.
    side = gui(STICK)
    hx, hy = MARGIN + 4, bottom - side
    shift, knob = ((side * 0.35, -side * 0.25), (side * 0.2, -side * 0.22)) if use else ((0, 0), (0, 0))
    ring_a, knob_a = (DOWN * 0.8, DOWN) if use else (REST * 0.7, REST)
    cx, cy = hx + side / 2 + shift[0], hy + side / 2 + shift[1]
    ring = tex("touch_stick", side * SCALE, ring_a)
    f.alpha_composite(ring, (round((cx - side / 2) * SCALE), round((cy - side / 2) * SCALE)))
    ks = round(side * (1 - 2 * REACH))
    kn = tex("touch_knob_pressed" if use else "touch_knob", ks * SCALE, knob_a)
    f.alpha_composite(kn, (round((cx + knob[0] - ks / 2) * SCALE), round((cy + knob[1] - ks / 2) * SCALE)))
    # Bottom row from the right: jump, sneak, inventory. Top row left of the clock: pause, chat, grid.
    x = gw - MARGIN
    for name in ["jump", "sneak", "inventory"]:
        s = gui(SIZES[name])
        button(f, f"touch_{name}", round(x - s), round(bottom - s), s, use and name == "jump")
        x -= s + MARGIN
    x = gw - MARGIN - TOP_RIGHT_CLEAR
    for name in ["pause", "chat", "grid"]:
        s = gui(SIZES[name])
        button(f, f"touch_{name}", round(x - s), MARGIN, s, False)
        x -= s + MARGIN
    return f


shot = Image.open(SHOT).convert("RGBA").resize((W, H), Image.LANCZOS)
out = Image.new("RGBA", (W, H * 2 + 8), (20, 16, 16, 255))
out.alpha_composite(frame(shot, False), (0, 0))
out.alpha_composite(frame(shot, True), (0, H + 8))
out.convert("RGB").save(OUT)
print(OUT, f"GUI {W / SCALE:.0f}x{H / SCALE:.0f}, stick {gui(STICK)}, jump {gui(72)}, top row {gui(48)} GUI px")

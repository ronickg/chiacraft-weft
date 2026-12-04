"""Close-ups (2x) of the jump, sneak and grid buttons and the joystick from two mock-ups (`mock_touch.py`),
before over after, for judging edges. Crops are the rest frame (top half of the mock).

    python3 notes/art/touch/closeup_touch.py <before mock> <after mock> <out.png> <W> <H> <label before> <label after>
"""
import sys

from PIL import Image, ImageDraw, ImageFont

B, A, OUT = sys.argv[1:4]
W, H = int(sys.argv[4]), int(sys.argv[5])
LB, LA = sys.argv[6], sys.argv[7]
f = W / 1600  # crops measured on the 1600x720 layout
boxes = [(1080, 470, 1600, 690), (1040, 10, 1170, 110), (20, 440, 250, 690)]  # jump+sneak row, grid, stick


def strip(path):
    im = Image.open(path).convert("RGB").crop((0, 0, W, H))
    parts = [im.crop(tuple(round(v * f) for v in b)) for b in boxes]
    parts = [p.resize((p.width * 2, p.height * 2), Image.NEAREST) for p in parts]
    out = Image.new("RGB", (sum(p.width for p in parts) + 20 * (len(parts) - 1), max(p.height for p in parts)), (26, 19, 19))
    x = 0
    for p in parts:
        out.paste(p, (x, 0))
        x += p.width + 20
    return out


b, a = strip(B), strip(A)
bar = 44
out = Image.new("RGB", (max(b.width, a.width), b.height + a.height + 2 * bar), (26, 19, 19))
d = ImageDraw.Draw(out)
try:
    font = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 28)
except OSError:
    font = ImageFont.load_default()
d.text((12, 6), LB, fill=(242, 218, 154), font=font)
out.paste(b, (0, bar))
d.text((12, bar + b.height + 6), LA, fill=(242, 218, 154), font=font)
out.paste(a, (0, 2 * bar + b.height))
out.save(OUT)
print(OUT)

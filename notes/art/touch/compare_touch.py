"""Today's controls over the new mock-up (`mock_touch.py`), with labels: one sheet per phone.

    python3 notes/art/touch/compare_touch.py <today.png> <mock.png> <out.png> <W> <H>
"""
import sys

from PIL import Image, ImageDraw, ImageFont

TODAY, MOCK, OUT = sys.argv[1:4]
W, H = int(sys.argv[4]), int(sys.argv[5])
mock = Image.open(MOCK).convert("RGB")
rows = [
    ("Today", Image.open(TODAY).convert("RGB").resize((W, H))),
    ("New, at rest (mock-up)", mock.crop((0, 0, W, H))),
    ("New, in use: the stick floats to the thumb, jump held (mock-up)", mock.crop((0, H + 8, W, 2 * H + 8))),
]
BAR = max(36, H // 18)
out = Image.new("RGB", (W, len(rows) * (H + BAR)), (26, 19, 19))
d = ImageDraw.Draw(out)
try:
    font = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", int(BAR * 0.62))
except OSError:
    font = ImageFont.load_default()
for i, (label, im) in enumerate(rows):
    y = i * (H + BAR)
    d.text((14, y + BAR * 0.15), label, fill=(242, 218, 154), font=font)
    out.paste(im, (0, y + BAR))
out.save(OUT)
print(OUT)

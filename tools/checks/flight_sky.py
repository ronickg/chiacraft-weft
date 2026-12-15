"""Locate possible sky leaks below the horizon in a clear daylight flight.

Use the stock sky with clouds, fog, HUD and shader packs off. This is a
review aid. Snow and reflective water may match, and dark voids will not.
"""

import argparse
import csv
import math
import sys

import cv2 as cv


def candidates(frame, lower, upper):
    # Keep full resolution for narrow cracks. Ignore the horizon and erode
    # by one pixel to reject ringing, retaining even single-frame flashes.
    horizon = frame.shape[0] // 3
    mask = cv.inRange(frame[horizon:], lower, upper)
    mask = cv.erode(mask, None, iterations=1)
    _, _, stats, _ = cv.connectedComponentsWithStats(mask)
    for x, y, w, h, area in stats[1:]:
        if y == 0 or area < 10 or area <= w * h / 10:
            continue
        yield int(x), int(y + horizon), int(w), int(h), int(area)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video")
    parser.add_argument("--sky", default="c1d9ff", help="six-digit RGB sample of sky seen through terrain")
    args = parser.parse_args()
    if len(args.sky) != 6 or any(c not in "0123456789abcdefABCDEF" for c in args.sky):
        parser.error("expected a six-digit RGB sample")
    bgr = bytes.fromhex(args.sky)[::-1]
    lower = tuple(max(0, c - t) for c, t in zip(bgr, (15, 24, 28)))
    upper = tuple(min(255, c + t) for c, t in zip(bgr, (15, 18, 21)))
    video = cv.VideoCapture(args.video)
    try:
        fps = video.get(cv.CAP_PROP_FPS)
        if not video.isOpened() or not math.isfinite(fps) or fps <= 0:
            parser.error("cannot open video or determine frame rate")
        writer = csv.writer(sys.stdout)
        writer.writerow(("frame", "seconds", "x", "y", "width", "height", "interior_pixels"))
        count = 0
        while True:
            ok, frame = video.read()
            if not ok:
                break
            for patch in candidates(frame, lower, upper):
                writer.writerow((count, round(count / fps, 4), *patch))
            count += 1
        expected = video.get(cv.CAP_PROP_FRAME_COUNT)
        if not count or count + 1 < expected:
            parser.error(f"decoded {count} frames of {expected:g}, review incomplete")
        print(f"Reviewed {count} frames", file=sys.stderr)
    finally:
        video.release()


if __name__ == "__main__":
    main()

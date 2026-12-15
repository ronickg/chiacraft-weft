#!/usr/bin/env python3
"""Read one stream_flight game log per run. No dependencies or game launch."""
import argparse
import csv
import math
import re
from pathlib import Path
from statistics import fmean

from flight_report import ANSI, CPU, GPU

LEGS = ["outbound", "turn", "return", "pan", "outbound-repeat", "turn-repeat", "return-repeat"]
COUNTERS = "drop_queue drop_unpack drop_finish early made gone issued retired finished".split()


def read(path, *, series="stream", required=LEGS, probes=None):
    markers = re.compile(r"REC " + re.escape(series) + r" ([a-z0-9-]+) (begin|end)\b")
    cpu, gpu, stream, slots, setup = {}, {}, {}, {}, {}
    gaps, redraws = {}, {}
    record_spans = {}
    active = None
    legs = {}
    passed = False
    distance = {}
    with path.open(errors="replace") as log:
        for line in log:
            line = ANSI.sub("", line)
            if "testkit: FAIL " in line or "script: lod NOT settled" in line:
                raise ValueError(line.strip())
            if "testkit: PASS " in line and list(legs) == required and active is None:
                passed = True
            marker = markers.search(line)
            if marker:
                name, event = marker.groups()
                if event == "begin" and active is None and name not in legs:
                    active = name
                    legs[name] = []
                elif event == "end" and name == active:
                    active = None
                else:
                    raise ValueError(f"unmatched marker {line.strip()}")
            if active and "script: travel linear:" in line:
                distance[active] = float(line.split("travel linear:")[1].split()[0])
            if "FLIGHT1 " in line:
                row = line.split("FLIGHT1 ", 1)[1].split()
                frame = int(row[0])
                if frame in cpu:
                    raise ValueError(f"duplicate CPU frame {frame}, use one launch per log")
                cpu[frame] = dict(zip(CPU, map(float, row[1:7]), strict=True))
                if len(row) > 7:
                    source = int(row[7])
                    if source in gpu:
                        raise ValueError(f"duplicate GPU frame {source}")
                    gpu[source] = dict(zip(GPU, map(float, row[8:16]), strict=True))
                    # The suffix belongs to the delayed GPU result, not the CPU
                    # frame on this line. Multiple intervals can share a label.
                    if probes is not None and len(row) > 16:
                        values = {}
                        for item in row[16:]:
                            key, raw = item.split("=", 1)
                            ms = float(raw)
                            if not math.isfinite(ms) or ms < 0:
                                raise ValueError(f"invalid probe {key} at {source}")
                            values[key] = values.get(key, 0.0) + ms
                        probes[source] = values
            if "RECORD1 " in line:
                # Keep the nested spans intact. Labels can contain commas.
                number, _, *detail = line.split("RECORD1 ", 1)[1].split(maxsplit=2)
                record_spans[int(number)] = detail[0].strip() if detail else ""
            for tag, store in (("STREAM1 ", stream), ("SLOT1 ", slots), ("SETUP1 ", setup),
                               ("GAP1 ", gaps), ("REDRAW1 ", redraws)):
                if tag not in line:
                    continue
                number, *fields = line.split(tag, 1)[1].split()
                frame = int(number)
                if frame in store:
                    raise ValueError(f"duplicate {tag}{frame}")
                store[frame] = {k: int(v) for k, v in (s.split("=", 1) for s in fields)}
                if active and store is stream:
                    # Marker occurs in update, STREAM1 records this submission.
                    # FLIGHT1 for the same submission comes on the following frame.
                    legs[active].append(frame)
    if not passed or active or list(legs) != required:
        raise ValueError(f"expected one complete {series} route with testkit success")
    for name, ids in legs.items():
        if not ids or ids != list(range(ids[0], ids[-1] + 1)) or ids[0] - 1 not in stream:
            raise ValueError(f"{name} has missing stream samples or baseline")
        if ("outbound" in name or "return" in name) and distance.get(name, 0) <= 0:
            raise ValueError(f"{name} lacks travel distance")
        rows = []
        for i in ids:
            if i not in cpu or i not in gpu or (slots and i not in slots):
                raise ValueError(f"{name} missing CPU, GPU or slot timing for {i}")
            if any(not math.isfinite(v) or v < 0 for v in (*cpu[i].values(), *gpu[i].values())) or cpu[i]["frame"] == 0:
                raise ValueError(f"invalid timings at {i}")
            row = dict(run=str(path), leg=name, id=i, **cpu[i], **gpu[i], **stream[i], **slots.get(i, {}))
            # SETUP1 is emitted only for slow setup. Keep missing values blank.
            row.update({"setup_" + k: v for k, v in setup.get(i, {}).items()})
            # GAP1 ends the same elapsed interval as FLIGHT1. Only
            # gaps >= 1 ms are traced. REDRAW1 uses offsets from the
            # previous frame end, so subtract consecutive timestamps.
            if i in gaps:
                gap = gaps[i]["between_us"]
                row["gap_us"] = gap
                if i in redraws:
                    marks = redraws[i]
                    row["redraw_turns"] = marks["turns"]
                    row["redraw_capped"] = marks["capped"]
                    row["redraw_direct"] = marks.get("direct", 0)
                    phases = [("tail", marks["returned_us"])]
                    # Polling Windows draws after input processing. There
                    # is no request or post between return and next wake.
                    if not row["redraw_direct"] or marks["request_us"] >= 0:
                        phases.extend([("events", marks["request_us"]), ("post", marks["posted_us"])])
                    phases.extend([("wake", marks["awake_us"]), ("dispatch", gap)])
                    start = 0
                    for phase, end in phases:
                        if start >= 0 and end >= start:
                            row["redraw_" + phase + "_us"] = end - start
                        start = end
            row["record_spans_ms"] = record_spans.get(i, "")
            row["cpu_ms"] = sum(cpu[i][k] for k in CPU[1:])
            row["gpu_ms"] = sum(gpu[i].values())
            for k in COUNTERS:
                row[k] -= stream[i - 1][k]
                if row[k] < 0:
                    raise ValueError(f"counter {k} reset at {i}")
            rows.append(row)
        yield rows, distance.get(name, 0)


def summarize(rows, blocks):
    def total(k):
        return sum(r[k] for r in rows)

    def p99(k):
        return sorted(r[k] for r in rows)[math.ceil(len(rows) * .99) - 1]

    seconds = total("frame") / 1000
    slow = [r for r in rows if r["frame"] > 20]
    coverage = sum(total(k) for k in ("near", "fallback", "bare"))
    modes = {(r["mode"], r["predict"], r["paced"]) for r in rows}
    if not coverage or len(modes) != 1 or any(not (r["near"] + r["fallback"] + r["bare"]) for r in rows):
        raise ValueError("missing terrain coverage or changing admission mode")
    result = dict(run=rows[0]["run"], leg=rows[0]["leg"], mode=rows[0]["mode"],
                  predict=rows[0]["predict"], paced=rows[0]["paced"], frames=len(rows), seconds=seconds, blocks=blocks, fps=len(rows) / seconds,
                  p99_ms=p99("frame"), worst_ms=max(r["frame"] for r in rows),
                  over20=len(slow), over33=sum(r["frame"] > 1000 / 30 for r in slow),
                  slow_cpu_over=sum(r["cpu_ms"] > 1000 / 60 for r in slow),
                  slow_gpu_over=sum(r["gpu_ms"] > 1000 / 60 for r in slow),
                  cpu_avg_ms=fmean(r["cpu_ms"] for r in rows), gpu_avg_ms=fmean(r["gpu_ms"] for r in rows),
                  cpu_p99_ms=p99("cpu_ms"), gpu_p99_ms=p99("gpu_ms"), record_p99_ms=p99("record"),
                  fence_p99_us=p99("fence_us") if "fence_us" in rows[0] else None,
                  tint_read_p99_us=p99("tint_read_us"), tint_write_p99_us=p99("tint_write_us"),
                  mesh_p99_us=p99("mesh_us"), queue_p99=p99("queued"),
                  late_per_km=total("drop_finish") * 1000 / blocks if blocks else None,
                  sampled_frames=sum(r["near"] + r["bare"] + r["fallback"] > 0 for r in rows),
                  bare_frames=sum(r["bare"] > 0 for r in rows),
                  fallback_pct=100 * total("fallback") / coverage, bare_pct=100 * total("bare") / coverage)
    result["over_60hz"] = sum(r["frame"] > 1000 / 60 for r in rows)
    result["p999_ms"] = sorted(r["frame"] for r in rows)[math.ceil(len(rows) * .999) - 1]
    result["worst_id"] = max(rows, key=lambda r: r["frame"])["id"]
    if "fallback_inner" in rows[0]:
        parts = ("fallback_fade", "fallback_outer", "fallback_edge", "fallback_inner")
        if any(sum(r[k] for k in parts) != r["fallback"] for r in rows):
            raise ValueError("inconsistent terrain fallback counters")
        weighted = sum(r["frame"] * (r["near"] + r["fallback"] + r["bare"]) for r in rows)
        for k in (*parts, "fallback", "bare"):
            result[k + "_time_pct"] = 100 * sum(r["frame"] * r[k] for r in rows) / weighted
    for k in ("records_us", "promote_us", "column_us", "fence_us", "setup_marker_us", "gap_us",
              "redraw_tail_us", "redraw_events_us", "redraw_post_us", "redraw_wake_us", "redraw_dispatch_us"):
        result[k + "_max"] = max((r[k] for r in rows if k in r), default=None)
    for k in COUNTERS + "sent reserved slot_busy tint_bytes tint_skip tint_stale mesh_bytes mesh_limited".split():
        result[k] = total(k)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    frames, summaries = [], []
    for path in args.logs:
        for rows, blocks in read(path):
            frames.extend(rows)
            summaries.append(summarize(rows, blocks))
    args.out.mkdir(parents=True, exist_ok=False)
    for filename, rows in [("legs.csv", summaries), ("frames.csv", frames)]:
        with (args.out / filename).open("w", newline="") as f:
            fields = dict.fromkeys(k for row in rows for k in row)
            writer = csv.DictWriter(f, fieldnames=list(fields))
            writer.writeheader()
            writer.writerows(rows)


if __name__ == "__main__":
    main()

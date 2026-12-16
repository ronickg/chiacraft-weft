"""Read a pair of 4K Ultra rc_ground.txt game traces. Output per-scene CSV."""
import argparse
import csv
import math
import re
import sys
from statistics import fmean, median

SCENES = ("forest", "village", "cave", "rain")
PROFILE = dict(width=3840, height=2160, view=32, lod=512, cap=0, vsync=0, pack=1,
               plain=0, rt=0, reflect=0, pt=0, rc=1, reach=33, fg=0, dlss=0)


def fields(line):
    return dict(item.split("=", 1) for item in line.split() if "=" in item)


def read(path, backend, scenes=SCENES):
    legs, frames, gpu, graphics = {}, {}, {}, {}
    storm = {"heavy": [], "sky": []}
    active = None
    complete = False
    mesh_active = False
    with open(path, errors="replace") as trace:
        for raw in trace:
            line = re.sub(r"\x1b\[[0-9;]*m", "", raw)
            if any(err in line for err in ("testkit: FAIL", "FAIL script", "lod NOT settled", "RC compute unavailable",
                                           "RC buffers unavailable", "panicked at")):
                raise ValueError(line.strip())
            if "world shader:" in line and "ERROR" in line:
                raise ValueError(line.strip())
            if "far terrain mesh draw active" in line:
                mesh_active = True
            if "testkit: PASS " in line:
                complete = True
            if "REC rc " in line:
                scene, edge = line.split("REC rc ", 1)[1].split()[:2]
                if edge == "begin" and active is None and scene not in legs:
                    active = scene
                    legs[scene] = ([], [], [], [], [])
                elif edge == "end" and active == scene:
                    active = None
                else:
                    raise ValueError(line.strip())
            elif active and "FARGEOM1 " in line:
                # Slot readbacks lag the camera. Summarize over each leg, never
                # attribute individual stalls to a neighboring geometry record.
                legs[active][3].append(fields(line))
            elif active and "TRANSWORK1 " in line:
                legs[active][4].append(fields(line))
            elif active in storm and "weather sound:" in line:
                # Read client precipitation, not the sound mix or cloud darkness.
                weather = re.search(r", rain ([0-9.]+) thunder ([0-9.]+) snow ([0-9.]+),", line)
                if weather:
                    storm[active].append(tuple(map(float, weather.groups())))
            elif "GRAPHICS1 " in line:
                data = line.split("GRAPHICS1 ", 1)[1]
                graphics[int(data.split()[0])] = fields(data)
            elif "FLIGHT1 " in line:
                data = line.split("FLIGHT1 ", 1)[1].split()
                frame = int(data[0])
                if active:
                    legs[active][0].append(frame)
                    frames[frame] = float(data[1])
                # Query results on this line usually belong to an earlier submission.
                if len(data) >= 16:
                    gid = int(data[7])
                    if gid in gpu:
                        raise ValueError(f"duplicate GPU submission {gid}")
                    timings = {}
                    for value in data[16:]:
                        name, ms = value.split("=", 1)
                        timings[name] = timings.get(name, 0.0) + float(ms)
                    gpu[gid] = (sum(map(float, data[8:16])), timings)
            elif "RCSOLVE1 " in line:
                update = fields(line)
                if update["solver"] != backend or update["side"] != "72":
                    raise ValueError(f"unexpected backend or atlas size in {line.strip()}")
                if active:
                    legs[active][1].append(update)
            elif active and "RCSTALE1 " in line:
                legs[active][2].append(line)
    if not complete or active or tuple(legs) != scenes:
        raise ValueError(f"incomplete route in {path}")

    for scene, samples in storm.items():
        if scene in scenes and (not samples or any(r < .9 or t < .9 or s > .05 for r, t, s in samples)):
            raise ValueError(f"unconfirmed heavy rain in {scene} in {path}: {samples}")

    def pool(names):
        return tuple([v for group in groups for v in group] for groups in zip(*(legs[k] for k in names)))

    # Preserve the original four-leg metric when the storm extension is present.
    if scenes != SCENES:
        legs["original"] = pool(SCENES)
    legs["all"] = pool(scenes)
    for scene, (ids, updates, stale, geom, trans) in legs.items():
        if not updates or not ids or (scene in scenes and ids != list(range(ids[0], ids[-1]+1))):
            raise ValueError(f"missing solves or frames in {scene}")
        for i in ids:
            if any(graphics[i].get(k) != str(v) for k, v in PROFILE.items()):
                raise ValueError(f"unexpected settings on frame {i} in {scene}")
        dt = sorted(frames[i] for i in ids)
        count = len(dt)
        if any(i not in gpu or "late_clouds" not in gpu[i][1] for i in ids):
            raise ValueError(f"missing GPU timestamps in {scene}, check core:gpu_probes")
        samples = [gpu[i][1]["rc_solve"] for i in ids if "rc_solve" in gpu[i][1]]
        slow = [i for i in ids if frames[i] > 1000/60]
        if bool(samples) != (backend == "gpu"):
            raise ValueError(f"unexpected GPU timestamps in {scene}, check core:gpu_probes")
        clouds = sorted(gpu[i][1]["late_clouds"] for i in ids)
        # The light volume is filled with the cover map before the view march.
        # Pair the intervals by submission before taking a percentile.
        extra = {}
        if scenes != SCENES:
            if any("cloud_cover" not in gpu[i][1] for i in ids):
                raise ValueError(f"missing cloud cover timestamps in {scene}")
            combined = sorted(gpu[i][1]["late_clouds"] + gpu[i][1]["cloud_cover"] for i in ids)
            extra = dict(cover_ms=fmean(gpu[i][1]["cloud_cover"] for i in ids),
                         combined_ms=fmean(combined), combined_p99_ms=combined[math.ceil(.99*count)-1])
        land = [gpu[i][1]["table_land"] for i in ids if "table_land" in gpu[i][1]]
        extra.update(
            table_land_ms=fmean(land) if len(land) == count else "",
            mesh_draw_seen=int(mesh_active),
            geom_samples=len(geom),
            far_triangles=fmean(int(g["triangles"]) for g in geom) if geom else "",
            forest_candidates=fmean(int(g["forest"]) for g in geom) if geom else "",
            forest_outside=fmean(int(g["outside"]) for g in geom) if geom else "",
            mesh_groups_written=fmean(int(g["mesh_groups"]) for g in geom) if geom else "",
            mesh_quads_written=fmean(int(g["mesh_quads"]) for g in geom) if geom else "",
            trans_batches=len(trans) if geom else "",
            trans_worst_us=max((int(t["prepare_us"]) + int(t["upload_us"]) for t in trans), default=""),
        )
        yield dict(backend=backend, scene=scene, frames=count, seconds=sum(dt)/1000,
                   fps=1000/fmean(dt), low_fps=1000/fmean(dt[-math.ceil(count/100):]),
                   p99_ms=dt[math.ceil(.99*count)-1], worst_ms=dt[-1],
                   over_60_budget=len(slow),
                   bound_pct=100*sum(int(graphics[i]["bound"]) for i in ids)/count,
                   updates=len(updates), stale=len(stale),
                   worker_ms=median(int(u["worker_us"]) for u in updates)/1000,
                   host_ms=median(int(u["host_us"]) for u in updates)/1000,
                   upload_mib=median(int(u["bytes"]) for u in updates)/(1024**2),
                   gpu_mean_ms=fmean(gpu[i][0] for i in ids),
                   gpu_updates=len(samples), gpu_solve_ms=median(samples) if samples else "",
                   clouds_ms=fmean(clouds), clouds_p99_ms=clouds[math.ceil(.99*count)-1],
                   slow_clouds_ms=fmean(gpu[i][1]["late_clouds"] for i in slow) if slow else "",
                   slow_gpu_updates=sum("rc_solve" in gpu[i][1] for i in slow), **extra)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--storm", action="store_true",
                        help="Compare two GPU RC traces with the cloud_storm.txt extension")
    parser.add_argument("first", help="CPU trace, or baseline GPU trace with --storm")
    parser.add_argument("second", help="GPU trace, or candidate GPU trace with --storm")
    args = parser.parse_args()
    if args.storm:
        rows = [dict(run=label, **row)
                for label, path in (("before", args.first), ("after", args.second))
                for row in read(path, "gpu", SCENES + ("heavy", "sky"))]
    else:
        rows = [*read(args.first, "cpu"), *read(args.second, "gpu")]
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]))
    writer.writeheader()
    for row in rows:
        writer.writerow({k: round(v, 4) if isinstance(v, float) else v for k, v in row.items()})

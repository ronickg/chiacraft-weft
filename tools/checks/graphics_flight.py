#!/usr/bin/env python3
"""Run the island camera route in a disposable game directory or export the script."""
import argparse
import hashlib
import json
import subprocess
from datetime import datetime
from pathlib import Path

from flight_report import SUSTAIN_ROUNDS, compare, compare_shots, summarize


def script(laptop, depth_mask, sustain=False, hiz_refine=None, probe_split=None, clusters=None):
    path = ["via 90 126 -320 180 -6", "via 101 124 -285 181 -7", "via 120 119 -242 189 -8",
            "via 147 116 -216 203 -8", "via 174 114 -199 212 -8"]
    lines = ["chat /tk mode spectator", "loaded", "idle", "chat /rule core:mob_spawning 0",
             "chat /tk mode spectator"]
    if laptop:
        lines += ["chat /videopreset medium", "wait 3"]
    lines.append("key F1")
    if depth_mask is not None:
        lines.append(f"set_config core:lod_prepass_kinds {depth_mask}")
    if hiz_refine is not None:
        lines.append(f"set_config core:far_hiz_refine {hiz_refine}")
    if clusters is not None:
        lines.append(f"set_config core:far_clusters {clusters}")
    if probe_split is not None:
        lines.append(f"set_config core:gpu_probe_split {probe_split}")
    lines += ["set_config core:fov 70", "set_config core:radiance_distance 17",
              f"set_config core:lod_distance {128 if laptop else 256}", "set_config core:vsync 0",
              f"set_config core:fps_limit {25 if laptop else 0}", "chat /weather clear 99999",
              "set_config core:radiance_cascades 1", "chat /tp 90 126 -320", "look 180 -6",
              "chat /time set 11950", "wait 4", "loaded"]
    lines.append("until lod_index_built within 900")
    lines += ["until compiling < 1 within 900", f"lod_settled {60 if laptop else 38}",
              "idle", "wait 1", "chat /time set 12270", "wait 1"]
    if laptop:
        lines.append("set_config core:fps_limit 60")
    for idx, (time, probes, name) in enumerate([
        (12270, 0, "sunset"), (6000, 0, "day"), (6000, 1, "day-detail"), (12270, 1, "sunset-detail")
    ]):
        lines.append(f"set_config core:gpu_probes {probes}")
        if idx:
            lines += [f"chat /time set {time}", "chat /tp 90 126 -320", "look 180 -6",
                      "wait 4", "lod_settled 45", "wait 2"]
        lines += [f"shot {name}.png", "wait 2", *path[1:], "travel 11 linear", "wait 1"]
        if not probes:
            lines += [f"shot {name}-coast.png", "wait 1"]
    if sustain:
        lines += ["set_config core:gpu_probes 0", "wait 2"]
        for _ in range(SUSTAIN_ROUNDS):
            lines += [*path[-2::-1], "travel 11 linear", *path[1:], "travel 11 linear"]
        lines += ["wait 1", "shot sunset-end.png", "wait 1"]
    return "\n".join(lines + ["quit", ""])


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--rig", required=True, choices=("laptop", "desktop"))
    parser.add_argument("--depth-mask", type=int, choices=range(8))
    parser.add_argument("--hiz-refine", type=int, choices=(0, 1), help="refine distant terrain depth queries")
    parser.add_argument("--clusters", type=int, choices=(0, 1), help="cull dense terrain in smaller groups")
    for option in ("far-spatial", "water-specialize", "rc-reuse-cells"):
        parser.add_argument("--" + option, choices=(0, 1), type=int, help="launch override for core:" + option.replace("-", "_"))
    parser.add_argument("--probe-split", type=int, choices=(0, 1), help="use legacy CPU terrain and split sky probes")
    parser.add_argument("--sustain", action="store_true", help="append 88 seconds of continuous sunset flight")
    parser.add_argument("--gpu-index", type=int, help="log nvidia-smi temperature and clocks for this GPU during the flight")
    parser.add_argument("--clock-reasons", action="store_true", help="sample NVIDIA clock limits with --gpu-index")
    parser.add_argument("--pinned", action="store_true", help="pin shader animation for image comparison")
    parser.add_argument("--export", action="store_true", help="only write the route for an existing launcher")
    parser.add_argument("--exe", type=Path)
    parser.add_argument("--run-dir", type=Path)
    parser.add_argument("--world", help="name of a disposable copy of the indexed island save")
    parser.add_argument("--pack", default="chiacraft")
    parser.add_argument("--packages", type=Path)
    parser.add_argument("--reference", type=Path, help="earlier flight directory on this rig")
    args = parser.parse_args()
    laptop = args.rig == "laptop"
    route = script(laptop, args.depth_mask, args.sustain, args.hiz_refine, args.probe_split, args.clusters)
    if args.clock_reasons and args.gpu_index is None:
        parser.error("--clock-reasons requires --gpu-index")
    if args.gpu_index is not None and (args.gpu_index < 0 or args.export):
        parser.error("--gpu-index requires a nonnegative GPU index and a local run")
    overrides = {k: vars(args)[k] for k in ("far_spatial", "water_specialize", "rc_reuse_cells")
                 if vars(args)[k] is not None}
    if args.export and overrides:
        parser.error("pass launch overrides to the external launcher via --config before terrain uploads")
    if args.export:
        with args.out.open("x") as f:
            f.write(route)
        return
    if not all((args.world, args.run_dir, args.exe, args.packages)):
        parser.error("supply --world, --run-dir, --exe and --packages or use --export")
    run = args.run_dir.resolve()
    if not (run / "saves" / args.world / "world.txt").is_file():
        parser.error("the existing disposable island save is required")
    pack = run / "shaderpacks" / args.pack
    if not (pack / "pack.cfg").is_file():
        parser.error("install the shader pack first")
    out = args.out.resolve()
    size = "1920x1080" if laptop else "3840x2160"
    meta = dict(rig=args.rig, size=size, world=args.world, pinned=args.pinned,
                route=digest_text(script(laptop, None, args.sustain)))
    if args.reference:
        previous = json.loads((args.reference / "run.json").read_text())
        if any(previous.get(k) != v for k, v in meta.items()):
            parser.error("reference rig, size, world, animation or route differs")
    out.mkdir(parents=True, exist_ok=False)
    shots = out / "shots"
    shots.mkdir()
    (out / "script.txt").write_text(route)
    config = ["core:rt_shadows=0", "core:rt_reflections=0", "core:path_traced=0", "core:hole_log=1",
              "core:import_guesses=0", "core:test_clouds=1", "core:test_fog=1", "core:lod_first_fade_ms=150"]
    if laptop:
        config += ["base:mat_pom=0", "core:shadow_size=1024"]
    else:
        config += ["core:ho_column=1", "core:ho_cells_past_ring=1", "core:lod_memory_soft=1",
                   "core:lod_flap_log=1", "core:lod_standin_local=1", "core:lod_drop_covered=0",
                   "core:lod_error_order=1", "core:lod_masked_parent=0", "core:lod_level_log=1",
                   "core:lod_face_mb=374", "core:lod_near_lane=1", "core:lod_soft_tp=1", "core:lod_near_siblings=1"]
    config.extend(f"core:{k}={v}" for k, v in overrides.items())
    exe = args.exe.resolve()
    cmd = [str(exe), "--run-dir", str(run), "--world", args.world, "--script", str(out / "script.txt"),
           "--size", size, "--hide-hud", "--view", "8" if laptop else "16", "--frame-trace",
           "--log", "frame=debug", "--shot-dir", str(shots), "--shader-pack", args.pack,
           "--packages", str(args.packages.resolve()), "--bliss-sun", "--mc-moon",
           "--resource-pack", "mcvanilla", "--config", ",".join(config)]
    if not args.pinned:
        cmd.append("--animate-script")
    if laptop:
        cmd += ["--shader-pack-after", "6"]
    meta.update(overrides=overrides, telemetry_gpu=args.gpu_index, exe_sha256=digest(exe), args=cmd, depth_mask=args.depth_mask,
                hiz_refine=args.hiz_refine, probe_split=args.probe_split, clusters=args.clusters,
                shaders={p.name: digest(p) for p in [pack / "pack.cfg", *sorted(pack.glob("*.wgsl"))]})
    (out / "run.json").write_text(json.dumps(meta, indent=2))
    log = out / "stdout.log"
    telemetry = None
    with log.open("wb") as stream:
        monitor = None
        if args.gpu_index is not None:
            telemetry = out / "gpu.csv"
            fields = "timestamp,temperature.gpu,clocks.gr"
            if args.clock_reasons:
                fields += ",clocks.mem,power.draw,clocks_throttle_reasons.active"
            monitor = subprocess.Popen([
                "nvidia-smi", "-i", str(args.gpu_index), f"--query-gpu={fields}",
                "--format=csv,noheader", "-l", "1", "-f", str(telemetry),
            ])
        try:
            stream.write(datetime.now().strftime("launch %H:%M:%S.%f\n").encode())
            stream.flush()
            subprocess.run(cmd, cwd=exe.parent, stdout=stream, stderr=subprocess.STDOUT, check=True)
        finally:
            if monitor is not None:
                if monitor.poll() is None:
                    monitor.terminate()
                    monitor.wait()
                elif monitor.returncode:
                    print("GPU monitor failed. Check nvidia-smi and the selected index.")
    results = summarize(log, out, telemetry=telemetry, sustain=args.sustain, clock_reasons=args.clock_reasons)
    if args.reference:
        compare(out, results, args.reference)
        if args.pinned:
            compare_shots(args.reference / "shots", shots, out)


def digest_text(text):
    return hashlib.sha256(text.encode()).hexdigest()


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Print a native 4K flight argv as JSON, optionally with untimed captures."""
import argparse
import csv
import hashlib
import json
import re
from pathlib import Path

TABLE = Path(__file__).resolve().parents[2] / "mods/base/video_presets.csv"
ROUTE = Path(__file__).with_name("stream_flight.txt")
TIERS = ("low", "medium", "high", "max", "ultra")
PROFILES = ("raster-baseline", *(t + "-raster" for t in TIERS), "extreme-distance", "experimental-rtx")
SWITCHES = {
    "clouds": ["core:test_clouds", "core:cloud_shadows"],
    "fog": ["core:test_fog"],
    "shafts": ["base:fx_shafts"],
    "reflections": ["base:fx_reflect", "base:look_rain_mirror"],
    "shadows": ["core:shadows", "base:fx_contact", "base:lamp_shadows", "core:cloud_shadows"],
}


def preset(tier):
    with TABLE.open(newline="") as source:
        result = {}
        for row in csv.DictReader(source):
            key = row["config"]
            if key in result or key.startswith("core:rt_") or key == "core:path_traced":
                raise ValueError(f"invalid preset entry {key}")
            result[key] = json.loads(row[tier])
    return result


def arguments(profile, pack, probes=False, view=None, reach=None, disable=()):
    if profile not in PROFILES:
        raise ValueError(profile)
    shaded = profile != "raster-baseline"
    traced = profile == "experimental-rtx"
    if shaded != bool(pack):
        raise ValueError("Supply --pack only for shaded profiles")
    if (traced or not shaded) and reach:
        raise ValueError("Radiance Cascades need a shaded raster profile")
    if not shaded and disable:
        raise ValueError("Pass switches need a shader pack")
    tier = profile.split("-")[0] if profile.endswith("-raster") else "ultra"
    settings = preset(tier)
    chunks = settings.pop("core:view_distance")
    if profile == "extreme-distance":
        settings["core:lod_distance"] = 2048
    if reach is None:
        reach = 33 if shaded and not traced else 0
    # Controlled comparison. Presentation, wind and lamps stay fixed. Use a
    # fresh process for changes to sampler quality and shadow map allocation.
    settings.update({
        "core:render_scale": 1, "core:vsync": 0, "core:fps_limit": 0,
        "core:frame_gen": 0, "core:dlss": 0, "core:dlss_rr": 0, "core:aa": 1,
        "core:reflex": 1, "core:gpu_probes": int(probes),
        "core:rt_shadows": 0, "core:rt_reflections": 0, "core:path_traced": int(traced),
        "core:radiance_cascades": int(bool(reach)), "core:radiance_distance": reach or 17,
        "core:stream_admission": 2, "core:stream_predict": 1, "core:stream_uploads": 1,
        "core:test_clouds": int(shaded), "core:test_fog": int(shaded),
        "core:fast_leaves": 0, "core:mc_leaves": 1, "base:fx_dof": 0,
    })
    args = ["--size", "3840x2160", "--view", str(view or chunks), "--hide-hud", "--animate-script",
            "--frame-trace", "--log", "frame=debug" if probes else "frame=info"]
    if shaded:
        args += ["--shader-pack", pack]
        settings.update({
            "core:hdr_world": 1, "core:shadow_far": 0, "core:shadow_far_trees": 1,
            "core:soft_clouds": 1, "core:cloud_shadows": 1,
            "base:look_mist_domes": 1, "base:look_rain_mirror": 1, "base:look_leaf_holes": 1,
            "base:lamp_mist": 1, "base:lamp_shadows": 1, "base:fx_wind_life": 3,
        })
        for effect in disable:
            for key in SWITCHES[effect]:
                settings[key] = 0
    else:
        settings["core:shader_pack"] = ""
    # Repeating --config would discard the first list.
    return args + ["--config", ",".join(f"{k}={v}" for k, v in settings.items())]


def capture_route(prefix):
    if not re.fullmatch("[a-zA-Z0-9_-]+", prefix):
        raise ValueError("Use a simple filename prefix for captures")
    text = ROUTE.read_text()
    if not text.rstrip().endswith("quit"):
        raise ValueError("missing end of flight")
    text = text.rstrip().removesuffix("quit")
    for name, pos, pitch in [("valley", "1780.5 202 22.5", -36), ("ridge", "3185.5 276 22.5", -44),
                             ("pine", "1240.5 188 22.5", -42)]:
        text += (f"chat /tp {pos}\nwait 1\nloaded\nlook 270 {pitch}\nlod_settled 180\n"
                 f"wait 2\nchat /time set 7000\nwait 0.2\nshot {prefix}-{name}.png\nwait 1\n")
    return text + "quit\n"


def sweep_route():
    """Short diagnostic slices with identical motion. Never pool with full flights."""
    text = ROUTE.read_text()
    start = text.index("chat /tp")
    leg = text[start:text.index("rec stream outbound begin")]
    lines = [text[:start].rstrip()]
    # Reverse reach order on the second view. The long route remains the scoring reference.
    for chunks, distances in [(16, (0, 17, 33)), (32, (33, 17, 0))]:
        for reach in distances:
            label = f"view{chunks}-rc{reach}"
            lines += [f"view {chunks}", f"set_config core:radiance_cascades {int(reach > 0)}",
                      f"set_config core:radiance_distance {reach or 17}", leg.rstrip(),
                      f"rec sweep {label} begin", "travel 12 linear", f"rec sweep {label} end"]
    # Keep geometry and camera fixed when attributing the cloud and shadow work.
    lines += [leg.split("via ", 1)[0].rstrip()]
    for label, clouds, shadows in [("all", 1, 2), ("no-clouds", 0, 2), ("no-shadows", 1, 0), ("repeat", 1, 2)]:
        lines += [f"set_config core:test_clouds {clouds}", f"set_config core:shadows {shadows}",
                  "chat /time set 7000", "wait 3", f"rec sweep {label} begin", "wait 6", f"rec sweep {label} end"]
    # GPU timestamps arrive later than the submission that produced them.
    return "\n".join(lines + ["wait 1", "quit", ""])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("--pack")
    parser.add_argument("--probes", action="store_true", help="diagnostic timings only")
    parser.add_argument("--view", type=int, choices=(16, 32))
    parser.add_argument("--rc-distance", type=int, choices=(0, 9, 13, 17, 21, 25, 29, 33))
    parser.add_argument("--disable", action="append", choices=SWITCHES, default=[])
    parser.add_argument("--capture", type=Path, help="write a new route with screenshots named after its stem")
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--artifact", action="append", type=Path, default=[],
                        help="hash an executable, mod or shader archive into the manifest")
    parser.add_argument("--sweep", type=Path, help="write an unscored Ultra view, lighting and pass sweep")
    parser.add_argument("--room", action="store_true",
                        help="unscored flight recording and lamp sweep. Modifies a disposable world")
    options = parser.parse_args()
    try:
        if options.sweep:
            if (options.room or options.capture or options.view or options.rc_distance is not None
                    or options.disable or options.profile != "ultra-raster"):
                parser.error("the diagnostic sweep requires unmodified ultra-raster")
            options.probes = True
        args = arguments(options.profile, options.pack, options.probes, options.view,
                         options.rc_distance, options.disable)
        route = options.capture or ROUTE
        if options.sweep:
            route = options.sweep
            del args[args.index("--view"):args.index("--view") + 2]
            unlocked = {"core:radiance_cascades", "core:radiance_distance", "core:test_clouds", "core:shadows"}
            args[-1] = ",".join(pair for pair in args[-1].split(",") if pair.split("=")[0] not in unlocked)
            with route.open("x") as output:
                output.write(sweep_route())
        if options.room:
            if options.capture or options.rc_distance is not None or not options.profile.endswith("-raster"):
                parser.error("the room controls its own captures and local lighting on raster tiers")
            route = ROUTE.with_name("stream_room.txt")
            # Launch overrides are locked. Allow the script to switch reach in place.
            args[-1] = ",".join(pair for pair in args[-1].split(",") if not pair.startswith("core:radiance_"))
        if options.capture:
            text = capture_route(route.stem)
            with route.open("x") as output:
                output.write(text)
        args += ["--script", str(route.resolve())]
        if options.artifact and not options.manifest:
            parser.error("--artifact needs --manifest")
        if options.manifest:
            artifacts = {}
            for artifact in options.artifact:
                if artifact.name in artifacts:
                    parser.error("duplicate artifact filename")
                digest = hashlib.sha256()
                with artifact.open("rb") as f:
                    for chunk in iter(lambda: f.read(1024 * 1024), b""):
                        digest.update(chunk)
                artifacts[artifact.name] = digest.hexdigest()
            manifest = dict(artifacts_sha256=artifacts, profile=options.profile, args=args,
                            diagnostics=options.probes, room=options.room, sweep=bool(options.sweep),
                            route_sha256=hashlib.sha256(route.read_bytes()).hexdigest(),
                            presets_sha256=hashlib.sha256(TABLE.read_bytes()).hexdigest())
            with options.manifest.open("x") as dest:
                json.dump(manifest, dest, indent=2)
        print(json.dumps(args))
    except (ValueError, OSError) as error:
        parser.error(str(error))

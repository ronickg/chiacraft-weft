#!/usr/bin/env python3
"""Build a LOCAL-ONLY resource pack that paints base's blocks with vanilla Minecraft's own textures,
for the plain 1:1 comparison against vanilla (RTX parity stage A). Never commit or ship the output:
the textures are Mojang's, read from Ronald's own client jar.

    python3 -I tools/mcimport/vanilla_pack.py <extracted jar root> <out pack dir>

<extracted jar root> holds assets/minecraft/textures/block (unzip the client jar). Mapping, in order:
1. upstream Weft's old minecraft.txt (ours = theirs; removed 10-31 in 159b507c), block lines only;
2. our old-style names: log_<w>[_top|_stripped|_stripped_top], planks_<w>, leaves_<w>;
3. the same name in both.
The engine's rain and snow streaks go in `core/textures/environment`.
A CTM texture of ours is a folder (stone/stone.ctm): the pack's plain stone.png turns it off, which
vanilla wants. .mcmeta animations become .anim (frametime, interpolate).
"""
import json
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OURS = os.path.join(ROOT, "mods", "base", "assets", "textures", "block")


def old_map():
    txt = subprocess.run(["git", "-C", ROOT, "show", "159b507c^:mods/base/assets/minecraft.txt"],
                         capture_output=True, text=True, check=True).stdout
    m = {}
    for line in txt.splitlines():
        w = line.split()
        if len(w) >= 3 and w[1] == "=" and w[0].startswith("block/") and w[2].startswith("block/") and len(w) == 3:
            m[w[0][6:]] = w[2][6:]
    return m


def renamed(name):
    for pre, fmt in (("log_", "{w}_log"), ("planks_", "{w}_planks"), ("leaves_", "{w}_leaves")):
        if name.startswith(pre):
            w = name[len(pre):]
            if pre == "log_":
                if w.endswith("_stripped_top"):
                    return f"stripped_{w[:-13]}_log_top"
                if w.endswith("_stripped"):
                    return f"stripped_{w[:-9]}_log"
                if w.endswith("_top"):
                    return f"{w[:-4]}_log_top"
            return fmt.format(w=w)
    return None


def main():
    jar, out = sys.argv[1:3]
    theirs = os.path.join(jar, "assets", "minecraft", "textures", "block")
    dst = os.path.join(out, "base", "textures", "block")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(dst)
    with open(os.path.join(out, "pack.cfg"), "w") as f:
        f.write("name = Vanilla 1.21.1 (local test only)\ndescription = Minecraft's own textures, never ship\n")
    ours = sorted({n[:-4] if n.endswith(".png") else n for n in os.listdir(OURS)
                   if n.endswith(".png") or os.path.isdir(os.path.join(OURS, n))})
    om = old_map()
    done, missing = [], []
    for name in ours:
        if name.endswith(("_n", "_s", "_e")):
            continue
        cands = [om.get(name), renamed(name), name]
        src = next((c for c in cands if c and os.path.exists(os.path.join(theirs, c + ".png"))), None)
        if not src:
            missing.append(name)
            continue
        shutil.copy(os.path.join(theirs, src + ".png"), os.path.join(dst, name + ".png"))
        meta = os.path.join(theirs, src + ".png.mcmeta")
        if os.path.exists(meta):
            a = json.load(open(meta)).get("animation", {})
            lines = [f"frametime = {a['frametime']}"] if "frametime" in a else []
            lines += ["interpolate = true"] if a.get("interpolate") else []
            open(os.path.join(dst, name + ".anim"), "w").write("\n".join(lines) + "\n")
        done.append(f"{name} = {src}")
    # The engine's weather (`core`): vanilla's rain and snow streaks.
    env = os.path.join(out, "core", "textures", "environment")
    os.makedirs(env, exist_ok=True)
    for n in ("rain", "snow"):
        src = os.path.join(jar, "assets", "minecraft", "textures", "environment", n + ".png")
        if os.path.exists(os.path.join(ROOT, "crates", "engine", "assets", "textures", "environment", n + ".png")) and os.path.exists(src):
            shutil.copy(src, os.path.join(env, n + ".png"))
            done.append(f"core:environment/{n} = environment/{n}")
    with open(os.path.join(out, "MAP.txt"), "w") as f:
        f.write("# ours = vanilla\n" + "\n".join(done) + "\n\n# no vanilla twin (ours drawn)\n" + "\n".join(missing) + "\n")
    print(f"{len(done)} textures mapped, {len(missing)} of ours with no vanilla twin; see {out}/MAP.txt")


if __name__ == "__main__":
    main()

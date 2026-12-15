#!/usr/bin/env python3
"""Build a LOCAL-ONLY resource pack that paints base's blocks with vanilla Minecraft's own textures,
for the plain 1:1 comparison against vanilla (RTX parity stage A). Never commit or ship the output:
the textures are Mojang's, read from Ronald's own client jar.

    uv run --with pillow python3 -I tools/mcimport/vanilla_pack.py <extracted jar root> <out pack dir> [--pbr "<pack name>"]

--pbr: also each texture's LabPBR maps (`_n`, `_s`) where the source has them, and the pack named so. For the
RTX comparison (11-27, Ronald: "same blocks, textures, and items"): the source is NVIDIA's RTX Remix Materials
pack as Remix draws the demo world with it (`private/rtx-demo-packages/mc/assets` as the jar root's
assets/minecraft); local only as well, never commit or ship it.

    uv run --with pillow python3 -I tools/mcimport/vanilla_pack.py --emissive <pack dir> [<mc package dir>]

--emissive: add glow masks (`_e`) to a built pack for Minecraft's self-lit textures (`SELF_LIT`), as Bliss
draws them lit (its emissive blocks): from each texture's own brightness, so only the flame, the lit tip or
the lamp's bright parts glow. A pack that replaces a texture must bring its `_e` (the engine looks beside the
winning file), so base's lamps get theirs here; the `mc` package's (lantern, froglights, glowstone) are copied
into the pack's `mc/` with their masks. Local only like the pack (12-05: the Bliss comparison's redstone
torches and lamps read unlit).

<extracted jar root> holds assets/minecraft/textures/block (unzip the client jar). Mapping, in order:
1. upstream Weft's old minecraft.txt (ours = theirs; removed 10-31 in 159b507c), block lines only;
2. our old-style names: log_<w>[_top|_stripped|_stripped_top], planks_<w>, leaves_<w>, with our stand-ins
   (`STAND_INS`: cacao for jungle, liana for vine) under the original's name;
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


# Our stand-ins for what the RTX demo world imports (`crates/mcimport/src/map.rs`): its jungle trees
# are our cacao, its vines our liana. Painted with the original's texture, so the sheets compare the
# block and not our picture of it.
STAND_INS = {"cacao": "jungle", "liana": "vine"}
# Our liana has no biome tint, so its vine texture is tinted here as vanilla's jungle foliage
# (`FoliageColor`, jungle 0x30BB0B), where most of the showcase's vines hang.
UNTINTED = {"liana": (0x30, 0xBB, 0x0B)}


def renamed(name):
    # STONE_BRICKS selects a separate tile per face (mods/base/src/blocks.rs).
    # Resolve before copying so --pbr uses the same source for each sidecar.
    if name in ("stonebrick_top", "stonebrick_bottom", "stonebrick_side_1",
                "stonebrick_side_2", "stonebrick_side_3", "stonebrick_side_4"):
        return "stone_bricks"
    for ours, theirs in STAND_INS.items():
        if ours in name.split("_"):
            name = "_".join(theirs if w == ours else w for w in name.split("_"))
    if name == "vine":
        return name
    for pre, fmt in (("log_", "{w}_log"), ("planks_", "{w}_planks"), ("leaves_", "{w}_leaves"), ("sapling_", "{w}_sapling")):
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


# Minecraft's self-lit block textures and how much of each glows: "lamp" the whole face by its brightness
# (a froglight, glowstone), "flame" only its brightest texels (a torch's tip, a lantern's flame, a lit furnace's fire,
# a campfire's flames and embers), "redstone" only its red texels (a powered rail's stripe).
SELF_LIT = {
    "lamp": ["glowstone", "sea_lantern", "shroomlight", "redstone_lamp_on", "ochre_froglight_side", "ochre_froglight_top",
             "verdant_froglight_side", "verdant_froglight_top", "pearlescent_froglight_side", "pearlescent_froglight_top",
             "copper_bulb_lit", "exposed_copper_bulb_lit", "weathered_copper_bulb_lit", "oxidized_copper_bulb_lit",
             "magma", "beacon", "end_rod"],
    "flame": ["redstone_torch", "torch", "soul_torch", "lantern", "soul_lantern", "jack_o_lantern", "furnace_front_on",
              "smoker_front_on", "blast_furnace_front_on", "campfire_fire", "soul_campfire_fire", "campfire_log_lit",
              "soul_campfire_log_lit", "candle_lit"],
    "redstone": ["powered_rail_on"],
}


def glow_mask(src, dst, kind):
    """`dst` (an `_e` picture): red x alpha the glow, from `src`'s texels' brightness. A flame's mask
    is pure red (the engine's `flame_mask`: base's `look_glow_flame` lights it), a lamp's and redstone's grey."""
    from PIL import Image
    img = Image.open(src).convert("RGBA")
    lo, hi = (0.3, 0.8) if kind in ("lamp", "redstone") else (0.62, 0.9)
    out = []
    for r, g, b, a in img.getdata():
        v = max(r, g, b) / 255.0
        if kind == "redstone":
            v = v if r > 2 * max(g, b) else 0.0
        e = min(1.0, max(0.0, (v - lo) / (hi - lo))) if a > 0 else 0.0
        v8 = round(e * 255)
        out.append((v8, 0 if kind == "flame" else v8, 0 if kind == "flame" else v8, 255 if e > 0 else 0))
    m = Image.new("RGBA", img.size)
    m.putdata(out)
    m.save(dst)


def emissive(pack, package=None):
    kind_of = {n: k for k, ns in SELF_LIT.items() for n in ns}
    dst = os.path.join(pack, "base", "textures", "block")
    made = []
    # Base's textures painted from a self-lit one (MAP.txt: `ours = vanilla`).
    for line in open(os.path.join(pack, "MAP.txt")):
        w = line.split(" = ")
        if len(w) == 2 and w[1].strip() in kind_of and os.path.exists(os.path.join(dst, w[0] + ".png")):
            glow_mask(os.path.join(dst, w[0] + ".png"), os.path.join(dst, w[0] + "_e.png"), kind_of[w[1].strip()])
            made.append(f"base:{w[0]} ({w[1].strip()})")
    # The mc package's, copied into the pack beside their masks.
    if package:
        src = os.path.join(package, "assets", "textures", "block")
        mdst = os.path.join(pack, "mc", "textures", "block")
        os.makedirs(mdst, exist_ok=True)
        for n in sorted(os.listdir(src)):
            stem = n[:-4]
            if n.endswith(".png") and stem in kind_of:
                shutil.copy(os.path.join(src, n), os.path.join(mdst, n))
                for extra in (".anim",):
                    if os.path.exists(os.path.join(src, stem + extra)):
                        shutil.copy(os.path.join(src, stem + extra), os.path.join(mdst, stem + extra))
                glow_mask(os.path.join(mdst, n), os.path.join(mdst, stem + "_e.png"), kind_of[stem])
                made.append(f"mc:{stem}")
    with open(os.path.join(pack, "EMISSIVE.txt"), "w") as f:
        f.write("# glow masks (_e) added by vanilla_pack.py --emissive\n" + "\n".join(made) + "\n")
    print(f"{len(made)} glow masks; see {pack}/EMISSIVE.txt")


def main():
    if sys.argv[1] == "--emissive":
        return emissive(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None)
    jar, out = sys.argv[1:3]
    pbr = sys.argv[4] if len(sys.argv) > 4 and sys.argv[3] == "--pbr" else None
    theirs = os.path.join(jar, "assets", "minecraft", "textures", "block")
    dst = os.path.join(out, "base", "textures", "block")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(dst)
    with open(os.path.join(out, "pack.cfg"), "w") as f:
        f.write(f"name = {pbr} (local test only)\ndescription = its textures and LabPBR maps, never ship\n" if pbr
                else "name = Vanilla 1.21.1 (local test only)\ndescription = Minecraft's own textures, never ship\n")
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
        for m in ("_n", "_s") if pbr else ():
            if os.path.exists(os.path.join(theirs, src + m + ".png")):
                shutil.copy(os.path.join(theirs, src + m + ".png"), os.path.join(dst, name + m + ".png"))
        meta = os.path.join(theirs, src + ".png.mcmeta")
        if os.path.exists(meta):
            a = json.load(open(meta)).get("animation", {})
            lines = [f"frametime = {a['frametime']}"] if "frametime" in a else []
            lines += ["interpolate = true"] if a.get("interpolate") else []
            open(os.path.join(dst, name + ".anim"), "w").write("\n".join(lines) + "\n")
        if name in UNTINTED:
            from PIL import Image
            img = Image.open(os.path.join(dst, name + ".png")).convert("RGBA")
            t = UNTINTED[name]
            img.putdata([(r * t[0] // 255, g * t[1] // 255, b * t[2] // 255, a) for r, g, b, a in img.getdata()])
            img.save(os.path.join(dst, name + ".png"))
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

# missing_blocks.py <mc_import.txt> > notes/crew/plans/rtx-parity-blocks.md: the Minecraft blocks an
# imported world uses that the game lacks (the import report's stand-ins and near blocks, one row per
# block with its count), each with its family and the planned block (RTX parity stage A, Ronald 11-26:
# "we can add missing blocks no problem"). Run from an import without the `mc` test package.
import re, sys
from collections import defaultdict

count, ours, kind = defaultdict(int), {}, {}
sec = None
for line in open(sys.argv[1]):
    if not line.startswith("  "):
        sec = "near" if line.startswith("near") else "package" if line.startswith("only") else "stand" if line.startswith("stand") else None
        continue
    if not sec:
        continue
    m = re.match(r"\s+(\S+) -> (\S+) (\d+)", line)
    if not m:
        continue
    name = m.group(1).split("[")[0].split(":")[-1]
    count[name] += int(m.group(3))
    ours.setdefault(name, m.group(2).split("[")[0])
    kind.setdefault(name, sec)

WOODS = ("oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry", "pale_oak", "bamboo",
         "crimson", "warped", "azalea", "flowering_azalea")
SHAPE = re.compile(r"_(stairs|slab|wall|fence|fence_gate)$")
FUNCTION = re.compile(r"(chest|barrel|furnace|smoker|door|trapdoor|bed|sign|button|pressure_plate|rail|redstone|repeater|"
                      r"comparator|piston|observer|dispenser|dropper|hopper|lever|tripwire|lectern|anvil|grindstone|"
                      r"crafting_table|smithing_table|cartography_table|brewing_stand|cauldron|composter|note_block|"
                      r"command_block|spawner|vault|beehive|bee_nest|bookshelf|lodestone|target|bell|banner|skull|"
                      r"flower_pot|potted_|decorated_pot|jukebox|scaffolding|sculk_sensor|sculk_shrieker|sculk_catalyst|"
                      r"lightning_rod|nether_portal|dragon_egg|turtle_egg|copper_bulb)")
MODEL = re.compile(r"(pane$|iron_bars|vine|lichen|sculk_vein|leaf_litter|dripstone|cobweb|carpet|chain$|end_rod|lantern|"
                   r"candle|campfire|^fire$|coral|fan$|pickle|dripleaf|spore_blossom|roots|propagule|amethyst_cluster|"
                   r"_bud$|mushroom_block|mushroom_stem|wheat|carrots|potatoes|beetroots|_stem$|sunflower|wildflowers|"
                   r"torchflower|cactus_flower|fungus|torch$|cocoa)")


def family(n):
    base = SHAPE.sub("", n)
    if SHAPE.search(n):
        return "shape", f"our {base} shape (`#has_shapes`, state mapped)"
    for w in WOODS:
        if n.startswith(w + "_") or n.startswith("stripped_" + w + "_"):
            if re.search(r"_(log|wood|leaves|planks)$", n):
                return "wood", "our species stands in (design); Ronald to say if Minecraft's own trees come in"
    if FUNCTION.search(n):
        return "function", "ours where we have one (check base), else later"
    if MODEL.search(n):
        return "model", "new base block with its model"
    if n.endswith("stained_glass") or n == "tinted_glass":
        return "cube", "new base cube, see-through"
    return "cube", "new base cube"


ORDER = {"cube": 1, "model": 2, "shape": 3, "function": 4, "wood": 5}
rows = sorted(count, key=lambda n: (ORDER[family(n)[0]], -count[n]))
print("# Minecraft blocks the game lacks (generated)\n")
print("From an import of the RTX demo world without the `mc` test package (`tools/mcimport/missing_blocks.py`")
print(f"over its `mc_import.txt`). {len(rows)} blocks, {sum(count.values()):,} placed. Batches in the order they")
print("change the picture: 1 full cubes, 2 blocks with a model, 3 shapes (stairs, slabs, walls, fences), 4")
print("working blocks, 5 woods (our species by design). Textures: placeholders in git; Minecraft's only in the")
print("local test pack; ours from the block-textures pipeline once Ronald approves them.\n")
print("| batch | block | placed | now | family | planned |")
print("|---|---|---|---|---|---|")
for n in rows:
    f, plan = family(n)
    print(f"| {ORDER[f]} | {n} | {count[n]:,} | {ours[n]}{' (near, on purpose)' if kind[n] == 'near' else ''} | {f} | {plan} |")

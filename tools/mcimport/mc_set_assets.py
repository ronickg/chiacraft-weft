# mc_set_assets.py: base's Minecraft set (`mods/base/src/mc_set.rs`) gets its translation keys (en, ru) and
# placeholder textures: a flat 32 px tile in the block's rough colour with a darker rim, so the blocks read
# in the world until the block-textures pipeline paints ours (Ronald approves that art). Only missing keys
# and missing textures are added. Minecraft's own textures stay in the local test pack, never here.
# Run from the repo root: python3 -I tools/mcimport/mc_set_assets.py
import shutil, math, os, re, struct, zlib

SRC = "mods/base/src/mc_set.rs"
TEX = "mods/base/assets/textures/block"
LANG = {"en": "mods/base/assets/lang/en_us.lang", "ru": "mods/base/assets/lang/ru_ru.lang"}

src = open(SRC).read()
dyes = re.findall(r'"(\w+)"', src.split("pub const DYES")[1].split("];")[0])
cubes_part, dyed_part = src.split("pub const DYED")
singles = re.findall(r'c\("(\w+)"', cubes_part.split("pub const CUBES")[1])
kinds = re.findall(r'c\("(\w+)"', dyed_part.split("];")[0])
names = singles + [f"{d}_{k}" for k in kinds for d in dyes if not (k == "stained_glass" and d in ("red", "green", "blue"))]
# Batch 2, the shaped blocks: panes draw in glass and carpets in wool, the rest need a picture of their own.
shaped = re.findall(r'"(\w+)"', src.split("pub const SHAPED: ")[1].split("];")[0])
shaped_dyed = re.findall(r'"(\w+)"', src.split("pub const SHAPED_DYED")[1].split("];")[0])
shaped_all = shaped + [f"{d}_{k}" for k in shaped_dyed for d in dyes]
own_picture = [n for n in shaped_all if not (n.endswith("pane") or n.endswith("carpet") or n == "dirt_path")]
own_picture += ["dirt_path_side", "dirt_path_top"]
HOLES = ("roots", "dripleaf_stem", "small_dripleaf", "coral", "spawner", "vault", "fallen_leaves", "vine", "lichen", "vein", "cobweb", "dripstone", "amethyst", "bud", "iron_bars", "chain")

DYE_RGB = {"white": (233, 236, 236), "orange": (240, 118, 19), "magenta": (189, 68, 179), "light_blue": (58, 175, 217),
           "yellow": (248, 197, 39), "lime": (112, 185, 25), "pink": (237, 141, 172), "gray": (62, 68, 71),
           "light_gray": (142, 142, 134), "cyan": (21, 137, 145), "purple": (121, 42, 172), "blue": (53, 57, 157),
           "brown": (114, 71, 40), "green": (84, 109, 27), "red": (160, 39, 34), "black": (20, 21, 25)}
WORD_RGB = [("dead_", (130, 123, 119)), ("mossy_stone_bricks", (112, 121, 96)), ("cracked_stone_bricks", (114, 113, 113)),
            ("smooth_stone", (158, 158, 158)), ("cobbled_deepslate", (77, 77, 80)), ("smooth_sandstone", (223, 214, 170)),
            ("quartz_block", (235, 229, 222)), ("fallen_leaves", (150, 104, 52)), ("sculk_sensor", (20, 60, 75)), ("sculk_shrieker", (40, 50, 45)),
            ("sculk_catalyst", (30, 40, 45)), ("decorated_pot", (150, 80, 60)), ("flower_pot", (120, 64, 46)),
            ("barrel", (130, 95, 55)), ("trial_spawner", (60, 70, 80)), ("spawner", (40, 50, 60)), ("vault", (70, 75, 85)), ("tuff", (108, 109, 102)), ("deepslate", (77, 77, 80)), ("blackstone", (42, 36, 41)), ("quartz", (235, 229, 222)),
            ("prismarine", (99, 156, 151)), ("dark_prismarine", (52, 92, 76)), ("sea_lantern", (172, 199, 190)),
            ("sculk", (12, 30, 36)), ("amethyst", (133, 97, 191)), ("lapis", (31, 67, 140)), ("emerald", (42, 203, 87)),
            ("raw_copper", (154, 105, 79)), ("raw_gold", (221, 169, 46)), ("netherite", (66, 61, 63)),
            ("oxidized", (82, 162, 132)), ("weathered", (108, 153, 110)), ("exposed", (161, 125, 103)), ("copper", (192, 107, 79)),
            ("shroomlight", (240, 146, 70)), ("ochre", (250, 245, 206)), ("verdant", (229, 244, 228)),
            ("pearlescent", (245, 240, 239)), ("bamboo", (127, 144, 57)), ("soul_sand", (81, 62, 50)), ("brewing_stand", (120, 110, 100)), ("dragon_egg", (22, 12, 28)), ("terracotta", (152, 94, 67)), ("polished_andesite", (132, 135, 134)), ("polished_granite", (154, 106, 89)),
            ("netherrack", (98, 38, 38)), ("magma_block", (142, 63, 31)), ("crying_obsidian", (33, 10, 60)),
            ("raw_iron_block", (166, 136, 107)), ("packed_mud", (142, 107, 80)), ("deepslate_", (80, 80, 84)), ("andesite", (136, 136, 137)), ("polished_diorite", (192, 193, 194)), ("diorite", (188, 188, 189)),
            ("calcite", (223, 224, 220)), ("smooth_basalt", (72, 72, 78)), ("dripstone_block", (134, 107, 92)), ("rooted_dirt", (144, 103, 76)),
            ("mud", (60, 57, 60)), ("packed_ice", (141, 180, 250)), ("blue_ice", (116, 167, 253)), ("soul_torch", (90, 200, 210)),
            ("wet_sponge", (171, 181, 70)), ("sponge", (195, 192, 74)), ("bone", (229, 225, 207)), ("basalt", (88, 88, 91)),
            ("end_stone", (219, 222, 158)), ("mud_bricks", (137, 103, 79)), ("stone_bricks", (119, 118, 119)),
            ("red_mushroom", (200, 46, 45)), ("brown_mushroom", (149, 111, 81)), ("mushroom_stem", (203, 196, 185)),
            ("vine", (48, 110, 30)), ("glow_lichen", (112, 131, 121)), ("cobweb", (220, 220, 220)),
            ("dripstone", (129, 102, 89)), ("soul_lantern", (70, 140, 150)), ("lantern", (210, 150, 60)),
            ("chain", (60, 64, 75)), ("end_rod", (235, 225, 220)), ("candle", (225, 200, 150)), ("iron_bars", (110, 110, 110)),
            ("dirt_path", (148, 122, 65)), ("sea_pickle", (106, 113, 42)), ("big_dripleaf_stem", (90, 120, 40)),
            ("big_dripleaf", (112, 145, 46)), ("small_dripleaf", (93, 130, 44)), ("cocoa", (145, 85, 38)),
            ("note_block", (100, 66, 50)), ("mangrove_roots", (75, 60, 39)), ("cartography_table", (103, 84, 62)),
            ("smithing_table", (57, 58, 70)), ("nether_bricks", (44, 22, 26)), ("hopper", (67, 67, 70)),
            ("hanging_roots", (161, 116, 92)), ("skeleton_skull", (196, 196, 188)), ("cauldron", (60, 60, 64)),
            ("composter", (115, 78, 41)),
            ("tube_coral_block", (49, 87, 206)), ("bubble_coral_block", (161, 24, 160)),
            ("fire_coral_block", (167, 38, 47)), ("horn_coral_block", (216, 199, 66)), ("chiseled_sandstone", (216, 203, 155)),
            ("beehive", (180, 146, 90)), ("repeating_command_block", (110, 80, 160)), ("chain_command_block", (90, 150, 120)),
            ("command_block", (180, 130, 100)), ("target", (225, 200, 180)),
            ("bee_nest", (200, 160, 80)), ("lodestone", (130, 130, 135))]


def colour(n):
    for d in sorted(DYE_RGB, key=len, reverse=True):
        if n.startswith(d + "_"):
            r, g, b = DYE_RGB[d]
            if n.endswith("terracotta") and "glazed" not in n:  # terracotta is dull, a clay brown under the dye
                r, g, b = (r + 150) // 2 - 20, (g + 90) // 2 - 10, (b + 70) // 2 - 10
            return (r, g, b, 140 if n.endswith("stained_glass") else 255)
    for w, rgb in WORD_RGB:
        if w in n:
            return (*rgb, 255)
    return (128, 128, 128, 255)


def png(path, rgba, rim, holes):
    def px(x, y):
        edge = x in (0, 31) or y in (0, 31)
        hole = holes and 2 < x < 29 and 2 < y < 29 and (x // 4 + y // 4) % 2 == 0 and x % 4 and y % 4
        return (0, 0, 0, 0) if hole else rim if edge else rgba
    png_px(path, px)


def png_px(path, px):
    rows = []
    for y in range(32):
        row = bytearray([0])
        for x in range(32):
            row += bytes(px(x, y))
        rows.append(bytes(row))
    raw = b"".join(rows)
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 6, 0, 0, 0)) + \
        chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    open(path, "wb").write(data)


RU_DYE = {"white": "белый", "orange": "оранжевый", "magenta": "сиреневый", "light_blue": "голубой", "yellow": "жёлтый",
          "lime": "лаймовый", "pink": "розовый", "gray": "серый", "light_gray": "светло-серый", "cyan": "бирюзовый",
          "purple": "фиолетовый", "blue": "синий", "brown": "коричневый", "green": "зелёный", "red": "красный",
          "black": "чёрный"}
# kind: (English, Russian noun, its gender: m, f, n)
RU_SHAPED_KIND = {"stained_glass_pane": ("Stained Glass Pane", "окрашенная стеклянная панель", "f"),
                  "carpet": ("Carpet", "ковёр", "m"), "candle": ("Candle", "свеча", "f")}
RU_KIND = {"wool": ("Wool", "шерсть", "f"), "concrete": ("Concrete", "бетон", "m"),
           "concrete_powder": ("Concrete Powder", "сухой бетон", "m"), "terracotta": ("Terracotta", "терракота", "f"),
           "glazed_terracotta": ("Glazed Terracotta", "глазурованная керамика", "f"),
           "stained_glass": ("Stained Glass", "окрашенное стекло", "n")}
RU_SINGLE = {
    "tuff": "Туф", "polished_tuff": "Полированный туф", "chiseled_tuff": "Резной туф", "tuff_bricks": "Туфовые кирпичи",
    "chiseled_tuff_bricks": "Резные туфовые кирпичи", "deepslate": "Глубинный сланец",
    "polished_deepslate": "Полированный глубинный сланец", "chiseled_deepslate": "Резной глубинный сланец",
    "deepslate_bricks": "Глубинносланцевые кирпичи", "cracked_deepslate_bricks": "Потрескавшиеся глубинносланцевые кирпичи",
    "deepslate_tiles": "Глубинносланцевая плитка", "cracked_deepslate_tiles": "Потрескавшаяся глубинносланцевая плитка",
    "reinforced_deepslate": "Укреплённый глубинный сланец", "chiseled_stone_bricks": "Резные каменные кирпичи",
    "mud_bricks": "Глиняные кирпичи", "end_stone": "Камень Края", "bone_block": "Костяной блок",
    "polished_basalt": "Полированный базальт", "blackstone": "Чернокамень", "polished_blackstone": "Полированный чернокамень",
    "polished_blackstone_bricks": "Полированные чернокаменные кирпичи", "gilded_blackstone": "Позолоченный чернокамень",
    "smooth_quartz": "Гладкий кварц", "quartz_bricks": "Кварцевые кирпичи", "chiseled_quartz_block": "Резной кварцевый блок",
    "prismarine": "Призмарин", "prismarine_bricks": "Призмариновые кирпичи", "dark_prismarine": "Тёмный призмарин",
    "sea_lantern": "Морской фонарь", "sculk": "Скалк", "amethyst_block": "Аметистовый блок",
    "budding_amethyst": "Растущий аметист", "lapis_ore": "Лазуритовая руда", "deepslate_lapis_ore": "Глубинная лазуритовая руда",
    "emerald_ore": "Изумрудная руда", "deepslate_emerald_ore": "Глубинная изумрудная руда", "lapis_block": "Лазуритовый блок",
    "emerald_block": "Изумрудный блок", "raw_copper_block": "Блок необработанной меди",
    "raw_gold_block": "Блок необработанного золота", "netherite_block": "Незеритовый блок", "cut_copper": "Резная медь",
    "chiseled_copper": "Точёная медь", "copper_grate": "Медная решётка", "exposed_copper": "Потускневшая медь",
    "exposed_cut_copper": "Потускневшая резная медь", "exposed_chiseled_copper": "Потускневшая точёная медь",
    "exposed_copper_grate": "Потускневшая медная решётка", "weathered_copper": "Выветренная медь",
    "weathered_cut_copper": "Выветренная резная медь", "weathered_chiseled_copper": "Выветренная точёная медь",
    "weathered_copper_grate": "Выветренная медная решётка", "oxidized_copper": "Окисленная медь",
    "oxidized_cut_copper": "Окисленная резная медь", "oxidized_chiseled_copper": "Окисленная точёная медь",
    "oxidized_copper_grate": "Окисленная медная решётка", "shroomlight": "Грибосвет", "ochre_froglight": "Охряной жабосвет",
    "verdant_froglight": "Зелёный жабосвет", "pearlescent_froglight": "Перламутровый жабосвет",
    "bamboo_block": "Бамбуковый блок", "soul_sand": "Песок душ", "sponge": "Губка", "wet_sponge": "Мокрая губка",
    "mossy_stone_bricks": "Замшелые каменные кирпичи", "cracked_stone_bricks": "Потрескавшиеся каменные кирпичи",
    "smooth_stone": "Гладкий камень", "cobbled_deepslate": "Колотый глубинный сланец",
    "smooth_sandstone": "Гладкий песчаник", "quartz_block": "Кварцевый блок",
    "red_mushroom_block": "Блок красного гриба", "brown_mushroom_block": "Блок коричневого гриба",
    "mushroom_stem": "Ножка гриба", "glass_pane": "Стеклянная панель", "iron_bars": "Железная решётка", "vine": "Лоза",
    "glow_lichen": "Светящийся лишайник", "sculk_vein": "Скалковая жила", "cobweb": "Паутина",
    # The comparison set (mc_set.rs COMPARISON_SET), may be removed later.
    "brewing_stand": "Варочная стойка", "dragon_egg": "Яйцо дракона", "soul_torch": "Факел душ",
    "andesite": "Андезит", "diorite": "Диорит", "polished_diorite": "Полированный диорит", "calcite": "Кальцит",
    "smooth_basalt": "Гладкий базальт", "dripstone_block": "Натёчный камень", "rooted_dirt": "Земля с корнями",
    "mud": "Грязь", "packed_ice": "Плотный лёд", "blue_ice": "Синий лёд",
    "terracotta": "Терракота", "polished_andesite": "Полированный андезит",
    "polished_granite": "Полированный гранит", "netherrack": "Незеррак", "magma_block": "Магмовый блок",
    "crying_obsidian": "Плачущий обсидиан", "raw_iron_block": "Блок необработанного железа", "packed_mud": "Утрамбованная грязь",
    "deepslate_coal_ore": "Глубинносланцевая угольная руда", "deepslate_iron_ore": "Глубинносланцевая железная руда",
    "deepslate_copper_ore": "Глубинносланцевая медная руда", "deepslate_gold_ore": "Глубинносланцевая золотая руда",
    "deepslate_diamond_ore": "Глубинносланцевая алмазная руда", "deepslate_redstone_ore": "Глубинносланцевая редстоуновая руда",
    "moss_carpet": "Моховой ковёр", "pointed_dripstone": "Острый капельник", "lantern": "Фонарь",
    "soul_lantern": "Фонарь душ", "chain": "Цепь", "end_rod": "Стержень Края", "candle": "Свеча",
    "amethyst_cluster": "Аметистовая друза", "large_amethyst_bud": "Большой росток аметиста",
    "medium_amethyst_bud": "Средний росток аметиста", "small_amethyst_bud": "Маленький росток аметиста",
    "dirt_path": "Тропинка", "sea_pickle": "Морской огурец", "big_dripleaf": "Большой капельник",
    "big_dripleaf_stem": "Стебель большого капельника", "small_dripleaf": "Малый капельник", "cocoa": "Какао", "fallen_leaves": "Опавшие листья", "sculk_sensor": "Скалковый сенсор",
    "sculk_shrieker": "Скалковый крикун", "decorated_pot": "Расписной горшок", "flower_pot": "Цветочный горшок",
    "sculk_catalyst": "Скалковый катализатор", "barrel": "Бочка", "spawner": "Рассадник", "vault": "Хранилище",
    "trial_spawner": "Рассадник испытаний",
}
RU_KIND.update(RU_SHAPED_KIND)


def ru_adj(adj, g):
    if g == "m":
        return adj
    stem, end = adj[:-2], adj[-2:]
    soft = end == "ий" and stem.endswith("син")
    return stem + ({"f": "яя", "n": "ее"}[g] if soft else {"f": "ая", "n": "ое"}[g])


def en(n):
    # Minecraft names a thing on a wall as it names it standing (an oak sign, a red banner).
    if n.endswith(("_wall_sign", "_wall_hanging_sign", "_wall_skull", "_wall_banner")):
        return en(n.replace("_wall_", "_", 1))
    if n in ("lapis_block",):
        return "Block of Lapis Lazuli"
    for k, (e, _, _) in RU_KIND.items():
        for d in dyes:
            if n == f"{d}_{k}":
                return d.replace("_", " ").title() + " " + e
    special = {"cave_vines_plant": "Cave Vines", "light_weighted_pressure_plate": "Light Weighted Pressure Plate", "emerald_block": "Block of Emerald", "netherite_block": "Block of Netherite",
               "raw_copper_block": "Block of Raw Copper", "raw_gold_block": "Block of Raw Gold",
               "chiseled_quartz_block": "Chiseled Quartz Block", "deepslate_lapis_ore": "Deepslate Lapis Lazuli Ore",
               "lapis_ore": "Lapis Lazuli Ore", "bamboo_block": "Block of Bamboo"}
    return special.get(n, n.replace("_", " ").title())


def ru(n):
    for k, (_, noun, g) in RU_KIND.items():
        for d in dyes:
            if n == f"{d}_{k}":
                s = ru_adj(RU_DYE[d], g) + " " + noun
                return s[0].upper() + s[1:]
    return RU_SINGLE[n]


made = 0
for n in names + own_picture:
    p = os.path.join(TEX, n + ".png")
    if not os.path.exists(p):
        rgba = colour(n)
        rim = tuple(max(0, v - 40) for v in rgba[:3]) + (rgba[3],)
        png(p, rgba, rim, "grate" in n or any(h in n for h in HOLES))
        made += 1
names = names + shaped_all
# Minecraft's woods (mc_set.rs WOODS, AZALEA_LEAVES): the textures blocks.rs's log/planks/leaves draw them
# in, leaves grey for the tint (as base's tinted leaves are) but azalea's, drawn in their own colours.
WOOD = {"jungle": ((87, 67, 26), (160, 115, 80)), "dark_oak": ((60, 46, 26), (66, 43, 20)),
        "mangrove": ((84, 66, 36), (117, 54, 48))}
RU_WOOD = {"jungle": ("Тропическое бревно", "Окорённое тропическое бревно", "Тропические доски", "Тропическая листва",
                      "Тропический забор", "Тропическая калитка"),
           "dark_oak": ("Бревно тёмного дуба", "Окорённое бревно тёмного дуба", "Доски из тёмного дуба", "Листва тёмного дуба",
                        "Забор из тёмного дуба", "Калитка из тёмного дуба"),
           "mangrove": ("Мангровое бревно", "Окорённое мангровое бревно", "Мангровые доски", "Мангровая листва",
                        "Мангровый забор", "Мангровая калитка")}
for w, (bark, plank) in WOOD.items():
    light = tuple(min(255, v + 50) for v in plank)
    for t, rgb, holes in [(f"log_{w}", bark, False), (f"log_{w}_top", plank, False), (f"log_{w}_stripped", light, False),
                          (f"log_{w}_stripped_top", plank, False), (f"planks_{w}", plank, False),
                          (f"leaves_{w}", (173, 173, 173), True)]:
        pth = os.path.join(TEX, t + ".png")
        if not os.path.exists(pth):
            png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), holes)
            made += 1
    log_, stripped, planks_, leaves_, fence, gate = RU_WOOD[w]
    RU_SINGLE.update({f"{w}_log": log_, f"stripped_{w}_log": stripped, f"{w}_planks": planks_, f"{w}_leaves": leaves_,
                      f"{w}_fence": fence, f"{w}_fence_gate": gate})
    names += [f"{w}_log", f"stripped_{w}_log", f"{w}_planks", f"{w}_leaves", f"{w}_fence", f"{w}_fence_gate"]
for a, rgb, ru_name in [("azalea", (90, 117, 45), "Листва азалии"), ("flowering_azalea", (100, 112, 60), "Листва цветущей азалии")]:
    pth = os.path.join(TEX, f"leaves_{a}.png")
    if not os.path.exists(pth):
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), True)
        made += 1
    RU_SINGLE[f"{a}_leaves"] = ru_name
    names.append(f"{a}_leaves")
# Trapdoors (mc_set.rs trapdoors): the woods' draw in their planks, copper's need a picture.
RU_TD = {"oak": "Дубовый люк", "spruce": "Еловый люк", "birch": "Берёзовый люк", "jungle": "Тропический люк",
         "acacia": "Акациевый люк", "dark_oak": "Люк из тёмного дуба", "mangrove": "Мангровый люк"}
for w, ru_name in RU_TD.items():
    RU_SINGLE[f"{w}_trapdoor"] = ru_name
    names.append(f"{w}_trapdoor")
    # (11-29) Each in a picture of its own name, a copy of its planks (Minecraft's in the comparison's pack).
    pth = os.path.join(TEX, f"{w}_trapdoor.png")
    if not os.path.exists(pth):
        shutil.copyfile(os.path.join(TEX, f"planks_{w}.png"), pth)
        made += 1
for n, rgb, ru_name in [("bamboo_trapdoor", (190, 170, 80), "Бамбуковый люк"), ("iron_trapdoor", (200, 200, 200), "Железный люк")]:
    pth = os.path.join(TEX, n + ".png")
    if not os.path.exists(pth):
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), True)
        made += 1
    RU_SINGLE[n] = ru_name
    names.append(n)
for age, rgb, ru_name in [("", (180, 108, 80), "Медный люк"), ("exposed_", (160, 120, 98), "Потемневший медный люк"),
                          ("weathered_", (108, 150, 110), "Выветренный медный люк"), ("oxidized_", (82, 160, 140), "Окисленный медный люк")]:
    n = f"{age}copper_trapdoor"
    pth = os.path.join(TEX, n + ".png")
    if not os.path.exists(pth):
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), True)
        made += 1
    RU_SINGLE[n] = ru_name
    names.append(n)
# Copper bulbs (mc_set.rs BULBS): off and lit, by age.
for age, rgb, ru_name in [("", (180, 108, 80), "Медная лампа"), ("exposed_", (160, 120, 98), "Потемневшая медная лампа"),
                          ("weathered_", (108, 150, 110), "Выветренная медная лампа"),
                          ("oxidized_", (82, 160, 140), "Окисленная медная лампа")]:
    n = f"{age}copper_bulb"
    for t, c in [(n, rgb), (n + "_lit", tuple(min(255, v + 70) for v in rgb))]:
        pth = os.path.join(TEX, t + ".png")
        if not os.path.exists(pth):
            png(pth, c + (255,), tuple(max(0, v - 40) for v in c) + (255,), False)
            made += 1
    RU_SINGLE[n] = ru_name
    names.append(n)
# Rails (mc_set.rs rails): two iron rails on wooden ties, straight (north to south) and the curve from south to
# east that Minecraft's picture is, see-through between.
IRON, TIE = (150, 150, 155, 255), (112, 82, 50, 255)


def rail_px(x, y):
    if x in (6, 7, 24, 25):
        return IRON
    return TIE if 3 <= x <= 28 and y % 8 in (2, 3, 4) else (0, 0, 0, 0)


def corner_px(x, y):
    r = ((x - 31.5) ** 2 + (y - 31.5) ** 2) ** 0.5
    if 6.5 <= r < 8.5 or 24.5 <= r < 26.5:
        return IRON
    tie = int(math.degrees(math.atan2(31.5 - y, 31.5 - x)) / 7.5) % 3 == 0  # a tie every 22.5 degrees
    return TIE if 3 <= r <= 29 and tie else (0, 0, 0, 0)


for t, f in [("rail", rail_px), ("rail_corner", corner_px)]:
    pth = os.path.join(TEX, t + ".png")
    if not os.path.exists(pth):
        png_px(pth, f)
        made += 1
RU_SINGLE["rail"] = "Рельсы"
# Corals (mc_set.rs CORALS): a plant, a fan and the fan on a wall (drawn in the fan's picture).
CORAL = {"tube": ((49, 87, 206), "Трубчатый"), "brain": ((207, 91, 159), "Мозговой"),
         "bubble": ((161, 24, 160), "Пузырчатый"), "fire": ((167, 38, 47), "Огненный"), "horn": ((216, 199, 66), "Роговой")}
for k, (rgb, adj) in CORAL.items():
    for t in (f"{k}_coral", f"{k}_coral_fan"):
        pth = os.path.join(TEX, t + ".png")
        if not os.path.exists(pth):
            png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), True)
            made += 1
    RU_SINGLE.update({f"{k}_coral": f"{adj} коралл", f"{k}_coral_fan": f"{adj} коралловый веер",
                      f"{k}_coral_wall_fan": f"{adj} коралловый веер"})
    names += [f"{k}_coral", f"{k}_coral_fan", f"{k}_coral_wall_fan"]
names.append("rail")
# Batch 7 (mc_set.rs decorations): signs draw in their wood's planks, banners in their dye's wool; the rest
# have a picture above, or another's (DRAWN_AS).
RU_SINGLE.update({"note_block": "Нотный блок", "mangrove_roots": "Мангровые корни", "cartography_table": "Стол картографа",
                  "smithing_table": "Кузнечный стол", "nether_bricks": "Незерские кирпичи", "hopper": "Воронка",
                  "hanging_roots": "Свисающие корни", "skeleton_skull": "Череп скелета", "skeleton_wall_skull": "Череп скелета",
                  "cauldron": "Котёл", "water_cauldron": "Котёл с водой", "composter": "Компостер",
                  "nether_brick_fence": "Забор из незерских кирпичей"})
names += ["skeleton_wall_skull", "water_cauldron", "nether_brick_fence"]
RU_SIGN_WOOD = {"oak": ("Дубовая", "Дубовая подвесная"), "spruce": ("Еловая", "Еловая подвесная"),
                "birch": ("Берёзовая", "Берёзовая подвесная"), "jungle": ("Тропическая", "Тропическая подвесная"),
                "acacia": ("Акациевая", "Акациевая подвесная"), "dark_oak": ("Табличка из тёмного дуба", "Подвесная табличка из тёмного дуба"),
                "mangrove": ("Мангровая", "Мангровая подвесная"), "cherry": ("Вишнёвая", "Вишнёвая подвесная")}
sign_woods = re.findall(r'"(\w+)"', src.split("pub const SIGN_WOODS")[1].split("];")[0])
for w in sign_woods:
    plain, hanging = RU_SIGN_WOOD[w]
    if w == "dark_oak":
        ru_plain, ru_hanging = plain, hanging
    else:
        ru_plain, ru_hanging = plain + " табличка", hanging + " табличка"
    RU_SINGLE.update({f"{w}_sign": ru_plain, f"{w}_wall_sign": ru_plain, f"{w}_hanging_sign": ru_hanging,
                      f"{w}_wall_hanging_sign": ru_hanging})
    names += [f"{w}_sign", f"{w}_wall_sign", f"{w}_hanging_sign", f"{w}_wall_hanging_sign"]
RU_KIND.update({"banner": ("Banner", "флаг", "m"), "wall_banner": ("Banner", "флаг", "m")})
names += [f"{d}_{k}" for d in dyes for k in ("banner", "wall_banner")]
# Batch 8 plants (mc_set.rs PLANTS, PLANT_PICTURES): names; pictures with holes but the azalea's top.
PLANT_RGB = {"bamboo_stalk": (93, 144, 19), "bamboo_small_leaves": (81, 130, 30), "bamboo_large_leaves": (81, 130, 30),
             "cave_vines": (80, 106, 42), "cave_vines_lit": (220, 140, 50), "cave_vines_plant": (80, 106, 42),
             "cave_vines_plant_lit": (220, 140, 50), "azalea_top": (101, 124, 47), "azalea_side": (101, 124, 47),
             "azalea_plant": (95, 75, 45), "flowering_azalea_top": (112, 112, 70), "flowering_azalea_side": (112, 112, 70),
             "pink_petals": (240, 160, 200), "spore_blossom": (205, 95, 160), "soul_fire": (60, 210, 220)}
for t in re.findall(r'"(\w+)"', src.split("pub const PLANT_PICTURES")[1].split("];")[0]):
    pth = os.path.join(TEX, t + ".png")
    if not os.path.exists(pth):
        rgb = PLANT_RGB[t]
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), not t.endswith("_top"))
        made += 1
RU_SINGLE.update({"bamboo": "Бамбук", "cave_vines": "Пещерные лианы", "cave_vines_plant": "Пещерные лианы",
                  "azalea": "Азалия", "flowering_azalea": "Цветущая азалия", "pink_petals": "Розовые лепестки",
                  "spore_blossom": "Спороцвет", "soul_fire": "Огонь душ",
                  "tube_coral_block": "Блок трубчатого коралла", "bubble_coral_block": "Блок пузырчатого коралла",
                  "fire_coral_block": "Блок огненного коралла", "horn_coral_block": "Блок рогового коралла",
                  "dead_tube_coral_block": "Мёртвый блок трубчатого коралла", "dead_brain_coral_block": "Мёртвый блок мозгового коралла",
                  "dead_bubble_coral_block": "Мёртвый блок пузырчатого коралла", "dead_fire_coral_block": "Мёртвый блок огненного коралла",
                  "dead_horn_coral_block": "Мёртвый блок рогового коралла", "chiseled_sandstone": "Резной песчаник",
                  "beehive": "Улей", "command_block": "Командный блок",
                  "repeating_command_block": "Повторяющийся командный блок", "chain_command_block": "Цепной командный блок",
                  "target": "Мишень"})
names += re.findall(r'"(\w+)"', src.split("pub const PLANTS")[1].split("];")[0])
# Batch 10 (mc_set.rs PLATES, TALL_FLOWERS): plates draw in their material; flowers and the calibrated sensor
# need pictures.
RU_PLATE = {"stone": "Каменная нажимная плита", "polished_blackstone": "Нажимная плита из полированного чернокамня",
            "oak": "Дубовая нажимная плита", "spruce": "Еловая нажимная плита", "birch": "Берёзовая нажимная плита",
            "jungle": "Тропическая нажимная плита", "acacia": "Акациевая нажимная плита",
            "dark_oak": "Нажимная плита из тёмного дуба", "mangrove": "Мангровая нажимная плита",
            "cherry": "Вишнёвая нажимная плита", "light_weighted": "Лёгкая нажимная плита",
            "heavy_weighted": "Тяжёлая нажимная плита"}
for k in re.findall(r'\("(\w+)", "\w+"\)', src.split("pub const PLATES")[1].split("];")[0]):
    RU_SINGLE[f"{k}_pressure_plate"] = RU_PLATE[k]
    names.append(f"{k}_pressure_plate")
TALL = {"sunflower": ((230, 190, 40), "Подсолнух"), "lilac": ((190, 140, 200), "Сирень"),
        "rose_bush": ((180, 40, 50), "Розовый куст"), "peony": ((230, 170, 200), "Пион")}
for n, (rgb, ru_name) in TALL.items():
    for t, c in [(f"{n}_bottom", (70, 120, 40)), (f"{n}_top", rgb)]:
        pth = os.path.join(TEX, t + ".png")
        if not os.path.exists(pth):
            png(pth, c + (255,), tuple(max(0, v - 40) for v in c) + (255,), True)
            made += 1
    RU_SINGLE[n] = ru_name
    names.append(n)
pth = os.path.join(TEX, "calibrated_sculk_sensor.png")
if not os.path.exists(pth):
    png(pth, (25, 55, 80, 255), (10, 30, 50, 255), False)
    made += 1
# Small flowers (mc_set.rs FLOWERS): a picture each and names.
SMALL = {"poppy": ((200, 30, 30), "Мак"), "allium": ((170, 110, 210), "Лук-резанец"),
         "azure_bluet": ((220, 225, 235), "Хаустония серая"), "blue_orchid": ((40, 160, 220), "Синяя орхидея"),
         "cornflower": ((70, 100, 200), "Василёк"), "oxeye_daisy": ((235, 235, 220), "Ромашка"),
         "red_tulip": ((210, 40, 30), "Красный тюльпан"), "orange_tulip": ((230, 120, 30), "Оранжевый тюльпан"),
         "pink_tulip": ((230, 160, 190), "Розовый тюльпан"), "white_tulip": ((235, 235, 235), "Белый тюльпан")}
assert list(SMALL) == re.findall(r'"(\w+)"', src.split("pub const FLOWERS")[1].split("];")[0]), "FLOWERS changed"
for n, (rgb, ru_name) in SMALL.items():
    pth = os.path.join(TEX, n + ".png")
    if not os.path.exists(pth):
        png(pth, rgb + (255,), (70, 120, 40, 255), True)
        made += 1
    RU_SINGLE[n] = ru_name
    names.append(n)
RU_SINGLE.update({"calibrated_sculk_sensor": "Калиброванный сенсор скалка", "bee_nest": "Пчелиное гнездо",
                  "lodestone": "Магнетит"})
names.append("calibrated_sculk_sensor")
# Doors (doors.rs MC_DOORS): each kind's picture, its leaf in the left half, and names.
DOOR = {"spruce": ((114, 84, 48), "Еловая дверь"), "birch": ((196, 179, 123), "Берёзовая дверь"),
        "jungle": ((160, 115, 80), "Тропическая дверь"), "acacia": ((168, 90, 50), "Акациевая дверь"),
        "dark_oak": ((66, 43, 20), "Дверь из тёмного дуба"), "mangrove": ((117, 54, 48), "Мангровая дверь"),
        "cherry": ((226, 178, 172), "Вишнёвая дверь"), "copper": ((192, 107, 79), "Медная дверь"),
        "exposed_copper": ((161, 125, 103), "Потемневшая медная дверь"),
        "weathered_copper": ((108, 153, 110), "Выветренная медная дверь"),
        "oxidized_copper": ((82, 162, 132), "Окисленная медная дверь")}
door_kinds = re.findall(r'"(\w+)"', open("mods/base/src/doors.rs").read().split("pub const MC_DOORS")[1].split("];")[0])
for k in door_kinds:
    rgb, ru_name = DOOR[k]
    pth = os.path.join(TEX, f"door_{k}.png")
    if not os.path.exists(pth):
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), False)
        made += 1
    RU_SINGLE[f"{k}_door"] = ru_name
    names.append(f"{k}_door")
# The comparison set's fourth batch beyond its cubes (mc_set.rs COMPARISON_FOURTH, COMPARISON_FOURTH_PICTURES).
FOURTH_RGB = {"cut_sandstone": (216, 203, 155), "large_fern_bottom": (150, 150, 150), "large_fern_top": (150, 150, 150),
              "tall_seagrass_bottom": (60, 130, 40), "tall_seagrass_top": (60, 130, 40), "kelp_plant": (70, 110, 40)}
for t in re.findall(r'"(\w+)"', src.split("pub const COMPARISON_FOURTH_PICTURES")[1].split("];")[0]):
    pth = os.path.join(TEX, t + ".png")
    if not os.path.exists(pth):
        rgb = FOURTH_RGB[t]
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), t != "cut_sandstone")
        made += 1
RU_SINGLE.update({"cut_sandstone": "Обработанный песчаник", "large_fern": "Большой папоротник",
                  "tall_seagrass": "Высокие водоросли", "kelp_plant": "Стебель ламинарии"})
names += re.findall(r'"(\w+)"', src.split("pub const COMPARISON_FOURTH:")[1].split("];")[0])
# ... and its fifth (COMPARISON_FIFTH; the pictures are the blocks' names).
FIFTH_RGB = {"bell": (220, 180, 60), "tripwire": (200, 200, 200), "tripwire_hook": (150, 130, 110),
             "torchflower": (230, 140, 60), "mangrove_propagule": (110, 140, 60), "bamboo_fence": (190, 170, 80),
             "lightning_rod": (192, 107, 79), "turtle_egg": (230, 230, 200)}
fifth = re.findall(r'"(\w+)"', src.split("pub const COMPARISON_FIFTH:")[1].split("];")[0])
for t in fifth:
    pth = os.path.join(TEX, t + ".png")
    if not os.path.exists(pth):
        rgb = FIFTH_RGB[t]
        png(pth, rgb + (255,), tuple(max(0, v - 40) for v in rgb) + (255,), t in ("tripwire", "torchflower", "mangrove_propagule"))
        made += 1
RU_SINGLE.update({"bell": "Колокол", "tripwire": "Натянутая нить", "tripwire_hook": "Крюк", "torchflower": "Факельник",
                  "mangrove_propagule": "Мангровый росток", "bamboo_fence": "Бамбуковый забор", "lightning_rod": "Громоотвод",
                  "turtle_egg": "Черепашье яйцо"})
names += fifth
# ... and its beds (COMPARISON_BEDS): each colour's eight pictures base's bed's own as placeholders (all red
# without the comparison's pack, which draws Minecraft's pictures of each colour).
RU_KIND["bed"] = ("Bed", "кровать", "f")
bed_pics = re.findall(r'"(\w+)"', src.split("pub const COMPARISON_BED_PICTURES")[1].split("];")[0])
beds = re.findall(r'"(\w+)"', src.split("pub const COMPARISON_BEDS")[1].split("];")[0])
for b in beds:
    colour = b[: -len("_bed")]
    for t in bed_pics:
        pth = os.path.join(TEX, f"{colour}_{t}.png")
        if not os.path.exists(pth):
            shutil.copyfile(os.path.join(TEX, t + ".png"), pth)
            made += 1
names += beds
for lang, path in LANG.items():
    text = open(path).read()
    add = [f"block.base.{n} = {en(n) if lang == 'en' else ru(n)}" for n in names if f"block.base.{n} =" not in text]
    if add:
        with open(path, "a") as f:
            f.write(("" if text.endswith("\n") else "\n") + "# Minecraft's building set (mc_set.rs)\n" + "\n".join(add) + "\n")
    print(lang, len(add), "keys")
print(made, "placeholder textures,", len(names), "blocks")

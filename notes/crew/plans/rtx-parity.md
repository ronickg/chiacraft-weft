# RTX parity (branch `claude/rtx-parity-1126`)

Ronald, 11-26: prove our plain world looks 1:1 with vanilla Minecraft (stage A), then reach feature parity
with NVIDIA's RTX Remix for Minecraft (stage B), then optimise (stage C). Runs on the 5090 in Windows.
Sheets: `~/Coding/chiacraft-archive/images/rtx-parity/<date>/`. Scripts: `~/Coding/chiacraft-archive/tester-tools/rtx-parity/`.

## Stage A: plain 1:1 with vanilla 1.21.1

Test switches (all off by default): `--mc-days`, `--mc-moon`, `/rule base:mc_leaf_colours on`, `--mc-121`
(1.21.1's terrain fog: cylinder distance, start at range less a tenth clamped 4..64, smoothstep; no rain mist).
Textures: a local-only pack of Minecraft's own textures (`tools/mcimport/vanilla_pack.py`, never committed).

Status and the gap table: filled in as the sheets land.

Controls in every stage A shot (both sides): clouds off, distant terrain off (`lod_distance 0`), no
shader pack, no RT, gamma 0.5, fov 70, 16 chunks, `/air 0 0`, decimal `/tp` (vanilla centres whole numbers).
Rain: `--mc-121` brings the sky and the rain in over vanilla's 5 s (the game keeps 90 s + 25 s, Ronald
11-06), so rain poses wait 20 s. The ice cave is also shot as the first pose of its own run (see below).

Found and fixed (11-26):
- Shaders off was hazy: rain veil, rain mist, froxel mist, 26.x fog without distant terrain (8e1275bac).
- Rain: vanilla's streaks in the plain look, the whole picture across each strip at vanilla's speed (491bfa1eb, f2ad170f0).
- Horizon band 9 levels bright: vanilla's fog colour is drawn toward the sky by the render distance (89b558b0b).
- Ice let sky light straight down (ice cave far too bright): package `light_opacity` (d87de5f4f).
- Leaves drew solid: `core:mc_leaves` on for the comparison (vanilla's fancy leaves).
- Grass wore our muted seasonal tint: `base:mc_leaf_colours` gives Minecraft's grass colour too (2566bc10a).
- Jungle trees (our cacao) and vines (our liana) wore our textures: the local pack paints them as the originals (97068226c).
- Vines, glow lichen, sculk veins: one package block per set of faces, flat as vanilla's (import by true
  properties, 40ac26dd2, 3e6a3b94f; `tester-tools/rtx-demo/multiface.py`).
- Package: smooth quartz (the nave's white checker tiles), smooth sandstones, sculk; vanilla's campfire (flames).
- Glass panes (plain and the 16 stained) imported as air, so the nave's windows were open holes letting daylight onto
  the wall behind: one package block per set of arms (`tester-tools/rtx-demo/panes.py`), in from a7.

Open:
- Ice cave light depends on load order (engine): first pose of a run matches vanilla (|diff| 7); after the
  storeroom pose some sections are lit 1.5-2x (a4 the left wall, a5 the floor). Every other pose repeats
  within 3.5 mean between runs. Not every time: a6 (same order) shot it at 9.
- Through the ice cave's opening the frozen lake shows more detail than vanilla's dark water.
- Still stand-ins: pointed dripstone, leaf litter, rails, ladders, candles, beds (air); fences and walls (full
  blocks); sculk sensors (stone). Added for a8 (`tester-tools/rtx-demo/extras.py`): cracked and chiseled
  deepslate and copper grates and bulbs (were stone), mushroom blocks, cobweb, moss carpet, iron bars (were air),
  dirt path (was coarse dirt).

## PC setup (5090, Windows 11)

Reach: `ssh -o HostKeyAlias=pc5090-windows -o UserKnownHostsFile=~/.ssh/known_hosts_pc5090win ronal@192.168.1.13`
(cmd shell; pipe a ps1 into `powershell -NoProfile -Command -` to avoid quoting). Ronald OK'd the setup 11-26.

| what | where | notes |
|---|---|---|
| VS 2022 Build Tools, C++ workload (MSVC, Windows SDK) | `E:\BuildTools` | `vs_BuildTools.exe --quiet --installPath E:\BuildTools --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended`; the installer and SDK keep a few GB on C: |
| rustup, stable MSVC toolchain | `E:\rust` (`RUSTUP_HOME=E:\rust\rustup`, `CARGO_HOME=E:\rust\cargo`, user env vars) | `E:\rust\cargo\bin\cargo.exe` |
| build env for `aws-lc-sys` | `AWS_LC_SYS_PREBUILT_NASM=1`, `CMAKE=E:\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe` | no NASM or CMake on PATH; without these the build halts with "Missing dependency: cmake" |
| LLVM (libclang for bindgen) | `E:\LLVM` (`LIBCLANG_PATH=E:\LLVM\bin`) | `winget install LLVM.LLVM --location E:\LLVM`; without it a bindgen crate halts with "Unable to find libclang" |
| downloads | `E:\tools\dl` | installers |
| Weft checkout and target dir | `E:\chiacraft` | from a git bundle of the branch (`deploy.sh`) |
| older run tree (laptop-built a4e7c307b) | `C:\chiacraft` | to retire once E: builds |
| git | `C:\Program Files\Git` | was already there |
| vanilla 1.21.1 | Prism instance `1.21.1` | no mods; `desk/van_setup.ps1` sets options.txt (clouds off, fov 70, render 16, gamma 0.5, 1920x1080) |
| stage A data | `E:\stageA` | `demo_world` (the RTX demo world copy), `packages\mc`, `mcvanilla` pack |
| desktop runner | `C:\chiacraft-desk\desk.ps1` | runs a ps1 in Ronald's desktop session through a one-off scheduled task; games always quit cleanly, never taskkill |

One game at a time (11-26, shared with the Bliss parity session): a game takes `E:\gpu.game.lock` (the
session's name and the time), waits while another session holds it, and deletes it when the game quits
(`tester-tools/rtx-parity/gpulock.sh`, used by `weft_run.sh` and `van_run.sh`). `E:\gpu.lock` is the
GPU-compute lock: while Ronald's Pixel Art Renderer holds it ("pixel-rf", CUDA) screenshot runs share the
GPU, but no benches or frame times; it is never taken or deleted by us. Builds may overlap at low priority.

Not done here: no account, firewall or security changes; the Remix consent box is Ronald's alone.

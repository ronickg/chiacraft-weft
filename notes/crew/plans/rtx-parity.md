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
Rain poses wait 120 s: our sky gathers over `GLOOM_SECS` (90) and the rain comes over `FALLS_SECS` (25)
once it is half there (vanilla: 5 s); a 40 s wait in a fresh world shot rain at 0.01.

Found and fixed (11-26):
- Shaders off was hazy: rain veil, rain mist, froxel mist, 26.x fog without distant terrain (8e1275bac).
- Rain: vanilla's streaks in the plain look, the whole picture across each strip at vanilla's speed (491bfa1eb, f2ad170f0).
- Ice let sky light straight down (ice cave far too bright): package `light_opacity` (d87de5f4f).
- Leaves drew solid: `core:mc_leaves` on for the comparison (vanilla's fancy leaves).
- Jungle trees (our cacao) and vines (our liana) wore our textures: the local pack paints them as the originals (97068226c).
- Campfire: vanilla's model in the package (flames).

Open: sky and horizon about +7..10 luma; grass and leaves a little greener and brighter (lod0_cherry);
nave checker tiles (stand-in); vines hang as crossed planes, not flat on walls; ice cave interior lit in a4
(light settling? i1); the far ice-cave ground green where vanilla's is snow.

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

One game at a time (11-26, shared with the Bliss parity session): before a launch take `E:\gpu.lock`
(the session's name and the time), wait while another session holds it, delete it when the game quits
(`tester-tools/rtx-parity/gpulock.sh`, used by `weft_run.sh` and `van_run.sh`). Builds may overlap at low priority.

Not done here: no account, firewall or security changes; the Remix consent box is Ronald's alone.

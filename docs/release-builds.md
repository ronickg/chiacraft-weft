# Release builds

`.github/workflows/chiacraft-build.yml` builds chiacraft for Windows, Linux and macOS on GitHub's
runners and packs each into one archive a player unpacks and runs. It is ours, beside upstream
Weft's `release.yml` (which builds plain Weft on `v*` tags), so syncing with upstream never
touches it.

## Starting a build

- **By hand:** GitHub > Actions > "chiacraft build" > Run workflow. Pick the branch to run from,
  and optionally:
  - `ref`: another branch, tag or commit to build (it has to contain `tools/release/`);
  - `platforms`: any of `windows-x64 linux-x64 macos-arm64 macos-x64`, space-separated. The
    default leaves out Intel Macs.

  From a terminal: `gh workflow run chiacraft-build.yml --ref dev` (add `-f platforms=linux-x64`
  for one). The archives are the run's artifacts, kept 90 days, each uploaded as the file itself
  (`chiacraft-<label>-<platform>.zip` / `.tar.gz`, not a zip around it); download them from the
  run's page or with `gh run download <run id>`. The platform-named copies beside them (kept a
  day) are for the signing and release jobs.
- **On a tag** `chiacraft-v<version>` (e.g. `chiacraft-v0.1.0`): all four platforms, then a
  GitHub **pre-release** named after the tag with every archive attached. Nothing is published
  unless every build passed. Plain `v*` tags start upstream's `release.yml` instead, which fails
  on our version numbers.

A manual run shows up in the Actions tab only once the workflow file is on the default branch
(`main`). From then on it can run from any branch that has it.

**Cost.** The repository is private, so runs use the account's Actions minutes, and Mac minutes
count 10 times, Windows twice. A build with the `dist` profile takes several times as long as
`release` (the first run, with `release`: Linux 20, Windows 41, macOS arm64 5 minutes), so one
run with both Macs can use several hundred of the included minutes. Build only the platforms
you need (`-f platforms=...`); the cargo cache makes later runs of the same branch faster.

## What comes out

`chiacraft-<label>-<platform>.tar.gz` (`.zip` on Windows), where `<label>` is the tag's version,
or `<branch>-<commit>`. On macOS players get `chiacraft-<label>-<platform>.dmg` instead: open it
and drag `Chiacraft.app` onto Applications (`tools/release/macos-app.sh`; the folder below sits
inside the bundle, code in `Contents/MacOS`, the rest in `Contents/Resources` with links back, so
the game finds its files beside its executable as before; the `.tar.gz` is kept a day for the
signing job). Inside, one folder `chiacraft/`:

| file | what |
|---|---|
| `weft` / `Chiacraft.exe` | the game (on Windows renamed Chiacraft.exe; the engine finds its files beside it whatever it is called) |
| `assets/core/` | the engine's assets (shaders, textures, fonts, sounds, languages) |
| `run/mods/<mod>/` (macOS: `run/mods/<mod>.zip`) | our mods, each with its library and assets (Windows and Linux get folders, so the first start unpacks nothing; macOS keeps zips for its signing, below): base (which carries the chiacraft shader pack and writes it to `shaderpacks/chiacraft/` on the first start), animals, portals, packages. The test kit and testmod are left out (`dist = false`). |
| `libMoltenVK.dylib`, `MoltenVK-LICENSE` | macOS only: Vulkan on Metal, so players need no Vulkan SDK |
| `README.txt`, `BUILD.txt`, `LICENSE` | how to run it, which commit (and on macOS, whether it is signed) |

The game itself makes this folder (`weft dist <dir>`); `tools/release/package.sh` runs that, checks
the result and archives it. The same script runs anywhere the game builds:

```
CARGO_PROFILE_DIST_DEBUG=0 CARGO_PROFILE_DIST_STRIP=debuginfo cargo build --profile dist
tools/release/package.sh linux-x64      # dist/chiacraft-<commit>-linux-x64.tar.gz
```

**The `dist` profile.** Players get the `dist` profile from `Cargo.toml`: `release` plus thin
LTO and one codegen unit. On the PC it made far tiles' heights 17 % faster and meshing 10 %
faster, and the far fill went from 5.2 to 4.4 s. Frames stayed the same, since they are
GPU-bound (`reports/Perf review.md`, row 11). It builds about 6 times slower (0:54 to 5:39 on
the PC), so the crew keeps `release` for its own runs. Its output goes to `target/dist`, and
`package.sh` packs from there; `PROFILE=release tools/release/package.sh …` packs a crew build.
The build job's timeout is 300 minutes, because a cold Windows build took 41 minutes even with
`release`.

**No debug info.** The workflow builds with those two settings, so the archives carry no debug
info. Our own `cargo build --release` keeps line tables (`debug = "line-tables-only"` in
`Cargo.toml`), so the crew's backtraces name file and line. Only the workflow drops them. The
first run without stripping (11-05) gave Linux 129 MB, Windows 43 MB and macOS 48 MB. Most of
the Linux size was debug info inside the `.so` files, about 80 MB of it in the packages mod.
Windows keeps its debug info in `.pdb` files, which the game folder never contained, and macOS
leaves it in the object files. Those two only lose a small debug map. `strip = "debuginfo"`
keeps the symbol names, so a player's crash backtrace still names the functions, without line
numbers.

What each runner needs to build: Linux `libasound2-dev pkg-config` (ALSA for sound); Windows
NASM (for the wallet's TLS library, aws-lc-sys) and MSVC, which the runner has; macOS nothing
beyond Xcode's tools, with MoltenVK downloaded at a pinned version and checksum.

What players need: a GPU with Vulkan. Linux also wants the Vulkan loader and the GPU's driver,
ALSA, and X11 or Wayland with libxkbcommon. The archives run on Ubuntu 22.04's glibc or newer,
Windows 10 or newer (x64), macOS 12 or newer.

Saves, settings and logs go to the player's own folders (`%APPDATA%\Weft`,
`~/.local/share/weft`, `~/Library/Application Support/Weft`), not into the unpacked folder.

## Windows from a Mac, without GitHub

`tools/release/cross-windows.sh [label]` builds the Windows x64 archive on a Mac (or on Linux).
It costs no Actions minutes. It uses Rust's GNU target, `x86_64-pc-windows-gnu`, with
mingw-w64, so it needs neither Microsoft's SDK nor accepting Microsoft's licence:

```
rustup target add x86_64-pc-windows-gnu
brew install mingw-w64 nasm
tools/release/cross-windows.sh          # dist/chiacraft-<commit>-windows-x64.zip
```

It builds as CI does (`--profile dist`, no debug info), niced with 4 jobs, then runs
`package.sh` with `TARGET=x86_64-pc-windows-gnu`. A Windows `weft.exe` can't run on the Mac, so
it can't make its own folder with `weft dist`. `package.sh` then calls `tools/release/cross-pack.py`
instead, which makes the same folder: the executable, `assets/core`, and each mod zipped with
its `.dll` at the top and its `assets/`. The script also gives bindgen (run by aws-lc-sys)
mingw's C headers. Without them the build stops with `'stdlib.h' file not found`. On the Mac
(11-05), the first build of dev took 4.5 minutes and gave a 43 MB zip.

How it differs from CI's MSVC build:
- `weft.exe` and the mods import only Windows' own DLLs and the Universal C Runtime, which
  Windows 10 and newer have. They need no mingw DLLs (`x86_64-w64-mingw32-objdump -p weft.exe`).
- A mod that players build themselves with MSVC should still load, because mods talk to the
  game over the C ABI (`crates/abi`). Nobody has tried one yet.
- Crash backtraces may name fewer functions than MSVC's: the GNU build reads its own symbols,
  not a `.pdb`. Nobody has checked this yet.

## macOS: unsigned, and signing

Without signing secrets the macOS archives are unsigned. macOS stops them the first time, and
the player either runs `xattr -dr com.apple.quarantine chiacraft` or tries once and then clicks
"Open Anyway" in System Settings > Privacy & Security (macOS 15 dropped the Control-click > Open
way round). `README.txt` in the archive says so.

With the secrets below, a `sign-macos` job runs after the builds, on a Mac runner, for each Mac
archive:

1. imports the certificate into a keychain of its own (deleted at the end);
2. `tools/release/macos-sign.sh`: signs every Mach-O file with the hardened runtime and a
   timestamp, which includes MoltenVK and each mod's library inside `run/mods/*.zip` (Apple's
   notary looks into nested archives). The game gets `tools/release/macos/entitlements.plist`:
   library validation off (players' mods are other people's native libraries), and JIT memory
   for wasmtime (the sandboxed mods);
3. `tools/release/macos-app.sh` with `SIGN_IDENTITY`: makes `Chiacraft.app` of the signed folder,
   signs the bundle and the `.dmg`, sends the `.dmg` to Apple's notary, waits for "Accepted"
   and staples the ticket to it;
4. uploads the signed `.dmg` under its own file name (the download on the run's page; the
   unsigned one is then not uploaded there at all) and as `<platform>-signed`, which replaces the
   unsigned one in a tag's release.

Without the secrets the `.app` is signed ad hoc (Apple silicon starts nothing unsigned), and
macOS asks once before the first start.

The ticket is stapled to the `.dmg`, so a player's Mac needs no online check on the first start.

Without secrets the job doesn't start at all, so no Mac runner is spent on it.

### The secrets Ronald adds

GitHub > the repository > Settings > Secrets and variables > Actions > New repository secret, or
with `gh secret set <NAME> -R ronickg/chiacraft-weft`, which asks for the value without echoing
it. No one else handles these.

| secret | what | needed for |
|---|---|---|
| `MACOS_CERT_P12` | the Developer ID Application certificate with its private key, exported as `.p12`, base64 | signing |
| `MACOS_CERT_PASSWORD` | the password chosen when exporting the `.p12` | signing |
| `APPLE_TEAM_ID` | the 10-character team ID (developer.apple.com > Account > Membership details) | picks the certificate; Apple ID notarizing |
| `APPLE_API_KEY_P8` | the text of the App Store Connect API key file `AuthKey_<id>.p8` | notarizing (way A, recommended) |
| `APPLE_API_KEY_ID` | that key's ID | way A |
| `APPLE_API_ISSUER_ID` | the issuer ID shown above the keys list | way A |
| `APPLE_ID` | the Apple ID's email | notarizing (way B) |
| `APPLE_APP_PASSWORD` | an app-specific password for that Apple ID | way B |

Only the first two: signed but not notarized (Gatekeeper still warns on other Macs). Add way A or
way B for builds that open cleanly. With both, way A is used.

### Getting the certificate (once)

1. See whether one exists: `security find-identity -v -p codesigning | grep "Developer ID Application"`.
   (The "Apple Development" certificate that `tools/macos-sign-run.sh` uses for local runs is a
   different one and can't be notarized.)
2. If none: Xcode > Settings > Accounts > the team > Manage Certificates > + > "Developer ID
   Application". Only the account holder can make one.
3. Keychain Access > login > My Certificates > right-click "Developer ID Application: … (TEAMID)"
   (with its key under it) > Export > `.p12`, with a new password.
4. Into the secret, then delete the file:

   ```
   base64 -i DeveloperID.p12 | gh secret set MACOS_CERT_P12 -R ronickg/chiacraft-weft
   gh secret set MACOS_CERT_PASSWORD -R ronickg/chiacraft-weft
   gh secret set APPLE_TEAM_ID -R ronickg/chiacraft-weft
   rm DeveloperID.p12
   ```

### The notary key (way A, once)

App Store Connect > Users and Access > Integrations > App Store Connect API > Team Keys > +, role
"Developer". Download `AuthKey_<id>.p8` (it can be downloaded only once), then:

```
gh secret set APPLE_API_KEY_P8 -R ronickg/chiacraft-weft < AuthKey_XXXXXXXXXX.p8
gh secret set APPLE_API_KEY_ID -R ronickg/chiacraft-weft
gh secret set APPLE_API_ISSUER_ID -R ronickg/chiacraft-weft
```

Way B instead: account.apple.com > Sign-In and Security > App-Specific Passwords, then set
`APPLE_ID` and `APPLE_APP_PASSWORD`.

Signing on his own Mac works with the same script, with the certificate in the login keychain:
`SIGN_IDENTITY="Developer ID Application: …" NOTARY_PROFILE=<profile> tools/release/macos-sign.sh in.tar.gz out.tar.gz`,
after `xcrun notarytool store-credentials <profile>` once.

## Android: the signed APK

`android-arm64` (in the default platforms and on every tag) builds one APK for 64-bit ARM phones
in a job of its own on Linux with upstream Weft's `.github/android/build.py` (the Android crate is
upstream's since the 11-22 sync; our old `tools/release/android.sh` no longer matches it). The run
puts Chiacraft's name and package id (`net.chiacraft.game`) on its copy of upstream's manifest.
It comes out as `chiacraft-<label>-android-arm64.apk` and installs with `adb install -r` or by
opening it on the phone (allow installs from that source). Its version code comes from the
version in `Cargo.toml`.

**Signing.** With the secrets `ANDROID_KEYSTORE` (the keystore, base64) and
`ANDROID_KEYSTORE_PASSWORD`, the APK is signed with the release key (alias `chiacraft`, its only
key). Without them it is debug-signed, and the run's summary says so. Android only
takes an update signed with the same key as the installed app, so a debug-signed APK and a
release-signed one can't replace each other without an uninstall.

Ronald makes the key once and sets both secrets with `~/.chiacraft-signing/set-android-secrets.sh`
(keytool, a random password kept beside the keystore in that folder, then `gh secret set`).
**Back up `android-release.keystore` and `android-release.password`**: without them no later
build can update the game on players' phones.

## Windows: signing (not set up)

The Windows zip is unsigned, so SmartScreen says "Windows protected your PC" until the player
clicks "More info" > "Run anyway". The ways to sign, if it's ever wanted:

- **Azure Trusted Signing** (Microsoft's, about $10 a month): no hardware key, signs from
  GitHub Actions with `azure/trusted-signing-action`. Needs an identity check of the person or
  company; open to individuals in some countries only.
- **An OV or EV code signing certificate** from a CA (a few hundred dollars a year). Since 2023
  their keys must live on a hardware token or a cloud HSM, so CI signs through the CA's cloud
  service (e.g. DigiCert KeyLocker, SSL.com eSigner).
- **SignPath Foundation**: free for open-source projects, which this isn't yet.

Any of them signs `weft.exe` (and the mods' `.dll`s, like the macOS job) with `signtool` and a
timestamp. SmartScreen's warning fades as a signed program gains reputation; EV certificates no
longer skip that.

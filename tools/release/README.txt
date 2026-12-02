chiacraft
=========

A block game on the Weft engine. Needs a GPU with Vulkan (on a Mac it comes with the game).
BUILD.txt says which commit this is.

Windows (x64)
  Unpack the zip anywhere and run chiacraft\Chiacraft.exe. Windows SmartScreen may say it doesn't
  know the app, as it is not signed: "More info", then "Run anyway".

Linux (x64)
  tar xf chiacraft-*-linux-x64.tar.gz, then run chiacraft/weft.
  Needs your GPU's Vulkan driver (Mesa, or NVIDIA's own), the Vulkan loader (libvulkan1 /
  vulkan-icd-loader), ALSA (libasound2) and X11 or Wayland with libxkbcommon.

macOS (Apple silicon: macos-arm64; Intel: macos-x64), macOS 12 or newer
  Open chiacraft-*-macos-*.dmg and drag Chiacraft onto Applications, then open Chiacraft.
  A build that isn't notarized is stopped by macOS the first time: right-click Chiacraft > Open,
  or try to open it once, then System Settings > Privacy & Security > "Open Anyway".
  A signed and notarized build opens without this.

Where the game keeps your worlds, settings and logs
  Windows: %APPDATA%\Weft   Linux: ~/.local/share/weft   macOS: ~/Library/Application Support/Weft

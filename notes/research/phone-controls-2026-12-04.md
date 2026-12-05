# Phone touch controls: what well-liked games do (2026-12-04)

For the touch-control redesign: round joystick (ring + knob), round translucent icon buttons with a
pressed state, sized in dp. Our phones held sideways:

| Phone | Pixels (landscape) | Density | Size in dp (landscape) | 1 dp |
|---|---|---|---|---|
| Pixel 10 | 2424 x 1080, ~420 dpi | 2.625 | ~923 x 411 dp | 0.16 mm |
| Infinix X6725 | 1600 x 720, ~270 dpi | probably 2.0 (xhdpi): **check `DisplayMetrics.density`** | ~800 x 360 dp at 2.0 | 0.16 mm |

Short side is only 360-411 dp, so a 120 dp joystick takes a third of the height on the Infinix.
1 dp is about 0.16 mm on both, so a size in dp is roughly the same size under the thumb.

Evidence strength: **[official]** = the maker's docs or source code; **[wiki]** = community wiki;
**[guide]** = third-party article; **[players]** = Reddit, forums, bug reports (weakest).
"Not found" means I searched and found no number. I did not guess one.

## 1. General guidance

- **Android: 48 x 48 dp minimum touch target**, "Larger is even better" [official]
  ([Android accessibility](https://developer.android.com/guide/topics/ui/accessibility/apps)).
  48 dp is about 7.6 mm.
- **Apple HIG: iOS default control size 44 x 44 pt, minimum 28 x 28 pt** [official]
  ([HIG Accessibility, Mobility table](https://developer.apple.com/design/human-interface-guidelines/accessibility)).
- **Epic's mobile design guide (UEFN)** [official]
  ([Designing for mobile in Fortnite](https://dev.epicgames.com/documentation/fortnite/designing-for-mobile-in-fortnite)):
  - minimum 44 x 44 pt
  - "No more than 5-6 active controls should be visible at once"; the HUD should grow and shrink with the situation
  - primary actions go in "the bottom corners of the screen" (the thumb zone)
  - "Joysticks, when used, are dynamic: they appear where the thumb lands, not in a fixed corner"
- **Hoober, how people hold phones** [research, 2013, n=1,333 observations]
  ([UXmatters](https://www.uxmatters.com/mt/archives/2013/02/how-do-users-really-hold-mobile-devices.php)):
  - grips: one hand 49%, cradled 36%, two hands 15%
  - two-handed use was 90% portrait. Landscape two-thumb play is not what this study measured.
- **Hoober, touch accuracy** [research]
  ([UXmatters 2017, part 3](https://www.uxmatters.com/mt/archives/2017/07/design-for-fingers-touch-and-people-part-3.php)):
  - "Accuracy varies from 7 mm at the center of the screen to 12 mm at the corners"
  - touches are "faster, more confident, and more accurate" toward the centre
  - advice: design "about 20% larger than you otherwise would"
  - 12 mm is about 75 dp, which matters because our buttons sit in the corners
- **Dead zones** [article] ([Game Developer, "Doing thumbstick dead zones right"](https://www.gamedeveloper.com/disciplines/doing-thumbstick-dead-zones-right)):
  - use a *scaled radial* dead zone, so output ramps from 0 at the dead-zone edge and nothing snaps to the axes
  - typical sizes are "often somewhere between 0.1 to 0.2"; the article's examples use 0.25
  - this is for physical sticks; a touch stick has no drift, so it can be smaller (Roblox below)
- **Touch-control patterns** [guide] ([Cursa](https://cursa.app/en/page/touch-controls-for-mobile-games-input-patterns-and-feedback)):
  - a floating base is "more ergonomic, less UI clutter"; a fixed base is more predictable
  - show the pressed state on touch-down
  - make hit boxes bigger than the artwork
  - use haptics sparingly, for example one tick as the stick leaves the dead zone, never every frame
  - gives no numbers
- **Android haptics** [official] ([Haptics principles](https://developer.android.com/develop/ui/views/haptics/haptics-principles)):
  - "less is more"; given buzzy haptics or none for touch feedback, "choose no haptics"
  - use `HapticFeedbackConstants` rather than `createOneShot`
  - a key click should last "10 to 20 milliseconds"
  - frequent events get very subtle effects
  - this matters on cheap phones like the Infinix, whose motors ring and buzz

## 2. Minecraft Bedrock / Pocket Edition

Control modes [wiki] ([Controls](https://minecraft.wiki/w/Controls), [Settings: Touch](https://minecraft.wiki/w/Settings)):

| Mode | Default? | Moving | Breaking and placing |
|---|---|---|---|
| Joystick & tap to interact | Yes | Joystick | Tap and hold on the block itself |
| D-Pad & tap to interact | No | D-pad arrows | Same as above. The **Split controls** option adds a crosshair: aim it, then tap anywhere outside the HUD to place or use. |
| Joystick & aim crosshair | No | Joystick | Aim the crosshair, then use the **Attack** and **Interact** buttons (shown when "Show action buttons" is on, its default) |

**Joystick**
- Visibility setting: "Always visible" (default), always hidden, or visible only while in use [wiki].
- I found no official fixed-or-floating setting. One player comment mentions a "static joystick" option [players]
  ([feedback](https://feedback.minecraft.net/hc/en-us/community/posts/4681918652045)).
- Size, dead zone and opacity defaults: not found.

**Sprint**
- "Easy sprint" (default Off): "sprint when the joystick is fully pressed". It removes the Sprint button. Not available with the D-pad.
- D-pad: double-tap Forward to sprint.
- Sprint is a top request on Mojang's feedback board, as a toggle or "always sprint" [players].

**Other buttons and settings**
- Sneak: tap once to toggle (default) or hold.
- Auto jump: On by default on mobile.
- Top-row button size: Small (default), Medium or Big.
- "Left-handed inventory access" mirrors the touch controls and HUD.
- Pick block and Perspective buttons can be turned on.
- Menu buttons (pause, chat, emote) "always appear at the top of the screen".
- The inventory opens from the "…" slot at the end of the hotbar.
- All sources: [wiki] ([Settings](https://minecraft.wiki/w/Settings), [Controls](https://minecraft.wiki/w/Controls)).

**Layout editor**
- Settings > Touch > **Customize** moves, resizes and sets the opacity of each button and the joystick.
- Only works while you are in a world.
- "Reset to default" restores everything [wiki].
- Whole-HUD opacity is a separate Video setting [wiki].

**Break, place, attack**
- Tap = place or use. Hold = break, with a progress circle at the finger whose fill depends on the tool [wiki].
- "Delayed block breaking (Creative only)" defaults to On, to "help prevent accidental block breaking" [wiki].
  Players put that delay at about **800 ms** and asked for a way to turn it off [players]
  ([feedback](https://feedback.minecraft.net/hc/en-us/community/posts/8961156524173)).
- An old bug made action buttons need about 1 s of holding before they registered; fixed in 1.19.50 [players]
  ([MCPE-158143](https://bugs.mojang.com/browse/MCPE-158143)).
- In crosshair mode, holding Attack or Interact turns it into a small look-stick, so you can aim while breaking [players]
  ([feedback](https://feedback.minecraft.net/hc/en-us/community/posts/4681918652045)).
- "Outline selection" (default On) draws a coloured border on the targeted block in crosshair mode [wiki].
- **No official survival hold-to-break delay found.**

**Haptics**
- "Vibrate when breaking blocks" (default On) and "Vibrate when splitting items" (default On) [wiki].
- No vibration on ordinary button presses is listed.

**History** [wiki]
- 1.18.30 to 1.19.30: added jump, sneak, sprint, attack and mount buttons for the aim modes.
- 1.21.30: added diagonal back-strafe buttons to the D-pad.
- 1.21.50 and 1.21.70: added the Pick block and Perspective buttons.
- 2025 D-pad redesign:
  - you can slide between arrows without lifting the finger
  - the swim and jump buttons are lined up
  - players complained it sits too far in from the screen edge and blocks the view
    [players] ([MCPE-179704](https://bugs-legacy.mojang.com/browse/MCPE-179704))
- Lesson from the redesign: keep controls hugging the screen edges, and keep a "classic" option.

## 3. Roblox mobile (numbers read from the PlayerModule source)

Source [official code]: Roblox's PlayerModule, as mirrored in the client tracker
([DynamicThumbstick.lua](https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/roblox/scripts/PlayerScripts/StarterPlayerScripts/PlayerModule.module/ControlModule/DynamicThumbstick.lua),
[TouchThumbstick.lua](https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/roblox/scripts/PlayerScripts/StarterPlayerScripts/PlayerModule.module/ControlModule/TouchThumbstick.lua),
[TouchJump.lua](https://github.com/MaximumADHD/Roblox-Client-Tracker/blob/roblox/scripts/PlayerScripts/StarterPlayerScripts/PlayerModule.module/ControlModule/TouchJump.lua)).

Roblox UI units are device-independent points. The "small screen" branch below (short side 500 or less)
is the one phones take, since our phones are 360-411 dp on the short side.

Movement modes [official]: Thumbstick, DPad, Thumbpad, ClickToMove, DynamicThumbstick
([DevTouchMovementMode](https://create.roblox.com/docs/reference/engine/enums/DevTouchMovementMode)).

**Dynamic thumbstick: floating, and the one players commonly see**
- **Where it appears:** wherever the thumb lands inside a capture zone that covers the left 40% of the width and the bottom 2/3 of the height in landscape.
- **Resting look:** a ghost ring sits at a default spot until you touch. On a phone the ring is 74 pt and the knob 36 pt (45 x 0.8). Both are about doubled on big screens.
- **Dead zone:** 2 pt.
- **Full speed:** reached at just **20 pt** from where the touch started. That is very short travel, and speed is linear up to it.
- **Drawing:**
  - a trail of 7 small dots joins the base to the knob, fading in from 11% to 75% opacity
  - the knob is drawn at 80% opacity
  - a dark backdrop fades in to 35% alpha in 0.3 s while touched, then fades out on release
- **Classic thumbstick (fixed):**
  - 70 pt ring on a phone, knob half that
  - dead zone 0.05 of the radius, with output rescaled after it (scaled radial)
  - follow mode: dragging past the rim pulls the base along
- **Jump button:**
  - **70 pt** on a phone (120 pt on big screens)
  - sits bottom-right: it spans 25-95 pt in from the right edge and 20-90 pt up from the bottom, so its centre is about 60 pt from both
  - has its own image for the pressed state; no animation
  - with the newer "ability" layout: 72 pt, with a 64 pt inset
- **Sprint:** none built in; the stick is analog.
- **Haptics:** none in these scripts.
- **Editing the layout:** developers can only do it by forking the module [players]
  ([DevForum](https://devforum.roblox.com/t/is-there-a-way-to-make-the-mobile-jump-button-bigger-for-players-and-if-so-how/3384295)).

## 4. Genshin Impact

- **Layout:** joystick bottom-left; on the right, Normal Attack, Elemental Skill, Elemental Burst, Jump and Sprint;
  menus along the top [guide] ([TouchTapPlay](https://www.touchtapplay.com/genshin-impact-mobile-controls-and-settings/), 6 years old).
- **Walk or run:** by default it switches "depending on your finger's position", meaning how far the stick is pushed.
  An optional toggle button sits lower right [guide]
  ([GameWith](https://gamewith.net/genshin-impact/article/show/40478), [Twinfinite](https://twinfinite.net/guides/genshin-impact-sprint-run-faster/)).
- **Sprint:** a separate button that uses stamina.
- **Layout editing:** the old guide says buttons cannot be moved [guide]. I could not confirm whether a newer version added this.
- **Sizes, opacity, haptics:** not found.

## 5. Fortnite mobile

- **Joystick:** left side; double-tap it for auto-run [guide]
  ([Digital Trends, 2022](https://www.digitaltrends.com/gaming/fortnite-mobile-beginners-guide/)).
  The VideoGamer guide recommends "Toggle Sprint" [guide]. Epic's own guide says joysticks should be dynamic [official].
- **Firing and building:** tap the right side to fire, or an Auto-Fire preset fires when the crosshair is on a target.
  In build mode, tapping the right side builds where the character faces [guide].
- **HUD Layout Tool:**
  - move and resize every button, and add or remove buttons
  - resizing a button changes its touch area; a separate display scale changes the icon inside it
    [guide] ([Dexerto](https://www.dexerto.com/fortnite/how-to-use-new-customizable-hud-feature-on-fortnite-battle-royale-mobile-85659/),
    [Game Accessibility patterns](https://accessible.games/accessible-player-experiences/access-patterns/personal-interface/))
  - creators can reposition and recolour the default controls (Jump, Shoot, Crouch, Sprint and others) [official]
    ([Customizable touchscreen controls](https://dev.epicgames.com/documentation/en-us/fortnite/developer-customizable-touchscreen-controls-in-fortnite))
- **Not found:** button sizes, an opacity slider, haptics.

## 6. Terraria mobile

- **Two sticks:** a left movement stick, and a right aim/use stick whose drag direction attacks, mines or places.
  A tap uses consumables; tap-and-hold uses the held item [wiki] ([Controls](https://terraria.wiki.gg/wiki/Controls)).
- **Grapple:** a small stick at the top-left of the aim stick.
- **Accidental actions:**
  - "Aim Mode" offers Always Aim & Use / By Item Type / For All Items / Always Aim Only [wiki] ([Settings](https://terraria.wiki.gg/wiki/Settings)).
    "Aim Only" lets you point without using.
  - a Magnifier and a Tile Grid show precisely where a tile will go
  - Placement Preview shows furniture before it is placed
- **Toggles:** Smart Cursor (a toggle button bottom-right) and Auto Select (hold or toggle).
- **Pausing:** the Inventory and Pause buttons pause single-player.
- **Layout:** a Touch Controls layout editor, plus **4 renameable control profiles** [wiki].
- **Sizes and opacity:** you can resize buttons (an App Store review says so) [players]. No numbers found.

## 7. What we take

Sizes below are for the Pixel; check every one on the Infinix's 360 dp height.

- **Joystick: floating inside a zone, with a resting ghost.**
  - The capture zone is the left 40% of the width and bottom 2/3 of the height, minus the hotbar (Roblox; Epic's "dynamic").
  - At rest, show the ring at its default spot so new players know where to touch.
  - On touch-down the base moves under the thumb.
  - Dragging past 1.2x the ring radius pulls the base along (Roblox follow-stick), so the thumb never "falls off".
- **Joystick size:**
  - ring **110 dp** (about 17.5 mm; Roblox 74 pt felt small at our heights), knob **48 dp**
  - knob travel up to the ring radius (55 dp)
  - **full speed at 70% of travel**: Roblox reaches it at 20 pt, and long travel tires the thumb
  - scale both with the "control size" setting
- **Dead zone:** scaled radial, **8% of travel (~4-5 dp)**. Roblox uses 2-5%; physical sticks use 10-20%.
- **Sprint:**
  - Easy-sprint rule as in Minecraft: knob held **at 95% or more of travel, within about ±35° of forward, for 150 ms**
  - while sprinting, the ring rim lights up; release or pull back in to stop
  - offer a Sprint toggle button as the setting's alternative (the top player request on Mojang's board)
- **Jump:** **72 dp** round button, centre about **64 dp from the right edge and 80 dp from the bottom**, so it rests under the thumb
  (Roblox 70 pt; Hoober's 12 mm corner accuracy is about 75 dp).
  Hit area +8 dp beyond the art on every side.
- **Other buttons on the right:**
  - sneak (tap to toggle, like Minecraft's default), place/use and attack in an arc around jump, each **56 dp** with a 64 dp hit area
  - at most 5-6 visible at once (Epic); show swim, fly-down and dismount only when they apply
- **Top row:** pause (top-right), chat (left of pause), perspective (optional): icons **44 dp** with a **48 dp** hit area (Android minimum).
  Inventory is the "…" slot at the right end of the hotbar (Minecraft).
  Left-handed setting mirrors everything.
- **Opacity:**
  - idle: ring 35%, knob and buttons 50%
  - pressed: 85%, plus the fill lightens and the button scales to 0.92 on touch-down (pressed state on down, not on release)
  - the joystick ghost dims to 25% after 3 s without input
  - Roblox reference: knob 80%, backdrop 35%
- **Haptics (setting, default On):**
  - `HapticFeedbackConstants.VIRTUAL_KEY` on button down
  - one light tick when a block breaks and when sprint starts (Minecraft vibrates on breaking)
  - nothing on joystick moves or while holding; skip one-shot vibrations, the Infinix motor buzzes
- **Break and place** (keep our crosshair-at-centre model, Minecraft's "split controls"):
  - Tap on the view = use, place, or attack a creature at the crosshair. Accept it only if the finger lifts **within 250 ms and moved under 8 dp**. Anything larger is a camera drag and never places.
  - **Hold still for 300 ms = break.** Draw a fill ring under the finger and a crack on the targeted block.
  - If the finger moves more than 8 dp, the hold becomes aiming while breaking continues (Minecraft's "action button becomes a look-stick").
  - Creative: add a "delayed block breaking" setting, default On, at about **500 ms** (Minecraft's ~800 ms annoys players, so give the toggle).
  - Always draw the block outline (Minecraft "Outline selection").
  - Later: optional Attack and Use buttons (Minecraft "aim crosshair" mode, Terraria "Aim Only") for players who misplace blocks.
- **Layout editor:**
  - move, resize (75-150%) and set opacity per control, from inside a world
  - "Reset to default", and 2-4 saved profiles (Terraria)
  - keep controls hugging the screen edges, the lesson from Minecraft's 2025 D-pad complaints

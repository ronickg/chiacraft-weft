# Travelling weather

## Watch a storm approach

Face a valley, coastline or open plain below the clouds. As a game master, run `/weather front` and stay in place. The command affects the whole dimension. It uses the direction your character faces when issued. Turning afterwards does not steer the storm.

At 20 ticks per second the storm moves eight blocks per second. Its centre starts 1,120 blocks ahead and reaches the starting position around 2 min 20 s. The cloud shelf and a gust arrive first. Rain follows, with lightning possible inside the core. Thunder follows simulated discharges and may be inaudible at long range. The trailing cloud bank outlasts the local rain.

After 4 min 40 s the dimension resumes its ordinary weather. Use `/weather default` to resume sooner. A preview ends on world reload. The commands `/weather clear`, `/weather rain` and `/weather thunder` still set uniform conditions. A preview replaces any active manual override.

## Rain by lantern light

For a close view, put a lantern beside a flat patch of grass or stone in the open at night. Use the base shader pack and run `/weather rain`. Let the sky darken and the rain build. Look toward the light from three to six blocks away, then walk past it with a torch. Watch where the drops end, how the wet highlights move and what happens under an overhang. Try `/weather clear` to see the trees keep dripping. Return to `/weather default` when finished.

The reference is [Kuwa’s rain clip](https://x.com/kuwamain/status/2131686326483464652), especially the close view at four seconds. This implementation uses Chiacraft’s own weather strips, block lighting and flame list. It needs no hardware ray tracing. Rebuild the engine and base mod together because the GPU column and scene layouts changed.

* One strip per rain column supplies the streaks and their splash timing. Only exposed full opaque blocks get splash crowns. Water uses the existing ripples. Overhangs and partial blocks still use column approximations, and drops do not simulate collisions along a slanted path.
* Height samples approximate local light. Wet raster surfaces use the held light and up to four nearby flames for highlights. A light level check reduces leakage through walls. There are no per-drop shadow rays.
* During a thunder front, look sideways across the advancing cloud shelf. The extra volume above the lower deck uses up to eight view samples where the ray can reach charged cells. After a shower, face away from a low sun for a bow or toward gaps in the deck for shafts of light. Spray, wet walls and leaf drips follow the observer and fade over time.
* Dawn mist leaves a local sheen or a frost tint on exposed surfaces according to the snow line. Coastal mist tolerates a stronger breeze and ice fog can linger into a cold morning. The snow model samples the cold fraction of each seasonal precipitation window in quarters. That affects the existing near layers and distant cover. Individual passing fronts do not write a persistent snowfall history per block.

## Lantern shadows and lens controls

Open **Shader settings** with the base pack enabled. These controls start off or on Auto. They do not require hardware ray tracing. Changing either lighting switch starts a background shader rebuild, so wait for that to finish before comparing frames.

| Group | Control | What to look for |
| --- | --- | --- |
| Shadows | Local light shadows | Stand a short wall between a lantern and a path. Move a held torch around the corner. Check the shadow and the wet highlight on the path. |
| Air | Lantern light in mist | Use rain at dusk or natural dawn mist. Place a lantern against a dark hillside. Walk sideways so a pillar passes between the light and the mist. |
| Lens | Focus distance | Enable depth of field. Set focus to four blocks, aim past a nearby branch and watch the lantern at that distance. Auto follows the centre of the screen. |
| Lens | Cinematic bokeh | With depth of field enabled, focus on the near lantern with more lights behind it. Watch the oval highlights against the edges of the branch. |

The settings are `base:lamp_shadows`, `base:lamp_mist`, `base:focus_distance` (zero for Auto) and `base:cinematic_bokeh`. The existing `base:fx_dof` controls the depth of field pass.

Local shadows use the loaded block grid, a held light and up to four nearby flame sources. The grid approximates partial blocks and foliage as whole cells and omits liquids. Creatures and moving structures do not cast these shadows. Existing light levels estimate each lamp's contribution, with some indirect fill retained. The radiance probe contribution is mixed separately. Path tracing retains its own lighting.

The mist effect uses two visibility samples per intersected light volume in front of terrain with the physical sky. It treats placed flames as warm lights. Sky-only pixels do not receive this pass. The lens samples the existing screen image and depth, so very thin objects and transparent surfaces can still have edge artifacts.

## Morning mist

Look across low ground in a damp biome near sunrise in calm weather. The local climate sets the available fog, with seasonal sunrise and wind affecting its duration. The shader pack adds low banks where the weather map has humid air and low terrain. The banks diminish on exposed slopes and burn off as the sun rises. Water is approximated using sea level and terrain height. There is no evaporation or fluid simulation.

## Implementation and limits

* Seasonal rain windows select eligible biomes. A curved, repeating band crosses them on the prevailing bearing captured at onset. Regular fronts are spaced 2,688 blocks apart. Terrain can be dry during a wet window. A short window can end before a band arrives.
* Multiplayer uses protocol 31. Use matching server and client builds. The server sends bearing and phase with weather changes and on join. Each side evaluates the field against elapsed dimension ticks. Changing the time of day can change seasonal eligibility without advancing the front.
* The pack samples a 32 by 32 grid at 64-block spacing. The map fades between 680 and 950 blocks from the viewer. It estimates terrain height and biome using loaded cubes and resident distant terrain metadata. Small valleys and narrow biome boundaries are approximate. Local rain uses the camera position and the fine biome mask.
* The terrain shader uses accumulated wind displacement for mist. Rain on leaves, ripples and surface gloss follow precipitation and lingering wetness independently of the cloud shelf.

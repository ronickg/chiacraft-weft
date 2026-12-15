//! Shared by the shipped pack and the offline shader checker. No client globals.

/// The pack's `options` line: the settings in the order `look.wgsl` reads them.
// Slots from 117 (Manager, 11-28, so two branches never take the same one): RTX parity 117-119 and 140-159, Bliss parity
// 120-139; New settings 169-175, Living fire 176-177, Path tracing 178-179, cloud cost 180-181, effects cost 182-184, post-pass cost 185-187, bloomy fog detail 188 (12-05), water style 189 (12-05), clear air 190 (12-08: the engine's `core:test_fog`). A `base:reserved_*` name holds a slot another branch fills on its merge (no such setting: it reads 0).
// Cinematic controls occupy 159 (bokeh), 173 (focus distance), 177 (local shadows) and 191 (lamp mist).
pub const OPTIONS: &str = "base:look_exposure, base:look_sun, base:look_sun_warmth, base:look_fill, base:look_fill_cool, \
base:look_contrast, base:look_saturation, base:look_shade, base:look_haze, base:look_fog, base:night_light, base:night_moon, \
base:look_canopy, base:look_shafts, core:view_distance, base:look_storybook, base:fx_night_sky, base:fx_shooting_stars, \
base:moon_size, base:fx_glow, base:fx_biome_air, base:fx_sparkle, base:look_curve, base:look_bloom, base:look_auto_exposure, base:look_sky_light, base:look_foliage_test, base:look_white, base:look_ao_test, base:look_sharpen, base:look_leaf_sun, base:look_leaf_holes, base:look_leaf_light, base:look_debug, base:look_sky_hue, base:look_exposure_abs, base:look_split_warm, base:look_evening_mist, base:look_bloom_add, base:look_cirrus_off, base:look_glare, base:look_ao_power, base:look_water_absorb, base:look_water_foam, base:look_water_mirror, base:look_twilight, base:look_water_body, base:look_low_air, base:look_haze_sun, base:look_sun_glow, base:look_evening_away, base:look_mist_tint, base:look_low_sun_keep, base:look_evening_shade, base:look_air_fade, base:look_glow_fill, base:look_mist_dawn_tint, base:look_mist_domes, base:look_horizon_lift, base:look_sun_disc, base:look_dawn_sky, base:look_bank_dense, base:look_bank_sun, base:look_bank_shade, base:look_shadow_reach, base:look_bank_fall, base:look_bank_edge, base:look_bank_top, base:look_mist_steps, base:look_sky_lobe, base:look_chain, base:look_sky_phys, base:look_fog_one, base:look_chain_night, base:look_weather, base:look_rain_dark, base:look_rain_mirror, base:look_cave_fog, base:look_remix_grade, base:look_pcss, base:look_contact_sun, base:look_ssao, base:look_remix_units, base:look_pt_glow, base:look_pt_lamp_hue, base:look_pt_glow_remix, base:look_pt_glow_sat, base:look_pt_metal_diffuse, base:look_pt_lamp_air, base:look_remix_sun, base:mat_normals, base:mat_specular, base:mat_pom, base:mat_pom_depth, base:mat_pt_maps, base:mat_sss, base:mat_pom_sharp, base:look_exposure_fixed, base:look_air_sky, base:look_cloud_l1, base:look_cloud_l0, base:look_cloud_l1_density, base:look_air_haze, base:look_fog_amt, base:look_fog_sky, base:look_atm_multi, base:look_atm_bg, base:look_ground_sky, base:look_cloud_fbm, base:look_atm_bliss, base:look_land_sun_at, base:look_pt_glow_level, base:look_pt_cache_frames, base:look_pt_bounces, base:look_remix_local_px, base:look_pt_glow_cell, base:look_pt_sky_seen, base:look_pt_firefly, base:look_remix_exposure, base:look_pt_lamp_remix, \
base:look_fog_px, base:look_cloud_cut, base:look_fog_cloud_span, base:mat_sky_bliss, base:look_cloud_clock, base:look_cloud_day, base:look_fog_still, base:look_sharpen_first, base:look_bliss_noise, base:mat_sun_bliss, base:look_cloud_small, base:mat_pom_deep, base:look_hejl_white, base:look_exposure_lift, base:look_hue_keep, base:look_sun_white, base:look_crown_test, base:mat_shadow_flat, base:mat_seam_uv, base:look_grass_reach, base:look_pt_glass_remix, base:look_pt_sky_dome, base:look_remix_meter, base:look_pt_open_traced, base:look_pt_rough_remix, base:look_remix_clouds, base:look_remix_fade, base:look_pt_amethyst_remix, base:look_remix_rain, base:look_pt_sss_remix, base:look_pt_emit_remix, base:look_remix_air, base:look_rt_alpha_exact, base:look_sun_cone, base:look_pt_lamp_hot, base:reserved_155, base:look_pt_lamp_sphere, base:look_pt_cutout_drawn, base:look_lod_cut, base:cinematic_bokeh, base:fx_fire, base:look_dark_rooms, base:look_dark_nights, base:look_rain_cloud_sun, base:look_rain_air_sun, base:look_cloud_shadow_map, base:look_frame_look_parts, base:look_pt_glow_dbg, base:look_glow_core, base:fog_strength, base:fx_motion_blur, base:fx_dof, base:dof_strength, base:focus_distance, base:look_land_moon, base:look_rain_cloud_multi, base:look_glow_flame, base:lamp_shadows, base:look_pt_cache_bounces, base:look_pt_cache_lamps, base:look_cloud_cover_map, base:look_fog_hoist, base:look_fog_cost, base:look_fog_skip, base:look_fog_cloud_ray, base:look_post_cost, base:look_bank_skip, base:look_finish_hoist, base:bloomy_fog_res, base:look_water_style, core:test_fog, base:lamp_mist";

/// The settings of `OPTIONS` baked into the world shader (`bake` in `pack.cfg`, the engine's
/// `packs::bake_slots`): composed with their values as constants (`BAKE_OPT_<slot>` in
/// `look.wgsl`'s `bliss_chain` and `sky_phys_on`), so the code the switches leave out is not in the
/// world's pipelines; changed in a game, the world shader compiles again behind. As uniforms they
/// kept the stack before the chain and the hand-made sky live: 1.05 M words in the translucent
/// shader, 0.43 M baked (first-compile-3, 12-04). Parallax's level (`base:mat_pom`) too: off, its
/// march is not compiled in (a Mali-G52's opaque shader spilled 2912 bytes of stack for it, 560
/// without; malioc, 12-05).
/// Grade, sharpening order, noise source and hue preservation are developer
/// controls shared with post. Bake the two lamp effects so the compiler can
/// remove voxel traversal from every terrain variant when disabled.
/// Changes follow the same asynchronous rebake.
pub const BAKE: &str = "base:look_chain, base:look_sky_phys, base:mat_pom, base:look_remix_grade, base:look_sharpen_first, base:look_bliss_noise, base:look_hue_keep, base:lamp_shadows, base:lamp_mist";

/// Numbers the pack shares with the game's own code, written in front of every file so there is
/// one value of each (`vitals`).
pub fn source(look: &str, body: &str, snow: u32) -> String {
    format!(
        "// From vitals::air (mods/base/src/shaderpack.rs).\nconst MIST_TOP: f32 = {:.1};\n\
         // The snow lying by height per biome (`seasons::SNOW_LINE`, `vitals::air::SnowProfile::pack`): its tint kind.\n\
         const TINT_SNOW: u32 = {}u;\n{look}\n{body}",
        vitals::air::MIST_TOP,
        snow
    )
}

pub const FILES: [(&str, &str); 8] = [
    ("world.wgsl", include_str!("../shaderpack/world.wgsl")),
    ("sky.wgsl", include_str!("../shaderpack/sky.wgsl")),
    ("model.wgsl", include_str!("../shaderpack/model.wgsl")),
    ("entity.wgsl", include_str!("../shaderpack/entity.wgsl")),
    ("particle.wgsl", include_str!("../shaderpack/particle.wgsl")),
    ("weather.wgsl", include_str!("../shaderpack/weather.wgsl")),
    ("post.wgsl", include_str!("../shaderpack/post.wgsl")),
    // Path traced lighting (`core:path_traced`), composed by the engine with the world's prelude.
    ("pathtrace.wgsl", include_str!("../shaderpack/pathtrace.wgsl")),
];

// Keep snow_line_sea_level aligned with SEA_LEVEL in look.wgsl.
// Water writes depth, so the reflections effect finds its surface.
// The settings the pack reads (`look.rs`), in its order: `scene.options` in the shaders.
pub fn cfg() -> String {
    format!(
        "name = chiacraft\ndescription = Sun and shadows, sky, haze and water\ntranslucent_depth = true\nsun_shadows = true\nwater_behind = true\nmerge_effects = true\nmoon_opposite_sun = true\nshadow_warp = true\nsnow_line_sea_level = 63\noptions = {}\nbake = {}\n",
        OPTIONS,
        BAKE
    )
}

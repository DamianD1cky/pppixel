---
name: pppixel-style-dna
description: Configures StyleDnaV5 lighting grades (Day/Dusk/Night), MaterialResponse curves, SceneSwatchTable semantic groups, and 7-Pass 2.5D relief shading for PPPixel V5.
---

# PPPixel V5 Style DNA Skill

Use this skill to author or tune visual atmosphere, palette cohesion, material light response, and time-of-day grading in `style.dna.json` and `SceneDocument.style_dna`.

## StyleDnaV5 Structure
- **`time_of_day`**: `"day" | "dusk" | "night"` (switchable at runtime via `ctx:set_time_of_day("dusk")` or CLI `pppixel scene set-time`).
- **Lighting Grades (`day`, `dusk`, `night`)**: `sun_dir`, `sun_color`, `sun_intensity`, `ambient_color`, `ambient_intensity`, `shadow_tint`.
- **Material Responses (`materials` map keyed by `u8` material ID)**: `roughness`, `specular_strength`, `posterize_steps` (`0` = smooth continuous shading, `3..=6` = stepped pixel cel shading), `rim_strength`.
- **Semantic Groups**: `default`, `wood`, `stone`, `metal`, `foliage`, `water_shore`, `cloth`, `skin`, `armor_ally`, `armor_enemy`, `emissive_accent`, `custom`.

## 7-Pass 2.5D Rendering Pipeline
1. **Pass 1 (`pass_relief`)**: Frustum-culled TileMap chunks + Y-sorted 2.5D relief entities into Stage G-Buffer (`albedo`, `normal_mat`, `height`, `entity_id`, `depth`).
2. **Pass 2 (`pass_canopy`)**: Overhanging roofs & tree canopies with player occlusion auto-reveal.
3. **Pass 3 (`pass_lighting`)**: Normal-mapped sun + directional height-map shadow raymarch + up to 64 flickering point lights + rim lighting.
4. **Pass 4 (`pass_water_ssr`)**: Gerstner surface waves + screen-space reflections + height-derived shoreline foam.
5. **Pass 5 (`pass_particles`)**: GPU compute 2.5D particles with wind field & height collision.
6. **Pass 6 (`pass_present`)**: Integer nearest-neighbor stage upscale with subpixel camera fractional offset (zero pixel shimmer).
7. **Pass 7 (`pass_ui`)**: Native physical-resolution Taffy + Fontdue CJK UI (HUD, 9-slice panels, dialogue, progress bars).

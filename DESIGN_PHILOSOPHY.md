# PPPixel V5 Design Philosophy

PPPixel V5 is an **AI-Agent Native, Pure Rust (`wgpu` + `Luau`) High-Precision 2D/2.5D Pixel ARPG Engine** built around five non-negotiable architectural invariants:

## 1. Pure 2.5D Relief — Zero Legacy 3D/Voxel Overhead
- Every world coordinate lives in `WorldPos25D (x, y, z)` projected onto a crisp virtual pixel stage (`Camera25DConfig`, e.g., `640x360` at `32 ppu`, `0.75` Y foreshortening for exact `2x` integer fill at `1280x720`) with integer nearest-neighbor upscale and subpixel camera presentation (`StagePresentPass`) to eliminate pixel shimmer.
- Assets bake into aligned 2.5D relief surfaces (`albedo`/`Indexed16` swatch index, octahedral `RG8` normal + material ID + emissive flags, `R8` relief height, `AlphaMask`, and optional `canopy` split) rather than low-detail 3D voxel blocks.
- Legacy `<= v3` 3D scenes and `<= v2` `PPPAK` archives fail fast with structured error codes (`E_UNSUPPORTED_SCHEMA`, `E_INCOMPATIBLE_ARCHIVE`).

## 2. Deterministic Tiered Asset Baking (`pppixel-baker`)
- **Tier 0**: Raw PNGs -> distance-transform relief height & normal baking, OKLab `SceneSwatchTable` quantization, and automatic flat-normal `CompiledTileSet` baking for `*_tiles.png`.
- **Tier 1**: Native Aseprite (`.aseprite`) layer/tag/socket import and Tiled JSON (`.tmj`) multi-layer chunked tilemap import.
- **Tier 2**: Authoritative `Blueprint25D` elevation bands with explicit `base_h`/`top_h`, semantic material groups, and roof/foliage canopy splits for Pass 2 Canopy Auto-Reveal.
- Every baked asset passes four non-bypassable Quality Gates (`AlphaFringeGate`, `MixelAlignmentGate`, `LightingVarianceGate`, `VramBudgetGate`) within the `<= 65,535` `SceneSwatchTable` cap and `<= 4096x4096` atlas page limit, producing deterministic SHA-256 hashes.

## 3. Seven-Pass 2.5D GPU Pipeline + Native High-Res CJK UI (`pppixel-gfx`)
1. **Pass 1 (`pass_relief`)**: Frustum-culled TileMap chunks + Y-sorted 2.5D relief sprites into Stage G-Buffer (`albedo`, `normal_mat`, `height`, `entity_id`, `depth`).
2. **Pass 2 (`pass_canopy`)**: Overhanging roofs and tree canopies with player occlusion auto-reveal.
3. **Pass 3 (`pass_lighting`)**: Normal-mapped sun + directional height-map shadow raymarching + up to 64 flickering point lights + material rim lighting (`StyleDnaV5` Day/Dusk/Night).
4. **Pass 4 (`pass_water_ssr`)**: Gerstner surface waves + screen-space reflections + height-derived shoreline foam.
5. **Pass 5 (`pass_particles`)**: GPU compute 2.5D particles with wind field & height collision.
6. **Pass 6 (`pass_present`)**: Integer nearest-neighbor stage presentation with subpixel fractional offset.
7. **Pass 7 (`pass_ui`)**: Native physical-resolution Taffy flexbox + Fontdue CJK UI (HUD, 9-slice panels, dialogue boxes, progress bars) — never blurry upscaled low-res text.

## 4. Stateless Sandboxed Luau Contract (`pppixel-script`)
- Luau scripts execute inside `lua.sandbox(true)` with zero filesystem/OS access, sandboxed `scripts/` `require`, an 8ms lock-free atomic Watchdog, and Keep-Last-Good atomic hot reload.
- All cross-frame ARPG state MUST live inside `SimWorld` (entities, combat states, animation FSM, blackboard, entity properties) mutated strictly via domain-grouped `CommandBuffer`s (`EntityCmd`, `CombatCmd`, `EnvCmd`, `CameraCmd`, `UiCmd`, `SaveCmd`).
- `pppixel sim verify --strict-stateless` enforces this contract mechanically by tearing down and rebuilding the Luau VM mid-run and asserting byte-identical `SimWorld::compute_state_hash()`.

## 5. Unified Content-Addressed Store & Thin Desktop Player
- `pppixel-runtime::ProjectStore` shares SHA-256 content diffing, atomic fsync+rename writes, and optimistic concurrency (`revision` + retryable `E_REVISION_CONFLICT`) across `pppixel`, `pppixeld`, and `pppixel-studio`.
- `pppixel-player` is a minimal desktop executable reading `PPPAK v3` directly via `PakVfs` — with zero dependency on `egui`, `pppixel-baker`, or shader-validation tooling.

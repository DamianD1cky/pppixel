---
name: pppixel-scene-director
description: Directs 2.5D ARPG Schema v4 scenes, stateless Luau gameplay scripts, optimistic-concurrency edits, headless layered captures, and strict-stateless simulation verification in PPPixel V5.
---

# PPPixel V5 Scene Director Skill

Use this skill when creating or editing Schema v4 2.5D ARPG scenes, authoring modular stateless Luau gameplay scripts, or verifying visual & simulation output.

## Core Contracts
- **Schema v4 (`scenes/*.scene.json`)**: Pure 2D/2.5D ARPG scenes (`WorldPos25D`, `Camera25DConfig`, `MultiLayerTileMap`, `EntityPlacement`, `PointLight25D`, `WaterZone25D`, `ParticleEmitter25D`, `WindFieldConfig`). Legacy `<= v3` 3D/voxel scenes are rejected fail-fast (`E_UNSUPPORTED_SCHEMA`).
- **Optimistic Concurrency**: Pass `--expected-revision <N>` when mutating scenes; exit code `10` (`E_REVISION_CONFLICT`) is retryable.
- **Stateless Luau Contract**: Scripts under `scripts/` MUST store all cross-frame state in `SimWorld` blackboard (`ctx:bb_set` / `world:bb_get`) or entity properties (`ctx:prop_set` / `world:prop_get`). Never store mutable gameplay state in Lua locals/upvalues.

## Verification Commands
```bash
pppixel project init <dir> --name <name>
pppixel scene info <dir>
pppixel scene add-entity <dir> --name <name> --asset <key> --x <f> --y <f> [--player] [--expected-revision N]
pppixel scene set-time <dir> --mode day|dusk|night [--expected-revision N]
pppixel sim verify <dir> --frames 120 --strict-stateless
pppixel render capture <dir> --layer composite --viewport 1280x720 --out capture.png
pppixel render capture <dir> --layer stage --debug normal --out normal.png
pppixel shaders validate
```

## Exit Codes
- `0`: OK
- `10`: `E_REVISION_CONFLICT` (retryable)
- `12`: `E_QUALITY_GATE_FAILED` (non-retryable)
- `13`: Schema/archive incompatibility
- `14`: Asset/baker error
- `15`: Script/sim error (including `--strict-stateless` violation or 8ms Watchdog trip)

---
name: pppixel-scene-director
description: Orchestrate PPPixel v3 scenes, collider layers, lighting, Luau gameplay/HUD scripts, 600-frame deterministic verification, warm daemon rendering (`pppixeld`), and native/PPPAK packaging.
---

# PPPixel Scene Director

Use this workflow to assemble scenes, wire deterministic Luau gameplay, verify visuals and physics, and export playable builds with zero manual GUI clicking.

## 1. Project Bootstrapping & Warm Daemon (`pppixeld`)

Initialize a project and optionally start `pppixeld` so repeated headless captures run in ~20ms instead of paying cold GPU/Lavapipe startup on every call:

```bash
pppixel --project <dir> --json project init --name my_game --template arpg --style cozy-pastel
pppixeld --project <dir> &
pppixel --project <dir> --json daemon status
```

- All mutating commands (`style init`, `scene *`, `vox build|project|from-views|assemble`) increment `project.pppixel.json`'s `revision` atomically (`tmp + fsync + rename`).
- Pass `--expected-revision <N>` when chaining concurrent edits; a stale revision returns exit code `3` (`REVISION_CONFLICT`).
- All paths are jailed inside `--project <dir>`; `..` traversal or escaping symlinks are rejected with exit code `3` (`PATH_ESCAPE`).

## 2. Scene Layout & Lighting (`scene`)

```bash
pppixel --project <dir> --json scene create village_square --template arpg
pppixel --project <dir> --json scene place cottage_01 \
  --scene village_square \
  --vox-asset assets/vox/cottage.vox \
  --x 10.0 --y 0.0 --z 8.0 --yaw 0 --scale 1.0
pppixel --project <dir> --json scene transform 12 --scene village_square --x 11.5 --yaw 90
pppixel --project <dir> --json scene lighting --scene village_square --night 0.35 --sun-azimuth 40 --sun-elevation 48
pppixel --project <dir> --json scene validate --scene village_square
```

Collider layer rules (stored in `<asset>.vox.meta.json`):
- `solid`: buildings, rocks, walls (blocks player/AI movement).
- `ground`: walkable platforms, bridges, stairs.
- `decor`: grass tufts, banners, small props (no physics collider).
- `trigger`: doors, checkpoints, pickup zones.

## 3. Deterministic Luau Gameplay & Pixel UI (`scripts/*.luau`)

Write gameplay logic in `scripts/main.luau` using the deterministic `pppixel-script` sandbox:
- Implement `on_init(ctx)` and `on_fixed_update(ctx, dt)` (fixed `1/60s` step; never rely on wall-clock time or OS randomness — use `ctx.rng.next()` and `ctx.sim_time` seeded deterministically).
- Drive entities via `ctx.cmd.move_collide(id, dx, dz)`, `ctx.cmd.set_entity_pos(id, x, y, z)`, `ctx.cmd.set_entity_yaw(id, deg)`, `ctx.cmd.set_camera_target(x, z)`, `ctx.cmd.set_light(...)`, `ctx.cmd.set_night(v)`.
- Render crisp Style-DNA-bound HUD elements via `ctx.ui.panel(...)`, `ctx.ui.text(...)`, `ctx.ui.bar(...)`, `ctx.ui.icon(...)` using `ramp_id` indices from `style.dna.json`.
- Sandbox watchdog enforces instruction and memory quotas (`500,000` instructions/tick, `16 MiB` RAM) and blocks `os`/`io`/`debug` access.

## 4. Verification Gates (`sim verify` + `render capture`)

Run both deterministic simulation verification and visual captures before shipping:

```bash
# 600-frame dual-run SHA-256 determinism + watchdog check
pppixel --project <dir> --json sim verify --scene village_square --frames 600 --seed 1337 --repeat 2

# Beauty & diagnostic G-Buffer captures
pppixel --project <dir> --json render capture --scene village_square --mode beauty --out captures/beauty.png
pppixel --project <dir> --json render capture --scene village_square --mode debug --debug-view normals --out captures/normals.png
```

Exit codes:
- `0`: success.
- `2`: schema / CLI argument error.
- `3`: asset validation failure, IoU `< 0.78`, path escape, or revision conflict.
- `4`: simulation assertion failure, Luau watchdog timeout, or determinism mismatch.
- `5`: no hardware or software fallback `wgpu` backend available.

## 5. Packaging (`build pack` & `build native`)

```bash
pppixel --project <dir> --json build pack --out dist/my_game.pppak
pppixel --project <dir> --json build native --out dist/my_game_native
```

`build pack` produces a Zstd-compressed `PPPAK v2` archive with SHA-256 integrity verification; `build native` bundles the standalone `pppixel-player` binary alongside `game.pppak`.

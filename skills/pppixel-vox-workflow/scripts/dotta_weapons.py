#!/usr/bin/env python3
"""High-detail PPPixel V5 voxel recreations of the dotta-experiments weapons:
1. Sakura Katana (curved violet-steel blade, pink hamon, gold inlay, 5-lobe sakura tsuba,
   purple silk diamond-wrapped tsuka, hanging tassel, spiraling cherry blossom branch, lacquer stand)
2. Hornet Tactical Pistol (amber-gold CNC slide with ports & HORNET nameplate, reflex optic,
   hex-textured grip, curved gold trigger, rail laser module with glowing red emitter)
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path
from typing import Dict, List, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from vox_builder import VoxCanvas


class PartVoxCanvas(VoxCanvas):
    """VoxCanvas subclass that tags every voxel with a logical part ID for exploded-view export."""

    def __init__(self, width: int, height: int, depth: int) -> None:
        super().__init__(width, height, depth)
        self._current_part = "main"
        self._part_map: Dict[Tuple[int, int, int], str] = {}

    def set_part(self, name: str) -> None:
        self._current_part = name

    def set(self, x: int, y: int, z: int, color: int) -> None:
        ix, iy, iz = int(x), int(y), int(z)
        if not self.in_bounds(ix, iy, iz):
            return
        if color <= 0:
            self._voxels.pop((ix, iy, iz), None)
            self._part_map.pop((ix, iy, iz), None)
        else:
            self._voxels[(ix, iy, iz)] = int(color)
            self._part_map[(ix, iy, iz)] = self._current_part

    def box(self, x0: int, y0: int, z0: int, x1: int, y1: int, z1: int, color: int) -> None:
        xa, xb = min(int(x0), int(x1)), max(int(x0), int(x1))
        ya, yb = min(int(y0), int(y1)), max(int(y0), int(y1))
        za, zb = min(int(z0), int(z1)), max(int(z0), int(z1))
        for y in range(max(0, ya), min(self.height - 1, yb) + 1):
            for z in range(max(0, za), min(self.depth - 1, zb) + 1):
                for x in range(max(0, xa), min(self.width - 1, xb) + 1):
                    if color <= 0:
                        self._voxels.pop((x, y, z), None)
                        self._part_map.pop((x, y, z), None)
                    else:
                        self._voxels[(x, y, z)] = color
                        self._part_map[(x, y, z)] = self._current_part

    def export_exploded_parts(
        self,
        out_dir: Path,
        explode_vecs: Dict[str, Tuple[float, float, float]],
        voxel_size: float = 0.045,
        exclude_parts: Tuple[str, ...] = (),
    ) -> Path:
        """Exports each tagged part as an individual `.vox` plus a `manifest.json` for `pppixel render vox-preview`."""
        out_dir.mkdir(parents=True, exist_ok=True)
        grouped: Dict[str, List[Tuple[int, int, int, int]]] = {}
        for (x, y, z), col in self._voxels.items():
            pname = self._part_map.get((x, y, z), "main")
            if pname in exclude_parts:
                continue
            grouped.setdefault(pname, []).append((x, y, z, col))

        if not grouped:
            raise ValueError("no parts available for exploded export")

        all_pts = [pt for pts in grouped.values() for pt in pts]
        p_min_x = min(p[0] for p in all_pts)
        p_max_x = max(p[0] for p in all_pts)
        p_min_y = min(p[1] for p in all_pts)
        p_min_z = min(p[2] for p in all_pts)
        p_max_z = max(p[2] for p in all_pts)
        parent_cx = 0.5 * (p_min_x + p_max_x + 1.0)
        parent_cz = 0.5 * (p_min_z + p_max_z + 1.0)

        manifest_parts = []
        for idx, (pname, pts) in enumerate(sorted(grouped.items()), start=1):
            min_x = min(p[0] for p in pts)
            max_x = max(p[0] for p in pts)
            min_y = min(p[1] for p in pts)
            max_y = max(p[1] for p in pts)
            min_z = min(p[2] for p in pts)
            max_z = max(p[2] for p in pts)
            sub = VoxCanvas(max_x - min_x + 1, max_y - min_y + 1, max_z - min_z + 1)
            sub._palette = list(self._palette)
            sub._next_color = self._next_color
            sub._emissive = dict(self._emissive)
            for x, y, z, col in pts:
                sub.set(x - min_x, y - min_y, z - min_z, col)
            filename = f"{idx:02d}_{pname}.vox"
            sub.save(out_dir / filename)

            cx = 0.5 * (min_x + max_x + 1.0)
            cz = 0.5 * (min_z + max_z + 1.0)
            base_pos = [
                round((cx - parent_cx) * voxel_size, 5),
                round((min_y - p_min_y) * voxel_size, 5),
                round((cz - parent_cz) * voxel_size, 5),
            ]
            ev = explode_vecs.get(pname, (0.0, 0.0, 0.0))
            manifest_parts.append(
                {
                    "name": pname,
                    "vox": filename,
                    "voxel_count": len(pts),
                    "base_pos": base_pos,
                    "explode_vec": [float(ev[0]), float(ev[1]), float(ev[2])],
                }
            )

        manifest_path = out_dir / "manifest.json"
        manifest_path.write_text(
            json.dumps({"voxel_size": voxel_size, "parts": manifest_parts}, indent=2),
            encoding="utf-8",
        )
        return manifest_path


def _clamp(v: float, lo: float, hi: float) -> float:
    return lo if v < lo else (hi if v > hi else v)


def _smoothstep(a: float, b: float, x: float) -> float:
    t = _clamp((x - a) / max(1e-6, b - a), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def _lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def _stamp_sphere(c: VoxCanvas, fx: float, fy: float, fz: float, r: float, color: int) -> None:
    ir = int(math.ceil(r))
    cx, cy, cz = int(round(fx)), int(round(fy)), int(round(fz))
    r2 = r * r
    for dy in range(-ir, ir + 1):
        for dz in range(-ir, ir + 1):
            for dx in range(-ir, ir + 1):
                vx, vy, vz = cx + dx, cy + dy, cz + dz
                dd = (vx - fx) ** 2 + (vy - fy) ** 2 + (vz - fz) ** 2
                if dd <= r2:
                    c.set(vx, vy, vz, color)


def _stamp_tube(
    c: VoxCanvas,
    pts: list[Tuple[float, float, float]],
    r_start: float,
    r_end: float,
    color_a: int,
    color_b: int,
) -> None:
    if len(pts) < 2:
        return
    total = len(pts) - 1
    for idx in range(total):
        p0, p1 = pts[idx], pts[idx + 1]
        dist = math.dist(p0, p1)
        steps = max(2, int(math.ceil(dist * 2.2)))
        for st in range(steps + 1):
            u = st / steps
            gt = (idx + u) / total
            px = _lerp(p0[0], p1[0], u)
            py = _lerp(p0[1], p1[1], u)
            pz = _lerp(p0[2], p1[2], u)
            rad = _lerp(r_start, r_end, gt)
            col = color_b if (int(gt * 28) % 3 == 0) else color_a
            _stamp_sphere(c, px, py, pz, rad, col)


def build_sakura_katana() -> PartVoxCanvas:
    """Replicates dotta-experiments' iconic Sakura Katana in high-detail 164x148x44 voxel space."""
    c = PartVoxCanvas(164, 148, 44)

    # Exact dotta-experiments hand-picked ramps (forge.js & katana/look.js)
    steel_0 = c.add_hex("#1d1830")
    steel_1 = c.add_hex("#3a3154")
    steel_2 = c.add_hex("#5f5680")
    steel_3 = c.add_hex("#8f86ad")
    steel_4 = c.add_hex("#bdb4d3")
    steel_5 = c.add_hex("#e4dcef")
    steel_6 = c.add_hex("#fffafd", emit=0.22, flux=1.0)

    rose_1 = c.add_hex("#a8487a")
    rose_2 = c.add_hex("#e0749f")
    rose_3 = c.add_hex("#ffa6c0")

    petal_0 = c.add_hex("#8a2c5c")
    petal_1 = c.add_hex("#c04a7e")
    petal_2 = c.add_hex("#e86c9c")
    petal_3 = c.add_hex("#ff8fb8")
    petal_4 = c.add_hex("#ffbdd4")
    petal_5 = c.add_hex("#ffe4ee")
    petal_6 = c.add_hex("#ffffff", emit=0.18, flux=1.0)

    gold_0 = c.add_hex("#5e2c25")
    gold_1 = c.add_hex("#96522a")
    gold_2 = c.add_hex("#cc8433")
    gold_3 = c.add_hex("#f0b84d")
    gold_4 = c.add_hex("#ffe08a", emit=0.35, flux=1.1)
    gold_5 = c.add_hex("#fff8d6", emit=0.55, flux=1.4)

    iron_0 = c.add_hex("#120d18")
    iron_1 = c.add_hex("#1e1726")
    iron_2 = c.add_hex("#2f2538")
    iron_3 = c.add_hex("#463a50")

    silk_0 = c.add_hex("#26102e")
    silk_1 = c.add_hex("#401a45")
    silk_2 = c.add_hex("#62285c")
    silk_3 = c.add_hex("#8a3a73")

    skin_1 = c.add_hex("#c8b6b4")
    skin_2 = c.add_hex("#ede0d4")
    skin_3 = c.add_hex("#fffaf0")

    bark_0 = c.add_hex("#1c1019")
    bark_1 = c.add_hex("#33191f")
    bark_2 = c.add_hex("#532a2a")
    bark_3 = c.add_hex("#774239")

    leaf_0 = c.add_hex("#2c4430")
    leaf_1 = c.add_hex("#4a6a38")
    leaf_2 = c.add_hex("#789345")

    cord_0 = c.add_hex("#641c44")
    cord_1 = c.add_hex("#98305f")
    cord_2 = c.add_hex("#c84c7c")
    cord_3 = c.add_hex("#e87aa4")

    # Parametric sword constants from katana/model.js
    TIP = 10.8
    END = -3.12
    CURVE = 0.0098
    W_BLADE = 0.30
    T_BLADE = 0.088
    YOKOTE = TIP - 1.45

    # Showcase diagonal orientation matching katana-l.webp (hilt lower-left, tip upper-right)
    SCALE = 11.4
    ANGLE = math.radians(-43.0)  # rotate local +Y up-right toward (+X, +Y)
    CA, SA = math.cos(ANGLE), math.sin(ANGLE)
    GUARD_OX, GUARD_OY, GUARD_OZ = 49.0, 38.0, 22.0

    def bend_local(u: float, s: float) -> Tuple[float, float]:
        a = math.atan(2.0 * CURVE * s)
        bx = CURVE * s * s - 0.12 + math.cos(a) * u
        by = s - math.sin(a) * u
        return bx, by

    def sword_to_canvas(u: float, s: float, w: float) -> Tuple[float, float, float]:
        bx, by = bend_local(u, s)
        # Rotate (bx, by) in XY plane by ANGLE
        rx = bx * CA - by * SA
        ry = bx * SA + by * CA
        return GUARD_OX + rx * SCALE, GUARD_OY + ry * SCALE, GUARD_OZ + w * SCALE

    def blade_outline(s: float) -> Tuple[float, float, float]:
        k = _clamp((s - YOKOTE) / (TIP - YOKOTE), 0.0, 1.0)
        edge = -W_BLADE + 2.0 * W_BLADE * (k ** 1.75) * 0.96
        back = W_BLADE - 0.025 * k
        thick = T_BLADE * (1.0 - 0.18 * (s / TIP)) * (1.0 - k ** 2.15)
        return edge, back, max(0.028, thick)

    # 1. Curved Blade (s in [0.06, TIP]) with hamon wave, fuller groove, and gold blossom inlay
    c.set_part("blade")
    s_steps = 360
    for si in range(s_steps + 1):
        s = _lerp(0.06, TIP, si / s_steps)
        edge, back, thick = blade_outline(s)
        span = max(0.04, back - edge)
        u_steps = max(8, int(math.ceil(span * SCALE * 2.6)))
        hamon_d = 0.145 + 0.026 * math.sin(s * 4.3) + 0.018 * math.sin(s * 9.7 + 1.0)
        has_groove = 0.65 <= s <= (TIP - 2.0)

        for ui in range(u_steps + 1):
            frac = ui / u_steps  # 0 = cutting edge, 1 = spine
            u = _lerp(edge, back, frac)
            d = u - edge  # distance from cutting edge

            # Cross-sectional half-thickness (diamond shinogi + fuller groove)
            if frac < 0.62:
                half_t = thick * (0.18 + 0.82 * (frac / 0.62))
            elif frac < 0.88:
                g_dip = 0.52 if (has_groove and 0.69 < frac < 0.85) else 1.0
                half_t = thick * g_dip
            else:
                half_t = thick * (1.0 - 0.65 * ((frac - 0.88) / 0.12))

            # Gold inlay test along upper blade (three sakura blossoms + wavy gold stem)
            is_gold_inlay = False
            if 5.05 <= s <= 9.35 and 0.14 <= d <= 0.44:
                stem_d = 0.285 + 0.036 * math.sin(s * 4.1 + 0.6)
                if abs(d - stem_d) < 0.026 and 5.15 <= s <= 8.65:
                    is_gold_inlay = True
                for bx, br in ((5.76, 0.105), (7.04, 0.095), (8.25, 0.085)):
                    dist_b = math.hypot(s - bx, d - (0.285 + 0.036 * math.sin(bx * 4.1 + 0.6)))
                    if dist_b < br:
                        is_gold_inlay = True
                        break

            # Determine surface color from exact ramp logic
            if frac <= 0.11:
                col = steel_6 if s > YOKOTE - 1.2 else steel_5
            elif is_gold_inlay:
                col = gold_4 if (int(s * 10) % 2 == 0) else gold_3
            elif abs(d - hamon_d) < 0.030 and frac < 0.62:
                col = rose_3 if abs(d - hamon_d) < 0.015 else rose_2
            elif d < hamon_d and frac < 0.62:
                col = steel_4 if (int(s * 7 + d * 14) % 3 != 0) else steel_3
            elif has_groove and 0.69 < frac < 0.85:
                col = steel_0
            elif 0.60 <= frac <= 0.69:
                col = steel_3
            elif frac >= 0.89:
                col = steel_1
            else:
                col = steel_2 if (int(s * 5 + d * 11) % 4 != 0) else steel_1

            w_steps = max(2, int(math.ceil(half_t * SCALE * 2.4)))
            for wi in range(-w_steps, w_steps + 1):
                w = (wi / max(1, w_steps)) * half_t
                px, py, pz = sword_to_canvas(u, s, w)
                c.set(int(round(px)), int(round(py)), int(round(pz)), col)

    # 2. Golden Habaki Collar (s in [0.06, 0.66]) + Twin Seppa Washers
    c.set_part("habaki")
    for si in range(28):
        s = _lerp(0.06, 0.66, si / 27)
        step_k = 1.22 if s < 0.30 else 1.06
        a_u = W_BLADE * 1.18 * step_k
        b_w = T_BLADE * 1.85 * step_k
        for ang_i in range(36):
            ang = (ang_i / 36.0) * math.tau
            u = math.cos(ang) * a_u
            w = math.sin(ang) * b_w
            for rr in (0.55, 0.8, 1.0):
                px, py, pz = sword_to_canvas(u * rr, s, w * rr)
                col = gold_4 if (si % 4 == 0 and rr > 0.9) else (gold_3 if math.cos(ang) < 0 else gold_2)
                c.set(int(round(px)), int(round(py)), int(round(pz)), col)

    # Seppa washers above & below guard
    c.set_part("tsuba")
    for sy, sa, sb, col_s in (
        (0.08, 0.46, 0.30, gold_3),
        (0.13, 0.42, 0.26, iron_2),
        (-0.14, 0.46, 0.30, gold_3),
        (-0.19, 0.42, 0.26, iron_2),
    ):
        for ri in range(1, 10):
            rf = ri / 9.0
            for ai in range(44):
                ang = (ai / 44.0) * math.tau
                px, py, pz = sword_to_canvas(math.cos(ang) * sa * rf, sy, math.sin(ang) * sb * rf)
                c.set(int(round(px)), int(round(py)), int(round(pz)), col_s)

    # 3. 5-Lobed Sakura Tsuba Handguard (s in [-0.11, 0.07])
    R_TSUBA = 0.96
    for si in range(9):
        s = _lerp(-0.10, 0.06, si / 8.0)
        is_face = si in (0, 1, 7, 8)
        for ai in range(120):
            ang = (ai / 120.0) * math.tau
            lobe_r = R_TSUBA * (0.83 + 0.17 * (abs(math.cos(ang * 2.5)) ** 0.75))
            for ri in range(3, 24):
                r = (ri / 23.0) * lobe_r
                u = math.cos(ang) * r
                w = math.sin(ang) * r
                # Outer golden rim
                if r >= lobe_r - 0.14:
                    col = gold_4 if (is_face and abs(math.sin(ang * 2.5)) < 0.35) else gold_3
                    px, py, pz = sword_to_canvas(u, s, w)
                    c.set(int(round(px)), int(round(py)), int(round(pz)), col)
                else:
                    # 5 openwork cutouts between petals
                    sector = ((ang % (math.tau / 5.0)) / (math.tau / 5.0)) - 0.5
                    if abs(sector) > 0.34 and 0.48 < (r / lobe_r) < 0.78:
                        continue
                    # Sakura blossom petals on both faces of guard
                    if is_face and 0.25 < (r / lobe_r) < 0.80 and abs(sector) < 0.28:
                        col = petal_4 if (r / lobe_r) > 0.58 else petal_2
                    elif is_face and (r / lobe_r) <= 0.28:
                        col = gold_3
                    else:
                        col = iron_1 if abs(si - 4) <= 1 else iron_2
                    px, py, pz = sword_to_canvas(u, s, w)
                    c.set(int(round(px)), int(round(py)), int(round(pz)), col)

    # 4. Hilt (Tsuka: Fuchi, Ray-Skin Core, Braided Purple Silk Diamond Wrap, Menuki, Kashira)
    c.set_part("tsuka")
    TOP_H = -0.42
    FOOT_H = -2.78
    # Fuchi collar (near guard)
    for si in range(14):
        s = _lerp(TOP_H, -0.17, si / 13.0)
        is_gold_band = si in (1, 2, 11, 12)
        for ai in range(44):
            ang = (ai / 44.0) * math.tau
            a_r = 0.32 if is_gold_band else 0.29
            b_r = 0.24 if is_gold_band else 0.215
            for rf in (0.6, 0.85, 1.0):
                px, py, pz = sword_to_canvas(math.cos(ang) * a_r * rf, s, math.sin(ang) * b_r * rf)
                c.set(int(round(px)), int(round(py)), int(round(pz)), gold_3 if is_gold_band else iron_2)

    # Core ray-skin + raised purple silk diamond braid (tsuka-ito)
    grip_steps = 110
    num_diamonds = 9.0
    for si in range(grip_steps + 1):
        k = si / grip_steps
        s = _lerp(FOOT_H, TOP_H, k)
        waist = 1.0 - 0.11 * math.sin(k * math.pi)
        a_r = 0.265 * waist
        b_r = 0.195 * waist
        phase = k * num_diamonds
        frac_p = phase - math.floor(phase)
        diamond_dist = abs(frac_p - 0.5) * 2.0  # 0 at diamond center, 1 at braid crossover

        for ai in range(48):
            ang = (ai / 48.0) * math.tau
            ca, sa = math.cos(ang), math.sin(ang)
            # Diamond opening sits on the broad +/-Z faces (|ca| small)
            on_face = abs(ca) < 0.62
            in_diamond = on_face and (abs(ca) / 0.62 + diamond_dist) < 0.88

            # Solid interior core + raised braid outer shell
            for rf in (0.35, 0.65, 0.90, 1.0):
                lift = 1.0 if in_diamond else 1.13
                u = ca * a_r * rf * lift
                w = sa * b_r * rf * lift
                if rf < 0.85:
                    col = silk_0
                elif in_diamond:
                    # Gold menuki ornament peeking out in two central diamonds
                    is_menuki = (
                        (abs(phase - 3.5) < 0.22 and sa > 0 and abs(ca) < 0.24)
                        or (abs(phase - 6.5) < 0.22 and sa < 0 and abs(ca) < 0.24)
                    )
                    if is_menuki:
                        col = gold_4
                    else:
                        col = skin_3 if (si + ai) % 2 == 0 else skin_2
                else:
                    # Raised braided silk tone variation
                    ridge = abs(ca) < 0.28
                    if ridge and diamond_dist > 0.68:
                        col = silk_3
                    elif (si // 2 + ai // 4) % 2 == 0:
                        col = silk_2
                    else:
                        col = silk_1
                px, py, pz = sword_to_canvas(u, s, w)
                c.set(int(round(px)), int(round(py)), int(round(pz)), col)

    # Kashira pommel cap (s in [END, FOOT_H]) + gold collar + pommel ring
    for si in range(18):
        k = si / 17.0
        s = _lerp(END, FOOT_H, k)
        taper = math.sqrt(max(0.08, _smoothstep(0.0, 0.35, k)))
        is_gold_rim = k > 0.82
        a_r = (0.31 if is_gold_rim else 0.285) * taper
        b_r = (0.235 if is_gold_rim else 0.21) * taper
        for ai in range(44):
            ang = (ai / 44.0) * math.tau
            for rf in (0.45, 0.78, 1.0):
                px, py, pz = sword_to_canvas(math.cos(ang) * a_r * rf, s, math.sin(ang) * b_r * rf)
                c.set(int(round(px)), int(round(py)), int(round(pz)), gold_3 if is_gold_rim else iron_2)

    # Hanging Crimson-Pink & Gold Silk Tassel dangling straight down from pommel cap
    c.set_part("tassel")
    pom_x, pom_y, pom_z = sword_to_canvas(0.0, END - 0.06, 0.0)
    px0, py0, pz0 = int(round(pom_x)), int(round(pom_y)), int(round(pom_z))
    # Golden pommel ring
    _stamp_sphere(c, pom_x, pom_y, pom_z, 1.4, gold_3)
    # Braided vertical cord dropping down 15 voxels
    for dy in range(1, 16):
        cy = py0 - dy
        if cy < 4:
            break
        if dy <= 4:
            c.box(px0 - 1, cy, pz0, px0, cy, pz0 + 1, cord_2 if dy % 2 == 0 else gold_3)
        elif dy in (5, 6, 7):
            # Pink silk knot bead
            _stamp_sphere(c, pom_x, float(cy), pom_z, 1.85, petal_3 if dy == 6 else petal_2)
        elif dy in (8, 9):
            # Gold tassel bell cap
            _stamp_sphere(c, pom_x, float(cy), pom_z, 1.65, gold_3 if dy == 8 else gold_4)
        else:
            # Flared silk tassel fringe strands
            spread = 1.4 + (dy - 10) * 0.25
            _stamp_sphere(c, pom_x, float(cy), pom_z, spread, cord_1 if (dy % 2 == 0) else cord_2)
            c.set(px0 + 1, cy, pz0 + 1, cord_3)

    # 5. Spiraling Sakura Cherry Branch & 3D Multi-Petal Cherry Blossoms around Lower Blade
    c.set_part("sakura_branch")
    branch_pts = []
    # Anchor root solidly into the tsuba guard
    for i in range(60):
        t = i / 59.0
        s = _lerp(0.0, 4.45, t)
        p = s * 1.85 + 0.9
        k = 1.0 - 0.08 * s
        u = math.cos(p) * (0.50 * k + 0.06)
        w = math.sin(p) * (0.36 * k + 0.06)
        branch_pts.append(sword_to_canvas(u, s, w))
    _stamp_tube(c, branch_pts, 1.55, 0.85, bark_1, bark_2)
    # Ensure solid root bridge to tsuba collar
    root_bridge = [sword_to_canvas(0.32, 0.0, 0.18), branch_pts[0], branch_pts[3]]
    _stamp_tube(c, root_bridge, 1.7, 1.4, bark_0, bark_2)

    def stamp_blossom(cx: float, cy: float, cz: float, nx: float, ny: float, nz: float, radius: float) -> None:
        # Build orthonormal frame (t1, t2) perpendicular to blossom normal n
        nlen = max(1e-5, math.sqrt(nx * nx + ny * ny + nz * nz))
        nx, ny, nz = nx / nlen, ny / nlen, nz / nlen
        ref = (0.0, 1.0, 0.0) if abs(ny) < 0.85 else (1.0, 0.0, 0.0)
        t1x = ref[1] * nz - ref[2] * ny
        t1y = ref[2] * nx - ref[0] * nz
        t1z = ref[0] * ny - ref[1] * nx
        t1l = max(1e-5, math.sqrt(t1x * t1x + t1y * t1y + t1z * t1z))
        t1x, t1y, t1z = t1x / t1l, t1y / t1l, t1z / t1l
        t2x = ny * t1z - nz * t1y
        t2y = nz * t1x - nx * t1z
        t2z = nx * t1y - ny * t1x

        # 5 cupped sakura petals
        for pet in range(5):
            ang = (pet / 5.0) * math.tau + 0.25
            ca, sa = math.cos(ang), math.sin(ang)
            dx = t1x * ca + t2x * sa
            dy = t1y * ca + t2y * sa
            dz = t1z * ca + t2z * sa
            for step in range(1, 8):
                f = step / 7.0
                cup = 0.24 * radius * (f * f)
                px = cx + dx * (radius * f) + nx * cup
                py = cy + dy * (radius * f) + ny * cup
                pz = cz + dz * (radius * f) + nz * cup
                pr = max(0.85, radius * 0.34 * math.sin(f * math.pi * 0.88))
                col = petal_1 if f < 0.3 else (petal_3 if f < 0.65 else (petal_5 if f < 0.9 else petal_6))
                _stamp_sphere(c, px, py, pz, pr, col)
        # Warm golden blossom stamen core
        _stamp_sphere(c, cx + nx * 0.5, cy + ny * 0.5, cz + nz * 0.5, max(1.0, radius * 0.26), gold_4)

    # Twigs + blossoms + emerald leaves along the spiral branch
    twig_specs = [
        (0.45, -0.72, 0.48, 4.2, True),
        (1.05, -1.08, 0.22, 4.6, False),
        (1.55, -0.98, -0.35, 4.1, True),
        (2.05, 0.88, 0.58, 4.7, True),
        (2.55, 1.08, -0.30, 4.3, False),
        (3.15, -0.82, 0.52, 4.8, True),
        (3.75, 0.72, 0.48, 4.1, True),
        (4.35, -0.25, 0.58, 4.4, False),
    ]
    for s_val, out_u, out_w, blos_r, add_leaf in twig_specs:
        idx = int(_clamp((s_val / 4.45) * 59.0, 0, 59))
        base = branch_pts[idx]
        tip = sword_to_canvas(out_u, s_val + 0.25, out_w)
        mid = (
            _lerp(base[0], tip[0], 0.5),
            _lerp(base[1], tip[1], 0.5) + 0.8,
            _lerp(base[2], tip[2], 0.5),
        )
        _stamp_tube(c, [base, mid, tip], 1.05, 0.75, bark_2, bark_3)
        # Blossom faces outward & slightly forward toward viewer (+Z)
        stamp_blossom(tip[0], tip[1], tip[2], tip[0] - base[0], tip[1] - base[1] + 2.0, 4.5, blos_r)
        if add_leaf:
            lx = _lerp(base[0], tip[0], 0.58)
            ly = _lerp(base[1], tip[1], 0.58) - 1.5
            lz = _lerp(base[2], tip[2], 0.58) + 1.2
            _stamp_tube(c, [mid, (lx, ly, lz)], 1.0, 1.2, leaf_0, leaf_2)

    # Extra blossoms directly hugging the tsuba & main branch
    for s_hug, r_hug in ((0.18, 4.0), (1.30, 3.8), (2.85, 3.9)):
        idx = int(_clamp((s_hug / 4.45) * 59.0, 0, 59))
        bp = branch_pts[idx]
        stamp_blossom(bp[0], bp[1] + 0.5, bp[2] + 1.4, 0.0, 0.4, 1.0, r_hug)

    # 6. Sleek Low-Profile Black-Lacquer & Gold Katana Showcase Cradle (grounds sword at y=0 cleanly!)
    c.set_part("stand")
    p_left = sword_to_canvas(0.30, -0.55, 0.0)
    p_right = sword_to_canvas(0.30, 3.65, 0.0)
    lx, ly, lz = int(round(p_left[0])), int(round(p_left[1])), int(round(p_left[2]))
    rx, ry, rz = int(round(p_right[0])), int(round(p_right[1])), int(round(p_right[2]))

    # Wide stepped black-lacquer plinth rail (y = 0..4)
    c.box(lx - 10, 0, lz - 6, rx + 10, 1, lz + 6, iron_0)
    c.box(lx - 8, 2, lz - 5, rx + 8, 3, lz + 5, iron_1)
    # Gold lacquer inlay trim line along stand base
    c.box(lx - 8, 3, lz + 5, rx + 8, 3, lz + 5, gold_2)
    c.box(lx - 8, 3, lz - 5, rx + 8, 3, lz - 5, gold_2)
    # Two elegant slender lacquer cradle uprights with gold U-notches supporting the katana
    for ux, uy, uz in ((lx, ly, lz), (rx, ry, rz)):
        c.box(ux - 2, 2, uz - 2, ux + 2, 6, uz + 2, iron_2)
        c.box(ux - 1, 6, uz - 1, ux + 1, uy - 2, uz + 1, iron_1)
        # Gold cradle collar & U-fork touching the sword body securely
        c.box(ux - 2, uy - 2, uz - 2, ux + 2, uy - 1, uz + 2, gold_3)
        c.box(ux - 1, uy - 1, uz - 2, ux + 1, uy + 2, uz - 2, gold_2)
        c.box(ux - 1, uy - 1, uz + 2, ux + 1, uy + 2, uz + 2, gold_2)
        c.box(ux - 1, uy - 1, uz - 1, ux + 1, uy + 1, uz + 1, iron_2)

    return c


# Crisp 5x5 pixel bitmap font for the iconic HORNET slide nameplate
_FONT_5X5 = {
    "H": ["10001", "10001", "11111", "10001", "10001"],
    "O": ["01110", "10001", "10001", "10001", "01110"],
    "R": ["11110", "10001", "11110", "10010", "10001"],
    "N": ["10001", "11001", "10101", "10011", "10001"],
    "E": ["11111", "10000", "11110", "10000", "11111"],
    "T": ["11111", "00100", "00100", "00100", "00100"],
}


def build_hornet_pistol() -> PartVoxCanvas:
    """Replicates dotta-experiments' iconic Amber-Gold 'HORNET' Tactical Pistol (126x92x36)."""
    c = PartVoxCanvas(126, 92, 36)

    # Amber-Gold CNC slide ramp (pistol/themes.js Amber theme)
    amber_0 = c.add_hex("#5e2c25")
    amber_1 = c.add_hex("#96522a")
    amber_2 = c.add_hex("#cc8433")
    amber_3 = c.add_hex("#efbb42")
    amber_4 = c.add_hex("#ffe08a")
    amber_5 = c.add_hex("#fff8d6")

    # Gunmetal / Basalt polymer & steel ramp (lifted midtones so bevels & hex grip pop in dusk/day)
    gun_0 = c.add_hex("#1c1f28")
    gun_1 = c.add_hex("#2e3340")
    gun_2 = c.add_hex("#454b5b")
    gun_3 = c.add_hex("#62697c")
    gun_4 = c.add_hex("#848c9f")
    gun_5 = c.add_hex("#b2bacb")

    # Rubber grip & bone nameplate
    rub_0 = c.add_hex("#1b1e26")
    rub_1 = c.add_hex("#2f3542")
    rub_2 = c.add_hex("#4a5163")
    bone_0 = c.add_hex("#c9bcaa")
    bone_1 = c.add_hex("#efe6d5")

    # Emissive red laser & cyan-teal reflex optic glass
    laser_red = c.add_hex("#ff3044", emit=0.95, flux=2.6)
    laser_core = c.add_hex("#ffc8cc", emit=1.0, flux=3.0)
    optic_teal = c.add_hex("#4ee2ec", emit=0.72, flux=1.6)
    warn_red = c.add_hex("#e04038")

    CZ = 18  # center Z plane (pistol thickness spans z = 10..26)

    # 1. Angled Ergonomic Pistol Grip + Flared Magwell + Extended Amber Mag Baseplate (y = 2..46)
    # Grounded cleanly on sleek display base at y = 0..2
    c.set_part("stand")
    c.box(16, 0, CZ - 9, 60, 1, CZ + 9, gun_0)
    c.box(18, 2, CZ - 8, 58, 2, CZ + 8, gun_1)

    # Extended amber magazine baseplate (y = 3..7, tilted with grip)
    c.set_part("magazine")
    for y in range(3, 8):
        shift = int(round((y - 3) * 0.25))
        col = amber_3 if y >= 5 else amber_2
        c.box(22 + shift, y, CZ - 6, 46 + shift, y, CZ + 6, col)
        c.box(22 + shift, y, CZ + 6, 46 + shift, y, CZ + 6, amber_4 if y == 6 else amber_1)
    # Full-length internal steel magazine tube + brass cartridge top (revealed during disassembly!)
    for y in range(8, 43):
        shift = int(round((y - 3) * 0.25))
        col_m = amber_4 if y >= 40 else (gun_3 if (y % 4 == 0) else gun_1)
        c.box(25 + shift, y, CZ - 3, 41 + shift, y, CZ + 3, col_m)

    # Flared dark gunmetal magwell collar (y = 8..11)
    c.set_part("frame")
    for y in range(8, 12):
        shift = int(round((y - 3) * 0.25))
        c.box(20 + shift, y, CZ - 7, 48 + shift, y, CZ + 7, gun_2 if y != 10 else gun_3)
        c.carve(25 + shift, y, CZ - 3, 41 + shift, y, CZ + 3)

    # Main angled grip frame (y = 12..46) with hex-pattern rubber grip panels & brass bolts
    for y in range(12, 47):
        shift = int(round((y - 3) * 0.25))
        x0 = 21 + shift
        x1 = 45 + shift
        c.box(x0, y, CZ - 6, x1, y, CZ + 6, gun_2)
        if y < 43:
            # Preserve internal magazine channel so magazine slides out intact!
            c.set_part("magazine")
            col_m = amber_4 if y >= 40 else (gun_3 if (y % 4 == 0) else gun_1)
            c.box(25 + shift, y, CZ - 3, 41 + shift, y, CZ + 3, col_m)
            c.set_part("frame")
        # Beveled grip front/back highlights
        c.box(x0, y, CZ - 5, x0, y, CZ + 5, gun_3)
        c.box(x1, y, CZ - 5, x1, y, CZ + 5, gun_1)
        # Recessed hex-textured rubber panels on both sides (+Z and -Z)
        if 15 <= y <= 41:
            px0, px1 = x0 + 3, x1 - 3
            for x in range(px0, px1 + 1):
                hex_dot = ((x + (y // 2) * 2) % 4 == 0) and (y % 3 != 0)
                col_r = rub_2 if hex_dot else rub_0
                c.set_part("grip_front")
                c.set(x, y, CZ + 6, col_r)
                c.set(x, y, CZ + 7, rub_1 if hex_dot else rub_0)
                c.set_part("grip_back")
                c.set(x, y, CZ - 6, col_r)
                c.set(x, y, CZ - 7, rub_1 if hex_dot else rub_0)
            c.set_part("frame")

    # Gold grip hex mounting bolts on both sides
    for by in (19, 36):
        shift = int(round((by - 3) * 0.25))
        bx = 34 + shift
        for side_z, pname in ((CZ + 7, "grip_front"), (CZ - 7, "grip_back")):
            c.set_part(pname)
            c.box(bx, by, side_z, bx + 1, by + 1, side_z, amber_3)
            c.set(bx, by + 1, side_z, amber_4)
    c.set_part("frame")

    # Rear ergonomic beavertail tang (y = 43..49)
    c.box(16, 44, CZ - 5, 34, 48, CZ + 5, gun_2)
    c.box(14, 46, CZ - 4, 24, 49, CZ + 4, gun_3)

    # 2. Lower Receiver Frame, Dust Cover, Trigger Guard & Gold Trigger (y = 43..56, x = 22..100)
    c.box(22, 46, CZ - 6, 98, 56, CZ + 6, gun_2)
    # Chamfered top rail lip & subtle side detail ridge
    c.box(22, 55, CZ - 7, 98, 56, CZ + 7, gun_3)
    c.box(22, 48, CZ - 7, 98, 54, CZ + 7, gun_2)
    # Amber-gold slide release accent strip + takedown pins on both sides
    for sz in (CZ + 7, CZ - 7):
        c.box(34, 50, sz, 48, 52, sz, amber_3)
        c.box(34, 52, sz, 48, 52, sz, amber_4)
        c.box(46, 42, sz, 49, 45, sz, amber_3)
        c.set(47, 44, sz, amber_5)

    # Trigger Guard loop (x = 46..74, y = 32..46)
    c.box(46, 32, CZ - 4, 74, 34, CZ + 4, gun_2)  # bottom bar
    c.box(71, 32, CZ - 4, 74, 46, CZ + 4, gun_2)  # front upright
    c.box(46, 32, CZ - 3, 73, 33, CZ + 3, gun_3)
    # Curved Amber-Gold Trigger inside trigger guard (connected at top y=46)
    c.set_part("trigger")
    for dy in range(0, 11):
        tx = 60 + int(round((dy * dy) * 0.045))
        ty = 46 - dy
        c.box(tx, ty, CZ - 2, tx + 3, ty, CZ + 2, amber_3 if dy < 8 else amber_4)
        c.box(tx + 3, ty, CZ - 1, tx + 3, ty, CZ + 1, gun_5)  # inner steel safety blade

    # 3. Under-Barrel Rail Tactical Laser Module (x = 75..103, y = 34..46)
    c.set_part("laser_module")
    c.box(75, 34, CZ - 6, 101, 46, CZ + 6, gun_1)
    c.box(76, 35, CZ - 7, 100, 45, CZ + 7, gun_2)
    c.box(75, 44, CZ - 7, 101, 46, CZ + 7, gun_3)  # rail clamp
    # Brass mounting screws & side warning sticker (cream plate + red triangle + bars)
    for sz in (CZ + 7, CZ - 7):
        c.box(79, 43, sz, 81, 45, sz, amber_3)
        c.box(92, 43, sz, 94, 45, sz, amber_3)
        c.box(78, 36, sz, 95, 41, sz, bone_1)
        # Tiny red hazard triangle on left of sticker
        c.box(80, 37, sz, 84, 37, sz, warn_red)
        c.box(81, 38, sz, 83, 38, sz, warn_red)
        c.set(82, 39, sz, warn_red)
        # Dark warning bars on right of sticker
        c.box(87, 37, sz, 93, 37, sz, gun_0)
        c.box(87, 39, sz, 93, 39, sz, gun_0)
        c.box(87, 40, sz, 91, 40, sz, gun_0)
    # Laser emitter bezel + glowing red emissive lens at muzzle end (x = 101..104)
    for y in range(36, 45):
        for z in range(CZ - 4, CZ + 5):
            d2 = (y - 40) ** 2 + (z - CZ) ** 2
            if d2 <= 16:
                c.set(102, y, z, gun_4)
            if d2 <= 9:
                c.set(103, y, z, laser_red)
            if d2 <= 3:
                c.set(103, y, z, laser_core)

    # 4. Signature Amber-Gold CNC Machined Slide (hollow shell around internal barrel, x = 20..101, y = 56..71)
    c.set_part("slide")
    c.hollow_box(20, 56, CZ - 7, 100, 70, CZ + 7, amber_3, thickness=2, open_top=False, open_bottom=True)
    # Chamfered top slide crown (bright gold-cream specular top)
    c.box(21, 70, CZ - 6, 99, 71, CZ + 6, amber_4)
    c.box(22, 71, CZ - 5, 98, 71, CZ + 5, amber_5)
    # Lower slide shadow bevel
    c.hollow_box(20, 56, CZ - 7, 100, 57, CZ + 7, amber_1, thickness=2, open_top=True, open_bottom=True)
    c.hollow_box(20, 58, CZ - 7, 100, 58, CZ + 7, amber_2, thickness=2, open_top=True, open_bottom=True)
    # Hollow muzzle front opening for barrel passage
    c.carve(98, 59, CZ - 4, 100, 68, CZ + 4)

    # 5. Internal Steel Barrel & Chamber Block (x = 46..102) + Threaded Amber Muzzle Cap (x = 101..110)
    c.set_part("barrel")
    c.box(46, 58, CZ - 4, 65, 69, CZ + 4, gun_3)  # machined chamber hood
    c.box(55, 69, CZ - 4, 66, 70, CZ + 4, amber_2)  # gold chamber ejection top
    for x in range(52, 103):
        for y in range(59, 69):
            for z in range(CZ - 4, CZ + 5):
                d2 = (y - 63.5) ** 2 + (z - CZ) ** 2
                if d2 <= 16.5:
                    c.set(x, y, z, gun_4 if y > 65 else gun_1)
    c.set_part("muzzle_cap")
    for x in range(101, 111):
        is_groove = (x % 2 == 0) and (102 <= x <= 108)
        r_out = 4.2 if is_groove else 4.9
        for y in range(58, 70):
            for z in range(CZ - 5, CZ + 6):
                d2 = (y - 63.5) ** 2 + (z - CZ) ** 2
                if d2 <= r_out * r_out:
                    if x >= 108 and d2 <= 5.5:
                        c.set(x, y, z, gun_0)
                    else:
                        col = amber_4 if y >= 66 else (amber_3 if y >= 62 else amber_1)
                        c.set(x, y, z, col)
    c.set_part("slide")

    # Rear & Front vertical CNC cocking serrations (carved 1 vx deep into both sides)
    for sx in (23, 26, 29, 32, 87, 90, 93, 96):
        c.box(sx, 59, CZ + 7, sx, 68, CZ + 7, amber_0)
        c.box(sx, 59, CZ - 7, sx, 68, CZ - 7, amber_0)
        c.box(sx + 1, 59, CZ + 7, sx + 1, 68, CZ + 7, amber_4)
        c.box(sx + 1, 59, CZ - 7, sx + 1, 68, CZ - 7, amber_4)

    # Two deep through-cut CNC lightning ports (x = 70..76 and x = 79..85) revealing steel barrel
    for px0, px1 in ((70, 76), (79, 85)):
        c.carve(px0, 61, CZ + 5, px1, 67, CZ + 7)
        c.carve(px0, 61, CZ - 7, px1, 67, CZ - 5)
        # Port bevel rim
        c.box(px0 - 1, 61, CZ + 7, px0 - 1, 67, CZ + 7, amber_1)
        c.box(px0 - 1, 61, CZ - 7, px0 - 1, 67, CZ - 7, amber_1)
        c.box(px0, 60, CZ + 7, px1, 60, CZ + 7, amber_0)
        c.box(px0, 60, CZ - 7, px1, 60, CZ - 7, amber_0)

    # Top ejection port cut on slide revealing internal barrel chamber block cleanly
    c.carve(55, 69, CZ - 4, 67, 71, CZ + 7)

    # Iconic Cream-Bone Side Nameplate with crisp pixel-art "HORNET" on BOTH sides (+Z & -Z)
    for side_z, mirror_x in ((CZ + 7, False), (CZ - 7, True)):
        c.box(35, 60, side_z, 69, 68, side_z, bone_1)
        c.box(35, 60, side_z, 69, 60, side_z, bone_0)
        word = "HORNET"
        for ci, ch in enumerate(word):
            glyph = _FONT_5X5[ch]
            for row_i, row in enumerate(glyph):
                for col_i, bit in enumerate(row):
                    if bit == "1":
                        if not mirror_x:
                            gx = 36 + ci * 5 + col_i + (ci // 1)
                        else:
                            gx = 68 - (ci * 5 + col_i + (ci // 1))
                        gy = 66 - row_i
                        c.set(gx, gy, side_z, gun_0)

    # Front blade iron sight (x = 94..98, y = 72..75) with glowing red fiber dot
    c.box(94, 72, CZ - 1, 98, 75, CZ + 1, gun_1)
    c.set(94, 74, CZ, laser_red)

    # 6. Top-Mounted Compact Reflex Red-Dot Optic ("holo", x = 25..51, y = 71..87)
    c.set_part("holo_optic")
    # Mounting base plate & side bolts
    c.box(25, 71, CZ - 6, 51, 74, CZ + 6, gun_1)
    c.box(26, 72, CZ - 7, 50, 74, CZ + 7, gun_2)
    for sz in (CZ + 7, CZ - 7):
        c.box(29, 72, sz, 30, 73, sz, amber_3)
        c.box(46, 72, sz, 47, 73, sz, amber_3)
    # Sloped armored optic hood framing hollow sight window
    for y in range(75, 88):
        t = (y - 75) / 12.0
        x_back = int(round(32 + t * 3.0))
        x_front = int(round(50 - t * 4.5))
        c.box(x_back, y, CZ - 6, x_front, y, CZ + 6, gun_2 if y < 86 else gun_3)
        if 76 <= y <= 84:
            # Hollow sight window opening along X (seeing through front-to-back!)
            c.carve(x_back, y, CZ - 4, x_front, y, CZ + 4)
            # Recessed translucent-look glowing teal optic glass plane in center
            c.box(41, y, CZ - 3, 41, y, CZ + 3, optic_teal)
            # Tiny glowing red holographic dot at center of optic glass
            if y == 80:
                c.set(41, 80, CZ, laser_red)
    # Optic rear elevation turret knob
    c.box(26, 75, CZ - 3, 31, 79, CZ + 3, gun_3)
    c.box(27, 79, CZ - 2, 30, 80, CZ + 2, gun_4)

    return c


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate dotta-experiments voxel weapons for PPPixel V5")
    parser.add_argument("--out-dir", type=str, required=True, help="Output directory for .vox files")
    parser.add_argument(
        "--explode",
        action="store_true",
        help="Also export modular per-part .vox assemblies and manifest.json for exploded-view disassembly",
    )
    args = parser.parse_args()
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    katana = build_sakura_katana()
    k_path = katana.save(out_dir / "sakura_katana.vox")
    print(f"wrote {k_path} ({katana.width}x{katana.height}x{katana.depth}, {katana.voxel_count()} voxels)")

    pistol = build_hornet_pistol()
    p_path = pistol.save(out_dir / "hornet_pistol.vox")
    print(f"wrote {p_path} ({pistol.width}x{pistol.height}x{pistol.depth}, {pistol.voxel_count()} voxels)")

    if args.explode:
        k_manifest = katana.export_exploded_parts(
            out_dir / "katana_parts",
            explode_vecs={
                "blade": (0.55, 0.52, 0.0),
                "habaki": (0.06, 0.06, 0.0),
                "tsuba": (-0.36, -0.34, 0.0),
                "tsuka": (-0.98, -0.94, 0.0),
                "tassel": (-1.15, -1.52, 0.0),
                "sakura_branch": (0.28, 0.42, 0.78),
            },
            exclude_parts=("stand",),
        )
        print(f"wrote exploded katana manifest: {k_manifest}")
        p_manifest = pistol.export_exploded_parts(
            out_dir / "pistol_parts",
            explode_vecs={
                "frame": (0.0, 0.0, 0.0),
                "grip_front": (0.0, -0.06, 0.88),
                "grip_back": (0.0, -0.06, -0.88),
                "magazine": (-0.36, -1.05, 0.0),
                "trigger": (0.24, -0.68, 0.0),
                "barrel": (0.68, 0.48, 0.0),
                "slide": (-0.12, 1.15, 0.0),
                "muzzle_cap": (1.58, 0.48, 0.0),
                "holo_optic": (-0.22, 2.02, 0.0),
                "laser_module": (0.86, -0.82, 0.0),
            },
            exclude_parts=("stand",),
        )
        print(f"wrote exploded pistol manifest: {p_manifest}")


if __name__ == "__main__":
    main()

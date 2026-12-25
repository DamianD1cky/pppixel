#!/usr/bin/env python3
"""Original PPPixel V5 Hi-Bit Voxel Tang Dao ("Qingluan Gilt Tang Hengdao" / 青鸾鎏金唐横刀).

100% original procedural high-resolution voxel weapon authored directly for PPPixel V5:
- Straight pattern-welded blue-black steel blade (直刃切刃造) with crisp oblique Tang tip,
  diamond cross-section ridge (镐线), recessed twin fullers (双血槽), frost-white razor edge,
  and gilt-gold Tang cloud-scroll filigree inlay (错金卷草云纹).
- Sculpted gilt-bronze swallowing-mouth collar (鎏金兽面吞口) with luminous jade-turquoise eyes.
- Compact 4-lobed Tang begonia-cloud guard (鎏金海棠如意刀格) with cinnabar lacquer & jade inlay.
- Straight octagonal obsidian-indigo silk-wrapped hilt (玄青缠丝直柄) with gilt bands & lotus rivet.
- Iconic hollow Tang ring pommel (盛唐镂空鎏金环首) with jade collar & flowing crimson silk tassel.
- Full black-lacquer Tang scabbard (黑漆错金双附耳刀鞘) with twin gilt suspension brackets & D-rings.
- Optional carved zitan sandalwood & gilt display rack (紫檀鎏金刀架) for the assembled showcase.
- Exports both assembled `.vox` and 7-part exploded-view `.vox` + `manifest.json`.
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
    """VoxCanvas subclass tagging every voxel with a logical part ID for exploded-view export."""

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

    def sphere(self, cx: int, cy: int, cz: int, radius: float, color: int) -> None:
        rad = max(0.0, float(radius))
        r_int = int(math.ceil(rad))
        r2 = rad * rad
        for dy in range(-r_int, r_int + 1):
            for dz in range(-r_int, r_int + 1):
                for dx in range(-r_int, r_int + 1):
                    if dx * dx + dy * dy + dz * dz <= r2:
                        self.set(cx + dx, cy + dy, cz + dz, color)

    def export_exploded_parts(
        self,
        out_dir: Path,
        explode_vecs: Dict[str, Tuple[float, float, float]],
        voxel_size: float = 0.028,
        exclude_parts: Tuple[str, ...] = (),
    ) -> Path:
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
            pw = max_x - min_x + 1
            ph = max_y - min_y + 1
            pd = max_z - min_z + 1

            sub = VoxCanvas(pw, ph, pd)
            sub._palette = list(self._palette)
            sub._next_color = self._next_color
            sub._emissive = dict(self._emissive)
            for (x, y, z, col) in pts:
                sub.set(x - min_x, y - min_y, z - min_z, col)

            fname = f"{idx:02d}_{pname}.vox"
            sub.save(out_dir / fname)

            part_cx = 0.5 * (min_x + max_x + 1.0)
            part_cz = 0.5 * (min_z + max_z + 1.0)
            base_x = (part_cx - parent_cx) * voxel_size
            base_y = (min_y - p_min_y) * voxel_size
            base_z = (part_cz - parent_cz) * voxel_size
            ev = explode_vecs.get(pname, (0.0, 0.0, 0.0))
            manifest_parts.append(
                {
                    "name": pname,
                    "vox": fname,
                    "voxel_count": len(pts),
                    "base_pos": [round(base_x, 5), round(base_y, 5), round(base_z, 5)],
                    "explode_vec": [round(ev[0], 5), round(ev[1], 5), round(ev[2], 5)],
                }
            )

        manifest_path = out_dir / "manifest.json"
        manifest = {
            "voxel_size": voxel_size,
            "parts": manifest_parts,
        }
        manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        return manifest_path


def _register_tang_palette(canvas: VoxCanvas) -> Dict[str, int]:
    """Curated Hi-Bit hue-shifted Tang Dynasty palette (steel, imperial gilt, jade, cinnabar, lacquer)."""
    return {
        # 8-tone cool pattern-welded Tang Damascus steel
        "steel_0": canvas.add_hex("#101521"),
        "steel_1": canvas.add_hex("#1b2438"),
        "steel_2": canvas.add_hex("#2d3c59"),
        "steel_3": canvas.add_hex("#455b80"),
        "steel_4": canvas.add_hex("#6a86ad"),
        "steel_5": canvas.add_hex("#9eb9d9"),
        "steel_6": canvas.add_hex("#dcecff"),
        "steel_7": canvas.add_hex("#f7fbff", emit=0.18, flux=1.15),
        # 7-tone Tang imperial gilt-bronze
        "gold_0": canvas.add_hex("#361b09"),
        "gold_1": canvas.add_hex("#5c3010"),
        "gold_2": canvas.add_hex("#8d5016"),
        "gold_3": canvas.add_hex("#c27b1f"),
        "gold_4": canvas.add_hex("#e8a832"),
        "gold_5": canvas.add_hex("#fad464"),
        "gold_6": canvas.add_hex("#fff4ba", emit=0.22, flux=1.25),
        # 5-tone kingfisher turquoise / imperial jade inlay
        "jade_0": canvas.add_hex("#0a2e30"),
        "jade_1": canvas.add_hex("#12575c"),
        "jade_2": canvas.add_hex("#1e8f8c"),
        "jade_3": canvas.add_hex("#43c9bd"),
        "jade_4": canvas.add_hex("#a2f7eb", emit=0.35, flux=1.35),
        # 6-tone cinnabar lacquer & crimson silk tassel
        "red_0": canvas.add_hex("#2b070a"),
        "red_1": canvas.add_hex("#570f15"),
        "red_2": canvas.add_hex("#8c1920"),
        "red_3": canvas.add_hex("#c4282c"),
        "red_4": canvas.add_hex("#eb4c42"),
        "red_5": canvas.add_hex("#ff8e78"),
        # 5-tone obsidian-indigo lacquer & hilt cord
        "lac_0": canvas.add_hex("#0c0e17"),
        "lac_1": canvas.add_hex("#161a29"),
        "lac_2": canvas.add_hex("#22283d"),
        "lac_3": canvas.add_hex("#343e5c"),
        "lac_4": canvas.add_hex("#526187"),
        # 4-tone dark zitan sandalwood stand
        "wood_0": canvas.add_hex("#1a0c0a"),
        "wood_1": canvas.add_hex("#301713"),
        "wood_2": canvas.add_hex("#4d261e"),
        "wood_3": canvas.add_hex("#6e392d"),
    }


def _to_world(
    origin_x: float,
    origin_y: float,
    center_z: float,
    cos_a: float,
    sin_a: float,
    s: float,
    n: float,
    t: float,
) -> Tuple[int, int, int]:
    wx = origin_x + s * cos_a - n * sin_a
    wy = origin_y + s * sin_a + n * cos_a
    wz = center_z + t
    return int(round(wx)), int(round(wy)), int(round(wz))


def build_tang_dao(*, include_stand: bool = True, include_scabbard: bool = True) -> PartVoxCanvas:
    """Builds the original high-detail Tang Hengdao + scabbard + optional zitan display stand."""
    width, height, depth = 224, 178, 34
    canvas = PartVoxCanvas(width, height, depth)
    pal = _register_tang_palette(canvas)

    angle_rad = math.radians(34.0)
    cos_a = math.cos(angle_rad)
    sin_a = math.sin(angle_rad)

    origin_x = 40.0
    origin_y = 48.0
    center_z = 17.0

    # PART 1: Iconic Hollow Tang Ring Pommel (s in [-17, 1])
    canvas.set_part("pommel")
    for step_s in range(-14, 5):
        s = step_s * 0.25
        for step_n in range(-16, 17):
            n = step_n * 0.25
            for step_t in range(-14, 15):
                t = step_t * 0.25
                rad_n = 3.4 - 0.12 * max(0.0, -s)
                rad_t = 2.9 - 0.10 * max(0.0, -s)
                ell = (n / rad_n) ** 2 + (t / rad_t) ** 2
                if ell > 1.0:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)
                if -2.0 <= s <= -0.5 and abs(n) <= 1.2 and abs(t) >= rad_t - 0.85:
                    col = pal["jade_4"] if abs(n) < 0.55 else pal["jade_3"] if abs(n) < 0.95 else pal["jade_1"]
                elif abs(s + 2.8) < 0.55 or abs(s - 0.4) < 0.55:
                    col = pal["gold_5"] if n > 0.5 else pal["gold_3"]
                else:
                    col = pal["gold_4"] if n > 0.8 else pal["gold_3"] if n > -1.0 else pal["gold_1"]
                canvas.set(wx, wy, wz, col)

    ring_cs = -10.8
    for step_s in range(-86, -8):
        s = step_s * 0.25
        for step_n in range(-36, 37):
            n = step_n * 0.25
            for step_t in range(-13, 14):
                t = step_t * 0.25
                ds = (s - ring_cs) / 8.4
                dn = n / 6.3
                r_out = math.hypot(ds, dn)
                r_in = math.hypot((s - ring_cs) / 5.4, n / 3.6)
                if r_out > 1.0 or r_in < 1.0:
                    continue
                local_w = max(0.0, 1.0 - ((r_out - 0.82) / 0.22) ** 2)
                max_t = 1.65 + 0.85 * math.sqrt(local_w)
                if abs(t) > max_t:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)
                if r_out > 0.90 and abs(t) < 0.9:
                    col = pal["gold_6"] if n > 1.2 else pal["gold_5"] if n > -1.5 else pal["gold_2"]
                elif r_in < 1.14:
                    col = pal["gold_1"] if n < 0.5 else pal["gold_2"]
                else:
                    if n > 2.2:
                        col = pal["gold_5"]
                    elif n > 0.0:
                        col = pal["gold_4"]
                    elif n > -2.5:
                        col = pal["gold_3"]
                    else:
                        col = pal["gold_1"]
                canvas.set(wx, wy, wz, col)

    # PART 2: Flowing Crimson Silk Panchang-Knot Tassel
    canvas.set_part("tassel")
    anchor_x, anchor_y, anchor_z = _to_world(
        origin_x, origin_y, center_z, cos_a, sin_a, -17.6, -2.6, 0.0
    )
    prev_loop = (anchor_x, anchor_y + 1, anchor_z)
    for i in range(1, 20):
        frac = i / 19.0
        lx = int(round(anchor_x + 1.6 * math.sin(frac * math.pi)))
        ly = int(round(anchor_y + 1.2 - frac * 6.5))
        lz = int(round(anchor_z + 1.1 * math.cos(frac * math.pi)))
        canvas.line_3d(prev_loop, (lx, ly, lz), pal["red_3"])
        prev_loop = (lx, ly, lz)

    knot_y = anchor_y - 8
    for dy in range(-4, 5):
        for dx in range(-4, 5):
            for dz in range(-2, 3):
                manh = abs(dx) + abs(dy)
                if manh <= 4 and abs(dz) <= 2 - (manh // 3):
                    if manh == 0:
                        col = pal["jade_3"]
                    elif manh == 1:
                        col = pal["gold_5"]
                    elif (dx + dy) % 2 == 0:
                        col = pal["red_4"] if dx - dy < 1 else pal["red_2"]
                    else:
                        col = pal["red_3"]
                    canvas.set(anchor_x + dx, knot_y + dy, anchor_z + dz, col)

    cap_y = knot_y - 6
    for dy in range(-2, 3):
        rad = 1.6 + max(0.0, -dy) * 0.45
        for dx in range(-3, 4):
            for dz in range(-3, 4):
                if dx * dx + dz * dz <= rad * rad:
                    col = pal["gold_6"] if dx < 0 and dy >= 0 else pal["gold_4"] if dx <= 0 else pal["gold_2"]
                    canvas.set(anchor_x + dx, cap_y + dy, anchor_z + dz, col)

    strand_specs = [
        (-1.8, -0.8, 22, 0.0),
        (-0.9, 0.9, 25, 0.4),
        (0.0, 0.0, 27, 0.8),
        (0.9, -0.9, 25, 1.2),
        (1.8, 0.7, 23, 1.6),
        (-0.4, -1.5, 21, 0.6),
        (0.5, 1.5, 21, 1.1),
    ]
    for sx_off, sz_off, slen, phase in strand_specs:
        prev_pt = (
            int(round(anchor_x + sx_off * 0.6)),
            cap_y - 1,
            int(round(anchor_z + sz_off * 0.6)),
        )
        for step in range(0, slen):
            f = step / float(max(1, slen - 1))
            sway_x = -2.0 * (f ** 1.5) + 0.45 * math.sin(f * 4.5 + phase)
            sway_z = 0.55 * math.sin(f * 3.8 + phase)
            px = int(round(anchor_x + sx_off * (0.65 + 0.55 * f) + sway_x))
            py = cap_y - 2 - step
            pz = int(round(anchor_z + sz_off * (0.65 + 0.45 * f) + sway_z))
            if f > 0.84:
                col = pal["gold_5"] if int(step) % 2 == 0 else pal["red_4"]
            elif sx_off < 0:
                col = pal["red_4"] if f < 0.5 else pal["red_3"]
            else:
                col = pal["red_3"] if f < 0.55 else pal["red_1"]
            canvas.line_3d(prev_pt, (px, py, pz), col)
            prev_pt = (px, py, pz)

    # PART 3: Straight Octagonal Silk-Wrapped Hilt (s in [1, 38])
    canvas.set_part("hilt")
    for step_s in range(4, 152):
        s = step_s * 0.25
        waist = 1.0 - 0.08 * math.sin(((s - 1.0) / 37.0) * math.pi)
        half_n = 3.55 * waist
        half_t = 2.75 * waist
        is_collar = (1.0 <= s <= 3.6) or (34.4 <= s <= 37.8) or (17.5 <= s <= 21.0)
        if is_collar:
            half_n += 0.35
            half_t += 0.32

        for step_n in range(-18, 19):
            n = step_n * 0.25
            for step_t in range(-15, 16):
                t = step_t * 0.25
                an = abs(n) / half_n
                at = abs(t) / half_t
                if an > 1.0 or at > 1.0 or (an + at) > 1.44:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)
                rivet_d = math.hypot(s - 19.25, n)
                if rivet_d <= 1.75 and abs(t) >= half_t - 0.85:
                    if rivet_d <= 0.65:
                        col = pal["jade_4"]
                    elif rivet_d <= 1.2:
                        col = pal["gold_6"]
                    else:
                        col = pal["gold_3"]
                elif is_collar:
                    if (1.8 <= s <= 2.8) or (35.4 <= s <= 36.8) or (18.4 <= s <= 20.1):
                        col = pal["gold_5"] if n > 0.6 else pal["gold_4"] if n > -1.2 else pal["gold_2"]
                    else:
                        col = pal["gold_6"] if n > 1.4 else pal["gold_3"] if n > -1.5 else pal["gold_1"]
                else:
                    wrap_phase = (s * 0.95 + abs(n) * 0.65) % 4.0
                    ridge = abs(wrap_phase - 2.0)
                    if ridge < 0.35:
                        col = pal["lac_0"]
                    elif abs(n) < 0.55 and (int(round(s)) % 4 == 0):
                        col = pal["gold_3"]
                    else:
                        if n > 1.8:
                            col = pal["lac_4"] if ridge > 1.2 else pal["lac_3"]
                        elif n > -0.8:
                            col = pal["lac_3"] if ridge > 1.1 else pal["lac_2"]
                        else:
                            col = pal["lac_1"]
                canvas.set(wx, wy, wz, col)

    # PART 4: Tang 4-Lobed Begonia-Cloud Guard (s in [38, 43.2])
    canvas.set_part("guard")
    guard_s0, guard_s1 = 38.0, 43.2
    guard_mid = 0.5 * (guard_s0 + guard_s1)
    for step_s in range(int(guard_s0 * 4), int(guard_s1 * 4) + 1):
        s = step_s * 0.25
        ds_norm = abs(s - guard_mid) / (0.5 * (guard_s1 - guard_s0))
        for step_n in range(-36, 37):
            n = step_n * 0.25
            for step_t in range(-28, 29):
                t = step_t * 0.25
                ang = math.atan2(t, n)
                lobe = 1.0 + 0.14 * math.cos(4.0 * ang) + 0.06 * math.cos(2.0 * ang)
                rn = n / (7.9 * lobe)
                rt = t / (5.6 * lobe)
                rad = math.hypot(rn, rt)
                max_rad = 1.0 - 0.10 * (ds_norm ** 2)
                if rad > max_rad:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)
                if rad > 0.80:
                    if n > 2.5:
                        col = pal["gold_6"]
                    elif n > -1.0:
                        col = pal["gold_4"]
                    else:
                        col = pal["gold_2"]
                elif rad > 0.62 and ds_norm > 0.45:
                    col = pal["red_4"] if n > 0.5 else pal["red_2"]
                elif (
                    (abs(n) > 4.2 and abs(t) < 1.3 and ds_norm > 0.55)
                    or (abs(t) > 3.0 and abs(n) < 1.1 and ds_norm > 0.55)
                ):
                    col = pal["jade_4"] if n > 0 else pal["jade_3"]
                else:
                    col = pal["gold_5"] if n > 1.5 else pal["gold_3"] if n > -2.0 else pal["gold_1"]
                canvas.set(wx, wy, wz, col)

    # PART 5: Gilt-Bronze Swallowing-Mouth Collar (s in [43.2, 55.2])
    canvas.set_part("tunkou")
    for step_s in range(173, 222):
        s = step_s * 0.25
        u = (s - 43.2) / 12.0
        half_n = 4.65 - 0.55 * u
        half_t = 2.75 - 0.45 * u
        for step_n in range(-22, 23):
            n = step_n * 0.25
            mouth_cut = 0.80 + 0.20 * math.cos((n / max(1.0, half_n)) * math.pi * 1.4)
            if u > mouth_cut:
                continue
            for step_t in range(-14, 15):
                t = step_t * 0.25
                an = abs(n) / half_n
                at = abs(t) / half_t
                if an > 1.0 or at > 1.0 or (an + at) > 1.55:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)
                eye_d = math.hypot(s - 49.0, abs(n) - 1.75)
                if eye_d <= 0.95 and abs(t) >= half_t - 0.75:
                    col = pal["jade_4"] if eye_d < 0.48 else pal["jade_2"]
                elif abs(s - 45.2) < 0.65 or abs(u - mouth_cut) < 0.09:
                    col = pal["gold_6"] if n > 0.8 else pal["gold_4"] if n > -1.2 else pal["gold_1"]
                elif abs(n) < 0.65 and 46.5 <= s <= 52.5:
                    col = pal["gold_5"]
                elif (abs(s - 47.2) < 0.45 or abs(s - 51.0) < 0.45) and abs(n) > 1.0:
                    col = pal["gold_1"]
                else:
                    col = pal["gold_4"] if n > 0.5 else pal["gold_3"] if n > -1.5 else pal["gold_1"]
                canvas.set(wx, wy, wz, col)

    # PART 6: Straight Pattern-Welded Tang Blade (s in [52, 192])
    canvas.set_part("blade")
    blade_s0 = 52.0
    blade_s1 = 192.0
    tip_start = 166.0

    for step_s in range(int(blade_s0 * 4), int(blade_s1 * 4) + 1):
        s = step_s * 0.25
        u = (s - blade_s0) / (blade_s1 - blade_s0)

        spine_n = 4.35 - 0.65 * u
        if s <= tip_start:
            edge_n = -4.35 + 0.72 * (u / ((tip_start - blade_s0) / (blade_s1 - blade_s0)))
        else:
            tf = (s - tip_start) / (blade_s1 - tip_start)
            base_edge = -3.63
            edge_n = base_edge + (spine_n - base_edge) * (tf ** 0.92)

        ridge_n = edge_n + 0.62 * (spine_n - edge_n)
        max_half_t = (1.92 - 0.58 * u) * (1.0 - 0.65 * max(0.0, (s - tip_start) / (blade_s1 - tip_start)))
        max_half_t = max(0.55, max_half_t)

        n_min_step = int(math.floor(edge_n * 4))
        n_max_step = int(math.ceil(spine_n * 4))
        for step_n in range(n_min_step, n_max_step + 1):
            n = step_n * 0.25
            if n < edge_n or n > spine_n:
                continue

            if n >= ridge_n:
                frac = (spine_n - n) / max(0.25, spine_n - ridge_n)
                local_t = max_half_t * (0.72 + 0.28 * frac)
            else:
                frac = (n - edge_n) / max(0.25, ridge_n - edge_n)
                local_t = max_half_t * (0.28 + 0.72 * (frac ** 0.85))

            in_fuller_upper = (59.0 <= s <= 152.0) and (abs(n - (ridge_n + 0.48)) <= 0.34)
            in_fuller_lower = (63.0 <= s <= 138.0) and (abs(n - (ridge_n - 0.52)) <= 0.28)
            if in_fuller_upper or in_fuller_lower:
                local_t = max(0.42, local_t - 0.46)

            t_lim = int(math.ceil(local_t * 4))
            for step_t in range(-t_lim, t_lim + 1):
                t = step_t * 0.25
                if abs(t) > local_t:
                    continue
                wx, wy, wz = _to_world(origin_x, origin_y, center_z, cos_a, sin_a, s, n, t)

                scroll_wave = ridge_n + 0.55 * math.sin((s - 57.0) * 0.42)
                is_inlay = (
                    (57.0 <= s <= 94.0)
                    and abs(t) >= local_t - 0.48
                    and (
                        abs(n - scroll_wave) < 0.34
                        or (
                            abs((s - 57.0) % 7.5 - 3.75) < 0.42
                            and abs(n - (ridge_n - 0.55 * math.sin((s - 57.0) * 0.42))) < 0.48
                        )
                    )
                )
                dist_from_edge = n - edge_n
                dist_from_spine = spine_n - n

                if is_inlay:
                    col = pal["gold_6"] if ((int(s) % 3) == 0) else pal["gold_5"] if n >= ridge_n else pal["gold_4"]
                elif dist_from_edge <= 0.62:
                    col = pal["steel_7"] if (s > tip_start - 4.0 or dist_from_edge <= 0.28) else pal["steel_6"]
                elif dist_from_edge <= 1.38:
                    quench_wiggle = 0.24 * math.sin(s * 0.52) + 0.14 * math.cos(s * 1.13)
                    col = pal["steel_6"] if (dist_from_edge + quench_wiggle < 1.05) else pal["steel_5"]
                elif in_fuller_upper or in_fuller_lower:
                    col = pal["steel_0"] if abs(t) >= local_t - 0.35 else pal["steel_1"]
                elif abs(n - ridge_n) <= 0.36:
                    col = pal["steel_6"] if u > 0.55 else pal["steel_5"]
                elif dist_from_spine <= 0.42:
                    col = pal["steel_4"]
                else:
                    ripple = math.sin(s * 0.46 + n * 1.65) + 0.55 * math.cos(s * 0.88 - n * 1.2)
                    if n >= ridge_n:
                        col = pal["steel_4"] if ripple > 0.25 else pal["steel_3"] if ripple > -0.45 else pal["steel_2"]
                    else:
                        col = pal["steel_5"] if ripple > 0.4 else pal["steel_4"] if ripple > -0.3 else pal["steel_3"]
                canvas.set(wx, wy, wz, col)

    # PART 7: Black-Lacquer Twin-Ring Tang Scabbard
    if include_scabbard:
        canvas.set_part("scabbard")
        scab_ang = math.radians(10.0)
        sc_cos = math.cos(scab_ang)
        sc_sin = math.sin(scab_ang)
        sc_ox = 66.0
        sc_oy = 22.0
        sc_cz = 22.5
        scab_len = 136.0

        for step_s in range(0, int(scab_len * 4) + 1):
            s = step_s * 0.25
            u = s / scab_len
            half_n = 4.35 - 0.55 * u
            half_t = 2.65 - 0.30 * u
            is_locket = s <= 9.5
            is_band1 = 27.0 <= s <= 35.5
            is_band2 = 76.0 <= s <= 84.5
            is_chape = s >= scab_len - 13.0
            is_gilt_fitting = is_locket or is_band1 or is_band2 or is_chape
            if is_gilt_fitting:
                half_n += 0.38
                half_t += 0.32

            for step_n in range(-22, 23):
                n = step_n * 0.25
                for step_t in range(-15, 16):
                    t = step_t * 0.25
                    an = abs(n) / half_n
                    at = abs(t) / half_t
                    if an > 1.0 or at > 1.0 or (an + at) > 1.48:
                        continue
                    if s < 1.2 and an < 0.65 and at < 0.52:
                        continue
                    wx, wy, wz = _to_world(sc_ox, sc_oy, sc_cz, sc_cos, sc_sin, s, n, t)
                    if is_gilt_fitting:
                        band_center = 31.25 if is_band1 else 80.25 if is_band2 else (scab_len - 6.5) if is_chape else -100.0
                        stud_d = math.hypot(s - band_center, n)
                        if stud_d <= 1.35 and abs(t) >= half_t - 0.75:
                            col = pal["jade_4"] if stud_d < 0.6 else pal["jade_3"]
                        elif abs(n) > half_n - 0.85:
                            col = pal["gold_6"] if n > 0 else pal["gold_2"]
                        else:
                            col = pal["gold_5"] if n > 1.2 else pal["gold_4"] if n > -1.0 else pal["gold_2"]
                    else:
                        if abs(n - (half_n - 1.05)) < 0.40 or abs(n + (half_n - 1.05)) < 0.40:
                            col = pal["red_3"] if (int(s) % 5 != 0) else pal["gold_4"]
                        elif abs(n) < 0.38 and (int(s) % 6 in (0, 1)):
                            col = pal["gold_3"]
                        else:
                            if n > 2.2:
                                col = pal["lac_4"]
                            elif n > 0.0:
                                col = pal["lac_2"]
                            elif n > -2.4:
                                col = pal["lac_1"]
                            else:
                                col = pal["lac_0"]
                    canvas.set(wx, wy, wz, col)

        for ear_s in (31.25, 80.25):
            for step_s in range(int((ear_s - 3.0) * 4), int((ear_s + 3.0) * 4) + 1):
                s = step_s * 0.25
                for step_n in range(16, 36):
                    n = step_n * 0.25
                    arch_d = math.hypot((s - ear_s) / 1.5, (n - 6.2) / 1.4)
                    outer_d = math.hypot((s - ear_s) / 2.9, (n - 5.6) / 3.0)
                    if outer_d > 1.0 or arch_d < 1.0:
                        continue
                    for step_t in range(-6, 7):
                        t = step_t * 0.25
                        if abs(t) > 1.25:
                            continue
                        wx, wy, wz = _to_world(sc_ox, sc_oy, sc_cz, sc_cos, sc_sin, s, n, t)
                        col = pal["gold_6"] if n > 7.2 else pal["gold_4"] if n > 5.4 else pal["gold_2"]
                        canvas.set(wx, wy, wz, col)

            ring_ax, ring_ay, ring_az = _to_world(sc_ox, sc_oy, sc_cz, sc_cos, sc_sin, ear_s, 6.2, 0.0)
            for ang_deg in range(0, 360, 6):
                ar = math.radians(ang_deg)
                rx = ring_ax + 3.2 * math.cos(ar)
                ry = ring_ay - 2.6 + 3.2 * math.sin(ar)
                rz = ring_az + 2.3 + 1.2 * math.sin(ar)
                col = pal["gold_6"] if math.sin(ar) > 0.35 else pal["gold_4"] if math.sin(ar) > -0.4 else pal["gold_2"]
                canvas.sphere(int(round(rx)), int(round(ry)), int(round(rz)), 0.85, col)

    # OPTIONAL DISPLAY BASE: Carved Zitan Sandalwood & Gilt Tang Sword Rack
    if include_stand:
        canvas.set_part("stand")
        canvas.box(64, 0, 11, 154, 2, 27, pal["wood_0"])
        canvas.box(66, 3, 12, 152, 4, 26, pal["gold_3"])
        canvas.box(66, 4, 12, 152, 4, 26, pal["gold_5"])
        canvas.box(68, 5, 13, 150, 7, 25, pal["wood_2"])
        # Two vertical zitan pillars behind the scabbard, with forward gilt cradles supporting the scabbard cleanly!
        for px, top_y, scab_y in ((86, 72, 20), (134, 105, 29)):
            canvas.box(px - 2, 7, 15, px + 2, top_y, 18, pal["wood_1"])
            canvas.box(px - 1, 7, 16, px + 1, top_y, 17, pal["wood_2"])
            # Pillar base collar
            canvas.box(px - 3, 10, 14, px + 3, 12, 19, pal["gold_4"])
            # Forward gilt arm cradling the black-lacquer scabbard cleanly underneath (zero clipping!)
            canvas.box(px - 2, scab_y - 3, 18, px + 2, scab_y - 1, 25, pal["gold_3"])
            canvas.box(px - 2, scab_y - 1, 19, px + 2, scab_y - 1, 25, pal["gold_5"])
            canvas.box(px - 2, scab_y, 25, px + 2, scab_y + 3, 26, pal["gold_5"])
            # Upper cradle supporting the unsheathed Tang blade
            canvas.box(px - 3, top_y - 3, 14, px + 3, top_y, 19, pal["gold_5"])
            canvas.box(px - 3, top_y + 1, 14, px - 2, top_y + 4, 19, pal["gold_4"])
            canvas.box(px + 2, top_y + 1, 14, px + 3, top_y + 4, 19, pal["gold_4"])

    return canvas


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Build the original PPPixel V5 Hi-Bit Tang Dao (.vox + 7-part exploded manifest)."
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=Path("/tmp/pppixel_tang_dao"),
        help="Output directory for assembled .vox and exploded parts",
    )
    parser.add_argument(
        "--no-stand",
        action="store_true",
        help="Omit the zitan sandalwood display stand from the assembled .vox",
    )
    parser.add_argument(
        "--explode",
        action="store_true",
        help="Also export 7 individual part .vox files and manifest.json for exploded-view rendering",
    )
    args = parser.parse_args()
    args.out_dir.mkdir(parents=True, exist_ok=True)

    hero = build_tang_dao(include_stand=not args.no_stand, include_scabbard=True)
    hero_path = args.out_dir / "qingluan_tang_dao.vox"
    hero.save(hero_path)
    print(f"wrote {hero_path} ({len(hero._voxels)} voxels)")

    sword_only = build_tang_dao(include_stand=False, include_scabbard=False)
    sword_only_path = args.out_dir / "qingluan_tang_dao_blade_only.vox"
    sword_only.save(sword_only_path)
    print(f"wrote {sword_only_path} ({len(sword_only._voxels)} voxels)")

    if args.explode:
        explode_canvas = build_tang_dao(include_stand=False, include_scabbard=True)
        ax_x, ax_y = math.cos(math.radians(34.0)), math.sin(math.radians(34.0))
        explode_vecs = {
            "blade": (0.85 * ax_x, 0.85 * ax_y, 0.0),
            "tunkou": (0.28 * ax_x, 0.28 * ax_y, 0.0),
            "guard": (-0.18 * ax_x, -0.18 * ax_y, 0.0),
            "hilt": (-0.72 * ax_x, -0.72 * ax_y, 0.0),
            "pommel": (-1.28 * ax_x, -1.28 * ax_y, 0.0),
            "tassel": (-1.58 * ax_x, -1.58 * ax_y - 0.55, 0.0),
            "scabbard": (0.25, -0.95, 0.35),
        }
        manifest = explode_canvas.export_exploded_parts(
            args.out_dir / "tang_dao_parts",
            explode_vecs=explode_vecs,
            voxel_size=0.028,
            exclude_parts=("stand",),
        )
        print(f"wrote {manifest}")


if __name__ == "__main__":
    main()

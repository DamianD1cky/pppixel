#!/usr/bin/env python3
"""PPPixel V5 AI Prop Workshop Primitive Kit (zero-dependency Python 3 stdlib).

Provides reusable high-detail Hi-Bit voxel primitives, curated hue-shifted 5-8 tone
material ramps, angled LocalFrame math, and multi-part exploded-view `.vox` +
`manifest.json` export compatible with `pppixel render vox-preview --explode-manifest`.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import math
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Dict, Iterator, List, Optional, Sequence, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from vox_builder import VoxCanvas

# Curated Hi-Bit hue-shifted material ramps: list of (hex_rgb, emit, flux)
PALETTE_PRESETS: Dict[str, List[Tuple[str, float, float]]] = {
    "damascus_steel": [
        ("#101521", 0.0, 1.0),
        ("#1b2438", 0.0, 1.0),
        ("#2d3c59", 0.0, 1.0),
        ("#455b80", 0.0, 1.0),
        ("#6a86ad", 0.0, 1.0),
        ("#9eb9d9", 0.0, 1.0),
        ("#dcecff", 0.0, 1.0),
        ("#f7fbff", 0.18, 1.15),
    ],
    "violet_steel": [
        ("#141022", 0.0, 1.0),
        ("#241b3d", 0.0, 1.0),
        ("#3b2f63", 0.0, 1.0),
        ("#5a4d8c", 0.0, 1.0),
        ("#8479b8", 0.0, 1.0),
        ("#b9b4e3", 0.0, 1.0),
        ("#eef0ff", 0.18, 1.15),
    ],
    "imperial_gilt": [
        ("#361b09", 0.0, 1.0),
        ("#5c3010", 0.0, 1.0),
        ("#8d5016", 0.0, 1.0),
        ("#c27b1f", 0.0, 1.0),
        ("#e8a832", 0.0, 1.0),
        ("#fad464", 0.0, 1.0),
        ("#fff4ba", 0.22, 1.25),
    ],
    "kingfisher_jade": [
        ("#0a2e30", 0.0, 1.0),
        ("#12575c", 0.0, 1.0),
        ("#1e8f8c", 0.0, 1.0),
        ("#43c9bd", 0.0, 1.0),
        ("#a2f7eb", 0.35, 1.35),
    ],
    "cinnabar_silk": [
        ("#2b070a", 0.0, 1.0),
        ("#570f15", 0.0, 1.0),
        ("#8c1920", 0.0, 1.0),
        ("#c4282c", 0.0, 1.0),
        ("#eb4c42", 0.0, 1.0),
        ("#ff8e78", 0.0, 1.0),
    ],
    "obsidian_lacquer": [
        ("#0c0e17", 0.0, 1.0),
        ("#161a29", 0.0, 1.0),
        ("#22283d", 0.0, 1.0),
        ("#343e5c", 0.0, 1.0),
        ("#526187", 0.0, 1.0),
    ],
    "zitan_wood": [
        ("#1a0c0a", 0.0, 1.0),
        ("#301713", 0.0, 1.0),
        ("#4d261e", 0.0, 1.0),
        ("#6e392d", 0.0, 1.0),
        ("#945542", 0.0, 1.0),
    ],
    "arcane_crystal": [
        ("#101b3d", 0.0, 1.0),
        ("#1b3f7a", 0.0, 1.0),
        ("#2c77ba", 0.0, 1.0),
        ("#5dc2f2", 0.40, 1.40),
        ("#d1f7ff", 0.78, 1.85),
    ],
    "tactical_amber": [
        ("#3b1d07", 0.0, 1.0),
        ("#6b360b", 0.0, 1.0),
        ("#a85911", 0.0, 1.0),
        ("#de871a", 0.0, 1.0),
        ("#f7b731", 0.0, 1.0),
        ("#ffe48a", 0.16, 1.15),
    ],
    "gunmetal": [
        ("#0d1016", 0.0, 1.0),
        ("#1a1f2b", 0.0, 1.0),
        ("#2c3446", 0.0, 1.0),
        ("#455068", 0.0, 1.0),
        ("#687694", 0.0, 1.0),
        ("#98a8c7", 0.0, 1.0),
    ],
}


@dataclass(frozen=True)
class LocalFrame:
    """2D-rotated local coordinate frame (s=along axis, n=perpendicular up, t=depth Z)."""

    origin_x: float
    origin_y: float
    center_z: float
    angle_deg: float = 0.0

    @property
    def cos_a(self) -> float:
        return math.cos(math.radians(self.angle_deg))

    @property
    def sin_a(self) -> float:
        return math.sin(math.radians(self.angle_deg))

    def axis_xy(self) -> Tuple[float, float]:
        return (self.cos_a, self.sin_a)

    def to_world(self, s: float, n: float, t: float) -> Tuple[int, int, int]:
        ca = self.cos_a
        sa = self.sin_a
        wx = self.origin_x + s * ca - n * sa
        wy = self.origin_y + s * sa + n * ca
        wz = self.center_z + t
        return (int(round(wx)), int(round(wy)), int(round(wz)))


class PartVoxCanvas(VoxCanvas):
    """Part-aware VoxCanvas with built-in palette presets and exploded manifest export."""

    def __init__(self, width: int, height: int, depth: int) -> None:
        super().__init__(width, height, depth)
        self._current_part = "main"
        self._part_map: Dict[Tuple[int, int, int], str] = {}

    def set_part(self, name: str) -> None:
        self._current_part = str(name)

    @contextlib.contextmanager
    def part(self, name: str) -> Iterator[None]:
        previous = self._current_part
        self._current_part = str(name)
        try:
            yield
        finally:
            self._current_part = previous

    def register_preset(self, preset_name: str) -> List[int]:
        if preset_name not in PALETTE_PRESETS:
            valid = ", ".join(sorted(PALETTE_PRESETS))
            raise KeyError(f"unknown palette preset '{preset_name}' (valid: {valid})")
        indices: List[int] = []
        for hex_rgb, emit, flux in PALETTE_PRESETS[preset_name]:
            indices.append(self.add_hex(hex_rgb, emit=emit, flux=flux))
        return indices

    def register_presets(self, *preset_names: str) -> Dict[str, List[int]]:
        return {name: self.register_preset(name) for name in preset_names}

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
                    self.set(x, y, z, color)

    def sphere(self, cx: int, cy: int, cz: int, radius: float, color: int) -> None:
        rad = max(0.0, float(radius))
        r_int = int(math.ceil(rad))
        r2 = rad * rad
        for dy in range(-r_int, r_int + 1):
            for dz in range(-r_int, r_int + 1):
                for dx in range(-r_int, r_int + 1):
                    if dx * dx + dy * dy + dz * dz <= r2:
                        self.set(cx + dx, cy + dy, cz + dz, color)

    def capsule(
        self,
        p0: Tuple[float, float, float],
        p1: Tuple[float, float, float],
        radius: float,
        color: int,
    ) -> None:
        dx = p1[0] - p0[0]
        dy = p1[1] - p0[1]
        dz = p1[2] - p0[2]
        steps = max(1, int(math.ceil(math.sqrt(dx * dx + dy * dy + dz * dz) * 2.0)))
        for idx in range(steps + 1):
            frac = idx / float(steps)
            cx = int(round(p0[0] + dx * frac))
            cy = int(round(p0[1] + dy * frac))
            cz = int(round(p0[2] + dz * frac))
            self.sphere(cx, cy, cz, radius, color)

    def part_names(self) -> List[str]:
        return sorted(set(self._part_map.values()))

    def export_exploded_parts(
        self,
        out_dir: str | Path,
        explode_vecs: Dict[str, Tuple[float, float, float]],
        *,
        voxel_size: float = 0.032,
        exclude_parts: Sequence[str] = (),
    ) -> Path:
        """Exports each tagged part as an individual `.vox` plus a `manifest.json`."""
        target_dir = Path(out_dir)
        target_dir.mkdir(parents=True, exist_ok=True)
        excluded = set(exclude_parts)

        grouped: Dict[str, List[Tuple[int, int, int, int]]] = {}
        for (x, y, z), col in self._voxels.items():
            pname = self._part_map.get((x, y, z), "main")
            if pname in excluded:
                continue
            grouped.setdefault(pname, []).append((x, y, z, col))

        if not grouped:
            raise ValueError("no tagged parts available for exploded export")

        all_pts = [pt for pts in grouped.values() for pt in pts]
        p_min_x = min(pt[0] for pt in all_pts)
        p_max_x = max(pt[0] for pt in all_pts)
        p_min_y = min(pt[1] for pt in all_pts)
        p_min_z = min(pt[2] for pt in all_pts)
        p_max_z = max(pt[2] for pt in all_pts)
        parent_cx = 0.5 * (p_min_x + p_max_x + 1.0)
        parent_cz = 0.5 * (p_min_z + p_max_z + 1.0)

        manifest_parts = []
        for idx, (pname, pts) in enumerate(sorted(grouped.items()), start=1):
            min_x = min(pt[0] for pt in pts)
            max_x = max(pt[0] for pt in pts)
            min_y = min(pt[1] for pt in pts)
            max_y = max(pt[1] for pt in pts)
            min_z = min(pt[2] for pt in pts)
            max_z = max(pt[2] for pt in pts)
            sub = VoxCanvas(max_x - min_x + 1, max_y - min_y + 1, max_z - min_z + 1)
            sub._palette = list(self._palette)
            sub._next_color = self._next_color
            sub._emissive = dict(self._emissive)
            for (x, y, z, col) in pts:
                sub.set(x - min_x, y - min_y, z - min_z, col)

            fname = f"{idx:02d}_{pname}.vox"
            sub.save(target_dir / fname)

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

        manifest_path = target_dir / "manifest.json"
        manifest_path.write_text(
            json.dumps({"voxel_size": voxel_size, "parts": manifest_parts}, indent=2),
            encoding="utf-8",
        )
        return manifest_path


def _ramp_pick(ramp: Sequence[int], frac: float) -> int:
    clamped = max(0.0, min(1.0, float(frac)))
    idx = int(round(clamped * (len(ramp) - 1)))
    return ramp[idx]


def sweep_blade(
    canvas: PartVoxCanvas,
    frame: LocalFrame,
    *,
    s0: float,
    s1: float,
    half_width: float = 4.2,
    taper: float = 0.16,
    half_thickness: float = 1.85,
    tip_length: float = 24.0,
    double_edged: bool = False,
    curve_amp: float = 0.0,
    fullers: int = 2,
    inlay_range: Optional[Tuple[float, float]] = None,
    steel_ramp: Sequence[int],
    inlay_ramp: Optional[Sequence[int]] = None,
) -> None:
    """Procedural Hi-Bit sword/blade sweep (straight Tang Dao, curved Katana, or double-edged Jian)."""
    length = max(1.0, s1 - s0)
    tip_start = max(s0 + 1.0, s1 - tip_length)

    for step_s in range(int(s0 * 4), int(s1 * 4) + 1):
        s = step_s * 0.25
        u = (s - s0) / length
        curve_offset = curve_amp * (u * u)

        if double_edged:
            if s <= tip_start:
                hw = half_width * (1.0 - taper * u)
            else:
                tf = (s - tip_start) / max(0.5, s1 - tip_start)
                hw = half_width * (1.0 - taper * ((tip_start - s0) / length)) * max(0.05, 1.0 - tf ** 1.15)
            top_n = curve_offset + hw
            bot_n = curve_offset - hw
            ridge_n = curve_offset
        else:
            top_n = curve_offset + half_width * (1.0 - taper * u)
            if s <= tip_start:
                bot_n = curve_offset - half_width * (1.0 - taper * u)
            else:
                tf = (s - tip_start) / max(0.5, s1 - tip_start)
                base_bot = curve_offset - half_width * (1.0 - taper * ((tip_start - s0) / length))
                bot_n = base_bot + (top_n - base_bot) * (tf ** 0.92)
            ridge_n = bot_n + 0.62 * (top_n - bot_n)

        tip_taper = 1.0 - 0.64 * max(0.0, (s - tip_start) / max(0.5, s1 - tip_start))
        max_t = max(0.52, half_thickness * (1.0 - 0.28 * u) * tip_taper)

        for step_n in range(int(math.floor(bot_n * 4)), int(math.ceil(top_n * 4)) + 1):
            n = step_n * 0.25
            if n < bot_n or n > top_n:
                continue

            if double_edged:
                frac = 1.0 - abs(n - ridge_n) / max(0.25, 0.5 * (top_n - bot_n))
                local_t = max_t * (0.26 + 0.74 * max(0.0, frac))
            elif n >= ridge_n:
                frac = (top_n - n) / max(0.25, top_n - ridge_n)
                local_t = max_t * (0.72 + 0.28 * frac)
            else:
                frac = (n - bot_n) / max(0.25, ridge_n - bot_n)
                local_t = max_t * (0.28 + 0.72 * (max(0.0, frac) ** 0.85))

            in_fuller = False
            if fullers >= 1 and (s0 + 6.0 <= s <= tip_start - 10.0):
                if double_edged:
                    in_fuller = abs(n - ridge_n) <= 0.45
                else:
                    in_fuller = abs(n - (ridge_n + 0.48)) <= 0.34 or (
                        fullers >= 2 and s <= tip_start - 22.0 and abs(n - (ridge_n - 0.52)) <= 0.28
                    )
            if in_fuller:
                local_t = max(0.45, local_t - 0.44)

            t_lim = int(math.ceil(local_t * 4))
            for step_t in range(-t_lim, t_lim + 1):
                t = step_t * 0.25
                if abs(t) > local_t:
                    continue
                wx, wy, wz = frame.to_world(s, n, t)

                is_inlay = False
                if inlay_range is not None and inlay_ramp is not None:
                    in_s0, in_s1 = inlay_range
                    if in_s0 <= s <= in_s1 and abs(t) >= local_t - 0.48:
                        wave = ridge_n + 0.55 * math.sin((s - in_s0) * 0.42)
                        if abs(n - wave) < 0.34:
                            is_inlay = True

                edge_dist = min(n - bot_n, top_n - n) if double_edged else (n - bot_n)
                if is_inlay and inlay_ramp is not None:
                    col = _ramp_pick(inlay_ramp, 0.95 if (int(s) % 3 == 0) else 0.72)
                elif edge_dist <= 0.62:
                    col = _ramp_pick(steel_ramp, 1.0 if (s > tip_start - 4.0 or edge_dist <= 0.28) else 0.86)
                elif edge_dist <= 1.32:
                    quench = 0.22 * math.sin(s * 0.52) + 0.14 * math.cos(s * 1.13)
                    col = _ramp_pick(steel_ramp, 0.85 if (edge_dist + quench < 1.02) else 0.70)
                elif in_fuller:
                    col = _ramp_pick(steel_ramp, 0.04 if abs(t) >= local_t - 0.35 else 0.16)
                elif abs(n - ridge_n) <= 0.36:
                    col = _ramp_pick(steel_ramp, 0.85 if u > 0.55 else 0.72)
                else:
                    ripple = math.sin(s * 0.46 + n * 1.65) + 0.55 * math.cos(s * 0.88 - n * 1.2)
                    base_v = 0.48 if n >= ridge_n else 0.60
                    col = _ramp_pick(steel_ramp, base_v + 0.14 * ripple)
                canvas.set(wx, wy, wz, col)


def build_lobed_guard(
    canvas: PartVoxCanvas,
    frame: LocalFrame,
    *,
    s0: float,
    s1: float,
    radius_n: float = 8.0,
    radius_t: float = 5.8,
    lobes: int = 4,
    lobe_amp: float = 0.14,
    metal_ramp: Sequence[int],
    accent_ramp: Optional[Sequence[int]] = None,
    gem_ramp: Optional[Sequence[int]] = None,
) -> None:
    """Sculpted multi-lobed sword guard / tsuba with beveled rim, recessed accent, and cardinal gems."""
    mid_s = 0.5 * (s0 + s1)
    half_s = max(0.5, 0.5 * (s1 - s0))
    for step_s in range(int(s0 * 4), int(s1 * 4) + 1):
        s = step_s * 0.25
        ds = abs(s - mid_s) / half_s
        for step_n in range(-int((radius_n + 2) * 4), int((radius_n + 2) * 4) + 1):
            n = step_n * 0.25
            for step_t in range(-int((radius_t + 2) * 4), int((radius_t + 2) * 4) + 1):
                t = step_t * 0.25
                ang = math.atan2(t, n)
                lobe_scale = 1.0 + lobe_amp * math.cos(lobes * ang)
                rad = math.hypot(n / (radius_n * lobe_scale), t / (radius_t * lobe_scale))
                if rad > 1.0 - 0.10 * (ds * ds):
                    continue
                wx, wy, wz = frame.to_world(s, n, t)
                shade = max(0.15, min(1.0, 0.55 + 0.35 * (n / max(1.0, radius_n))))
                if rad > 0.80:
                    col = _ramp_pick(metal_ramp, min(1.0, shade + 0.16))
                elif accent_ramp is not None and rad > 0.62 and ds > 0.45:
                    col = _ramp_pick(accent_ramp, shade)
                elif gem_ramp is not None and ds > 0.55 and (
                    (abs(n) > radius_n * 0.52 and abs(t) < 1.2)
                    or (abs(t) > radius_t * 0.52 and abs(n) < 1.1)
                ):
                    col = _ramp_pick(gem_ramp, 0.95 if n >= 0 else 0.72)
                else:
                    col = _ramp_pick(metal_ramp, shade * 0.85)
                canvas.set(wx, wy, wz, col)


def build_wrapped_hilt(
    canvas: PartVoxCanvas,
    frame: LocalFrame,
    *,
    s0: float,
    s1: float,
    half_n: float = 3.5,
    half_t: float = 2.7,
    wrap_ramp: Sequence[int],
    metal_ramp: Sequence[int],
    gem_ramp: Optional[Sequence[int]] = None,
) -> None:
    """Octagonal waisted hilt with silk cord wrap, gilt collars, and central jeweled rivet."""
    length = max(1.0, s1 - s0)
    mid_s = 0.5 * (s0 + s1)
    for step_s in range(int(s0 * 4), int(s1 * 4) + 1):
        s = step_s * 0.25
        u = (s - s0) / length
        waist = 1.0 - 0.08 * math.sin(u * math.pi)
        is_collar = (u < 0.08) or (u > 0.91) or (abs(s - mid_s) < 1.65)
        hn = half_n * waist + (0.35 if is_collar else 0.0)
        ht = half_t * waist + (0.32 if is_collar else 0.0)
        for step_n in range(-int((hn + 1) * 4), int((hn + 1) * 4) + 1):
            n = step_n * 0.25
            for step_t in range(-int((ht + 1) * 4), int((ht + 1) * 4) + 1):
                t = step_t * 0.25
                an = abs(n) / hn
                at = abs(t) / ht
                if an > 1.0 or at > 1.0 or (an + at) > 1.44:
                    continue
                wx, wy, wz = frame.to_world(s, n, t)
                rivet_d = math.hypot(s - mid_s, n)
                if gem_ramp is not None and rivet_d <= 1.65 and abs(t) >= ht - 0.85:
                    col = _ramp_pick(gem_ramp, 1.0) if rivet_d <= 0.65 else _ramp_pick(metal_ramp, 0.92 if rivet_d <= 1.15 else 0.55)
                elif is_collar:
                    col = _ramp_pick(metal_ramp, 0.55 + 0.32 * (n / max(1.0, hn)))
                else:
                    ridge = abs(((s * 0.95 + abs(n) * 0.65) % 4.0) - 2.0)
                    if ridge < 0.35:
                        col = _ramp_pick(wrap_ramp, 0.05)
                    elif abs(n) < 0.55 and (int(round(s)) % 4 == 0):
                        col = _ramp_pick(metal_ramp, 0.58)
                    else:
                        col = _ramp_pick(wrap_ramp, 0.45 + 0.32 * (n / max(1.0, hn)) + (0.14 if ridge > 1.15 else 0.0))
                canvas.set(wx, wy, wz, col)


def build_ring_pommel(
    canvas: PartVoxCanvas,
    frame: LocalFrame,
    *,
    center_s: float,
    outer_s: float = 8.0,
    outer_n: float = 6.0,
    inner_s: float = 5.0,
    inner_n: float = 3.4,
    half_t: float = 2.4,
    metal_ramp: Sequence[int],
    gem_ramp: Optional[Sequence[int]] = None,
) -> None:
    """Hollow oval ring pommel or staff halo with rounded torus cross-section."""
    for step_s in range(int((center_s - outer_s - 1) * 4), int((center_s + outer_s + 3) * 4) + 1):
        s = step_s * 0.25
        for step_n in range(-int((outer_n + 1) * 4), int((outer_n + 1) * 4) + 1):
            n = step_n * 0.25
            r_out = math.hypot((s - center_s) / outer_s, n / outer_n)
            r_in = math.hypot((s - center_s) / inner_s, n / inner_n)
            if r_out > 1.0 or r_in < 1.0:
                continue
            max_t = half_t * (0.68 + 0.32 * math.sqrt(max(0.0, 1.0 - ((r_out - 0.82) / 0.24) ** 2)))
            for step_t in range(-int(math.ceil(max_t * 4)), int(math.ceil(max_t * 4)) + 1):
                t = step_t * 0.25
                if abs(t) > max_t:
                    continue
                wx, wy, wz = frame.to_world(s, n, t)
                shade = 0.55 + 0.35 * (n / max(1.0, outer_n))
                if gem_ramp is not None and abs(s - (center_s + outer_s * 0.92)) < 0.9 and abs(n) < 1.1 and abs(t) >= max_t - 0.7:
                    col = _ramp_pick(gem_ramp, 0.95)
                elif r_out > 0.90 and abs(t) < 0.9:
                    col = _ramp_pick(metal_ramp, min(1.0, shade + 0.18))
                elif r_in < 1.14:
                    col = _ramp_pick(metal_ramp, max(0.12, shade - 0.28))
                else:
                    col = _ramp_pick(metal_ramp, shade)
                canvas.set(wx, wy, wz, col)


def build_tassel(
    canvas: PartVoxCanvas,
    anchor: Tuple[int, int, int],
    *,
    silk_ramp: Sequence[int],
    metal_ramp: Sequence[int],
    gem_ramp: Optional[Sequence[int]] = None,
    length: int = 24,
) -> None:
    """Zero-floating-voxel hanging silk knot + gilt bell cap + continuous swaying strands."""
    ax, ay, az = anchor
    prev_pt = (ax, ay + 1, az)
    for idx in range(1, 16):
        frac = idx / 15.0
        pt = (
            int(round(ax + 1.4 * math.sin(frac * math.pi))),
            int(round(ay + 1.0 - frac * 6.0)),
            int(round(az + 0.9 * math.cos(frac * math.pi))),
        )
        canvas.line_3d(prev_pt, pt, _ramp_pick(silk_ramp, 0.62))
        prev_pt = pt

    knot_y = ay - 7
    for dy in range(-3, 4):
        for dx in range(-3, 4):
            for dz in range(-2, 3):
                manh = abs(dx) + abs(dy)
                if manh <= 3 and abs(dz) <= 2 - (manh // 3):
                    if manh == 0 and gem_ramp is not None:
                        col = _ramp_pick(gem_ramp, 0.85)
                    elif manh == 1:
                        col = _ramp_pick(metal_ramp, 0.85)
                    else:
                        col = _ramp_pick(silk_ramp, 0.78 if (dx + dy) % 2 == 0 else 0.52)
                    canvas.set(ax + dx, knot_y + dy, az + dz, col)

    cap_y = knot_y - 5
    for dy in range(-2, 3):
        rad = 1.5 + max(0.0, -dy) * 0.42
        for dx in range(-3, 4):
            for dz in range(-3, 4):
                if dx * dx + dz * dz <= rad * rad:
                    col = _ramp_pick(metal_ramp, 0.92 if dx < 0 and dy >= 0 else 0.64 if dx <= 0 else 0.36)
                    canvas.set(ax + dx, cap_y + dy, az + dz, col)

    for sx_off, sz_off, phase in ((-1.4, -0.6, 0.0), (0.0, 0.0, 0.7), (1.4, 0.6, 1.4), (-0.5, 1.2, 0.4), (0.5, -1.2, 1.1)):
        prev_s = (int(round(ax + sx_off * 0.5)), cap_y - 1, int(round(az + sz_off * 0.5)))
        for step in range(length):
            f = step / float(max(1, length - 1))
            px = int(round(ax + sx_off * (0.65 + 0.5 * f) - 1.8 * (f ** 1.5) + 0.4 * math.sin(f * 4.5 + phase)))
            py = cap_y - 2 - step
            pz = int(round(az + sz_off * (0.65 + 0.45 * f) + 0.45 * math.sin(f * 3.8 + phase)))
            col = _ramp_pick(metal_ramp, 0.85) if (f > 0.86 and step % 2 == 0) else _ramp_pick(silk_ramp, 0.72 - 0.25 * f)
            canvas.line_3d(prev_s, (px, py, pz), col)
            prev_s = (px, py, pz)


def build_gem_core(
    canvas: PartVoxCanvas,
    center: Tuple[int, int, int],
    *,
    rx: float = 5.0,
    ry: float = 8.0,
    rz: float = 5.0,
    gem_ramp: Sequence[int],
) -> None:
    """Faceted octagonal crystal/gemstone core with bright emissive inner heart."""
    cx, cy, cz = center
    for dy in range(-int(math.ceil(ry)), int(math.ceil(ry)) + 1):
        for dz in range(-int(math.ceil(rz)), int(math.ceil(rz)) + 1):
            for dx in range(-int(math.ceil(rx)), int(math.ceil(rx)) + 1):
                dist = abs(dx) / rx + abs(dy) / ry + abs(dz) / rz
                if dist > 1.0:
                    continue
                shade = max(0.0, min(1.0, 1.05 - dist * 0.65 + 0.18 * (dy / max(1.0, ry))))
                canvas.set(cx + dx, cy + dy, cz + dz, _ramp_pick(gem_ramp, shade))


def build_demo_jian(out_dir: Path) -> Tuple[Path, Path]:
    """Self-test demo: generates an original 5-part 'Jade Cloud Jian' (青云玉剑) + exploded manifest."""
    canvas = PartVoxCanvas(210, 170, 30)
    pals = canvas.register_presets(
        "damascus_steel",
        "imperial_gilt",
        "kingfisher_jade",
        "obsidian_lacquer",
        "cinnabar_silk",
    )
    frame = LocalFrame(origin_x=42.0, origin_y=46.0, center_z=15.0, angle_deg=34.0)

    with canvas.part("pommel"):
        build_ring_pommel(
            canvas,
            frame,
            center_s=-9.5,
            metal_ramp=pals["imperial_gilt"],
            gem_ramp=pals["kingfisher_jade"],
        )
    with canvas.part("tassel"):
        anchor = frame.to_world(-16.0, -2.5, 0.0)
        build_tassel(
            canvas,
            anchor,
            silk_ramp=pals["cinnabar_silk"],
            metal_ramp=pals["imperial_gilt"],
            gem_ramp=pals["kingfisher_jade"],
        )
    with canvas.part("hilt"):
        build_wrapped_hilt(
            canvas,
            frame,
            s0=0.0,
            s1=34.0,
            wrap_ramp=pals["obsidian_lacquer"],
            metal_ramp=pals["imperial_gilt"],
            gem_ramp=pals["kingfisher_jade"],
        )
    with canvas.part("guard"):
        build_lobed_guard(
            canvas,
            frame,
            s0=34.0,
            s1=40.5,
            radius_n=10.0,
            radius_t=6.2,
            lobes=4,
            lobe_amp=0.18,
            metal_ramp=pals["imperial_gilt"],
            accent_ramp=pals["cinnabar_silk"],
            gem_ramp=pals["kingfisher_jade"],
        )
    with canvas.part("blade"):
        sweep_blade(
            canvas,
            frame,
            s0=40.0,
            s1=176.0,
            half_width=4.3,
            taper=0.22,
            half_thickness=1.9,
            tip_length=22.0,
            double_edged=True,
            fullers=1,
            inlay_range=(44.0, 82.0),
            steel_ramp=pals["damascus_steel"],
            inlay_ramp=pals["imperial_gilt"],
        )

    out_dir.mkdir(parents=True, exist_ok=True)
    vox_path = canvas.save(out_dir / "jade_cloud_jian.vox")
    ax_x, ax_y = frame.axis_xy()
    manifest_path = canvas.export_exploded_parts(
        out_dir / "parts",
        explode_vecs={
            "blade": (0.80 * ax_x, 0.80 * ax_y, 0.0),
            "guard": (0.05 * ax_x, 0.05 * ax_y, 0.0),
            "hilt": (-0.60 * ax_x, -0.60 * ax_y, 0.0),
            "pommel": (-1.20 * ax_x, -1.20 * ax_y, 0.0),
            "tassel": (-1.45 * ax_x, -1.45 * ax_y - 0.50, 0.0),
        },
        voxel_size=0.028,
    )
    return vox_path, manifest_path


def main() -> None:
    parser = argparse.ArgumentParser(description="PPPixel V5 AI Prop Workshop Primitive Kit")
    parser.add_argument(
        "--demo",
        type=Path,
        default=None,
        help="Export the built-in 5-part Jade Cloud Jian demo (.vox + exploded manifest) to this directory",
    )
    parser.add_argument(
        "--list-palettes",
        action="store_true",
        help="List all curated Hi-Bit palette presets",
    )
    args = parser.parse_args()
    if args.list_palettes:
        for name, swatches in sorted(PALETTE_PRESETS.items()):
            print(f"{name}: {len(swatches)} tones")
    if args.demo is not None:
        vox_path, manifest_path = build_demo_jian(args.demo)
        print(f"wrote {vox_path}")
        print(f"wrote {manifest_path}")
    if not args.list_palettes and args.demo is None:
        parser.print_help()


if __name__ == "__main__":
    main()

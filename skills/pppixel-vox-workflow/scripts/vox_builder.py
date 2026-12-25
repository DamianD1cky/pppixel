#!/usr/bin/env python3
"""Zero-dependency Python 3 stdlib MagicaVoxel v150 (.vox) builder for PPPixel V5.

Author voxels in intuitive Y-up right-handed coordinates:
  x in [0, width - 1]   : West -> East (Left -> Right when viewed from FRONT)
  y in [0, height - 1]  : Ground (0) -> Up (height - 1)
  z in [0, depth - 1]   : Back (0) -> Front (depth - 1, facing camera yaw = 0 deg)

When saved, coordinates are automatically converted into MagicaVoxel Z-up space
matching `crates/pppixel-gfx/src/vox_loader.rs` (`gx = vx, gy = vz, gz = -vy`),
with full `SIZE`, `XYZI`, `RGBA`, and optional `MATL` (`_emit` / `_flux`) chunks.
"""

from __future__ import annotations

import argparse
import math
import struct
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Tuple


class VoxCanvas:
    """Sparse Y-up voxel canvas that exports valid MagicaVoxel v150 `.vox` files."""

    def __init__(self, width: int, height: int, depth: int) -> None:
        if not (1 <= width <= 256 and 1 <= height <= 256 and 1 <= depth <= 256):
            raise ValueError("MagicaVoxel single-model dimensions must be in 1..=256 per axis")
        self.width = int(width)
        self.height = int(height)
        self.depth = int(depth)
        self._voxels: Dict[Tuple[int, int, int], int] = {}
        self._palette: List[Tuple[int, int, int, int]] = [(0, 0, 0, 255)] * 255
        self._next_color = 1
        self._emissive: Dict[int, Tuple[float, float]] = {}

    def add_color(
        self,
        r: int,
        g: int,
        b: int,
        a: int = 255,
        *,
        emit: float = 0.0,
        flux: float = 1.0,
    ) -> int:
        """Registers an RGBA8 swatch (returns 1-based palette index) and optional MATL emission."""
        if self._next_color > 255:
            raise ValueError("MagicaVoxel palette supports at most 255 colors (indices 1..=255)")
        idx = self._next_color
        self._next_color += 1
        self._palette[idx - 1] = (
            max(0, min(255, int(r))),
            max(0, min(255, int(g))),
            max(0, min(255, int(b))),
            max(0, min(255, int(a))),
        )
        if emit > 0.0:
            self._emissive[idx] = (max(0.05, min(1.0, float(emit))), max(0.5, min(5.0, float(flux))))
        return idx

    def add_hex(self, hex_rgb: str, *, emit: float = 0.0, flux: float = 1.0) -> int:
        clean = hex_rgb.strip().lstrip("#")
        if len(clean) != 6:
            raise ValueError(f"expected 6-digit hex RGB, got '{hex_rgb}'")
        return self.add_color(
            int(clean[0:2], 16),
            int(clean[2:4], 16),
            int(clean[4:6], 16),
            255,
            emit=emit,
            flux=flux,
        )

    def in_bounds(self, x: int, y: int, z: int) -> bool:
        return 0 <= x < self.width and 0 <= y < self.height and 0 <= z < self.depth

    def set(self, x: int, y: int, z: int, color: int) -> None:
        ix, iy, iz = int(x), int(y), int(z)
        if not self.in_bounds(ix, iy, iz):
            return
        if color <= 0:
            self._voxels.pop((ix, iy, iz), None)
        else:
            self._voxels[(ix, iy, iz)] = int(color)

    def get(self, x: int, y: int, z: int) -> int:
        return self._voxels.get((int(x), int(y), int(z)), 0)

    def carve(self, x0: int, y0: int, z0: int, x1: int, y1: int, z1: int) -> None:
        """Removes all voxels inside inclusive box `[x0..=x1, y0..=y1, z0..=z1]`."""
        self.box(x0, y0, z0, x1, y1, z1, 0)

    def box(self, x0: int, y0: int, z0: int, x1: int, y1: int, z1: int, color: int) -> None:
        """Fills inclusive box `[x0..=x1, y0..=y1, z0..=z1]`."""
        xa, xb = min(int(x0), int(x1)), max(int(x0), int(x1))
        ya, yb = min(int(y0), int(y1)), max(int(y0), int(y1))
        za, zb = min(int(z0), int(z1)), max(int(z0), int(z1))
        for y in range(max(0, ya), min(self.height - 1, yb) + 1):
            for z in range(max(0, za), min(self.depth - 1, zb) + 1):
                for x in range(max(0, xa), min(self.width - 1, xb) + 1):
                    if color <= 0:
                        self._voxels.pop((x, y, z), None)
                    else:
                        self._voxels[(x, y, z)] = color

    def hollow_box(
        self,
        x0: int,
        y0: int,
        z0: int,
        x1: int,
        y1: int,
        z1: int,
        color: int,
        thickness: int = 1,
        open_top: bool = False,
        open_bottom: bool = False,
    ) -> None:
        """Fills a shell of given wall thickness around `[x0..=x1, y0..=y1, z0..=z1]`."""
        self.box(x0, y0, z0, x1, y1, z1, color)
        t = max(1, int(thickness))
        ix0, ix1 = min(x0, x1) + t, max(x0, x1) - t
        iz0, iz1 = min(z0, z1) + t, max(z0, z1) - t
        iy0 = min(y0, y1) if open_bottom else min(y0, y1) + t
        iy1 = max(y0, y1) if open_top else max(y0, y1) - t
        if ix0 <= ix1 and iy0 <= iy1 and iz0 <= iz1:
            self.carve(ix0, iy0, iz0, ix1, iy1, iz1)

    def cylinder(
        self,
        cx: float,
        y0: int,
        cz: float,
        radius: float,
        y1: int,
        color: int,
        inner_radius: float = 0.0,
    ) -> None:
        """Fills a vertical cylinder (or hollow ring if `inner_radius > 0`)."""
        ya, yb = min(int(y0), int(y1)), max(int(y0), int(y1))
        r_out_sq = radius * radius
        r_in_sq = inner_radius * inner_radius
        xmin = max(0, int(math.floor(cx - radius - 1)))
        xmax = min(self.width - 1, int(math.ceil(cx + radius + 1)))
        zmin = max(0, int(math.floor(cz - radius - 1)))
        zmax = min(self.depth - 1, int(math.ceil(cz + radius + 1)))
        for y in range(max(0, ya), min(self.height - 1, yb) + 1):
            for z in range(zmin, zmax + 1):
                dz = (z + 0.5) - cz
                for x in range(xmin, xmax + 1):
                    dx = (x + 0.5) - cx
                    d2 = dx * dx + dz * dz
                    if r_in_sq <= d2 <= r_out_sq:
                        self.set(x, y, z, color)

    def cone(
        self,
        cx: float,
        y0: int,
        cz: float,
        r_bottom: float,
        r_top: float,
        y1: int,
        color: int,
    ) -> None:
        """Fills a tapered vertical cone/frustum from `y0` (`r_bottom`) to `y1` (`r_top`)."""
        ya, yb = min(int(y0), int(y1)), max(int(y0), int(y1))
        span = max(1, yb - ya)
        for y in range(max(0, ya), min(self.height - 1, yb) + 1):
            t = (y - ya) / span
            rad = r_bottom * (1.0 - t) + r_top * t
            if rad <= 0.0:
                continue
            self.cylinder(cx, y, cz, rad, y, color)

    def hip_roof(
        self,
        x0: int,
        y0: int,
        z0: int,
        x1: int,
        z1: int,
        height: int,
        color_main: int,
        color_edge: Optional[int] = None,
        color_ridge: Optional[int] = None,
    ) -> None:
        """Stepped pyramid/hipped roof tapering cleanly from `[x0..=x1, z0..=z1]` over `height` layers."""
        xa, xb = min(x0, x1), max(x0, x1)
        za, zb = min(z0, z1), max(z0, z1)
        edge_c = color_edge if color_edge is not None else color_main
        ridge_c = color_ridge if color_ridge is not None else edge_c
        span_x = (xb - xa) * 0.5
        span_z = (zb - za) * 0.5
        for layer in range(max(1, height)):
            frac = layer / max(1, height - 1) if height > 1 else 1.0
            inset_x = int(round(frac * max(0.0, span_x - 0.5)))
            inset_z = int(round(frac * max(0.0, span_z - 0.5)))
            lx0, lx1 = xa + inset_x, xb - inset_x
            lz0, lz1 = za + inset_z, zb - inset_z
            if lx0 > lx1 or lz0 > lz1:
                break
            y = y0 + layer
            is_top = layer == height - 1 or (lx1 - lx0 <= 2 and lz1 - lz0 <= 2)
            for z in range(lz0, lz1 + 1):
                for x in range(lx0, lx1 + 1):
                    on_border = x in (lx0, lx1) or z in (lz0, lz1)
                    if is_top:
                        c = ridge_c
                    elif on_border:
                        c = edge_c if (x + z + layer) % 3 == 0 else color_main
                    else:
                        c = color_main
                    self.set(x, y, z, c)

    def gable_roof(
        self,
        x0: int,
        y0: int,
        z0: int,
        x1: int,
        z1: int,
        color_main: int,
        color_trim: int,
        ridge_axis: str = "z",
    ) -> int:
        """45-degree pitched gable roof; returns the Y height of the ridge peak."""
        xa, xb = min(x0, x1), max(x0, x1)
        za, zb = min(z0, z1), max(z0, z1)
        layer = 0
        while True:
            if ridge_axis == "z":
                lx0, lx1 = xa + layer, xb - layer
                lz0, lz1 = za, zb
            else:
                lx0, lx1 = xa, xb
                lz0, lz1 = za + layer, zb - layer
            if lx0 > lx1 or lz0 > lz1:
                return y0 + max(0, layer - 1)
            y = y0 + layer
            for z in range(lz0, lz1 + 1):
                for x in range(lx0, lx1 + 1):
                    is_gable_end = (z in (lz0, lz1)) if ridge_axis == "z" else (x in (lx0, lx1))
                    is_eave = (x in (lx0, lx1)) if ridge_axis == "z" else (z in (lz0, lz1))
                    c = color_trim if (is_gable_end or is_eave) else color_main
                    self.set(x, y, z, c)
            layer += 1

    def line_3d(self, p0: Tuple[int, int, int], p1: Tuple[int, int, int], color: int) -> None:
        """Draws a 6-connected voxel line between two integer points."""
        x0, y0, z0 = p0
        x1, y1, z1 = p1
        steps = max(abs(x1 - x0), abs(y1 - y0), abs(z1 - z0), 1)
        for step in range(steps + 1):
            t = step / steps
            x = int(round(x0 + (x1 - x0) * t))
            y = int(round(y0 + (y1 - y0) * t))
            z = int(round(z0 + (z1 - z0) * t))
            self.set(x, y, z, color)

    def arch_opening(
        self,
        center_x: int,
        y_base: int,
        z_start: int,
        z_end: int,
        half_width: int,
        rect_height: int,
        color_fill: int = 0,
    ) -> None:
        """Carves (or fills) a stone arch opening facing along Z."""
        self.box(
            center_x - half_width,
            y_base,
            z_start,
            center_x + half_width,
            y_base + rect_height - 1,
            z_end,
            color_fill,
        )
        arch_cy = y_base + rect_height - 1
        r = max(1.0, float(half_width) + 0.35)
        for dy in range(0, half_width + 2):
            for dx in range(-half_width, half_width + 1):
                if dx * dx + dy * dy <= r * r:
                    for z in range(min(z_start, z_end), max(z_start, z_end) + 1):
                        self.set(center_x + dx, arch_cy + dy, z, color_fill)

    def mirror_x(self) -> None:
        """Mirrors the left half (`x < width // 2`) onto the right half symmetrically."""
        mid = self.width // 2
        snapshot = list(self._voxels.items())
        for (x, y, z), color in snapshot:
            if x < mid:
                mx = (self.width - 1) - x
                self._voxels[(mx, y, z)] = color

    def voxel_count(self) -> int:
        return len(self._voxels)

    def to_vox_bytes(self) -> bytes:
        """Serializes canvas into MagicaVoxel v150 binary format."""
        if not self._voxels:
            raise ValueError("cannot export empty VoxCanvas")

        mv_voxels: List[Tuple[int, int, int, int]] = []
        for (x, y, z), c in self._voxels.items():
            vx = x
            vy = (self.depth - 1) - z
            vz = y
            mv_voxels.append((vx, vy, vz, c))

        mv_sx, mv_sy, mv_sz = self.width, self.depth, self.height

        def pack_chunk(chunk_id: bytes, content: bytes, children: bytes = b"") -> bytes:
            return chunk_id + struct.pack("<II", len(content), len(children)) + content + children

        def pack_dict(pairs: Iterable[Tuple[str, str]]) -> bytes:
            items = list(pairs)
            out = [struct.pack("<i", len(items))]
            for k, v in items:
                kb = k.encode("utf-8")
                vb = v.encode("utf-8")
                out.append(struct.pack("<i", len(kb)) + kb + struct.pack("<i", len(vb)) + vb)
            return b"".join(out)

        size_chunk = pack_chunk(b"SIZE", struct.pack("<III", mv_sx, mv_sy, mv_sz))

        xyzi_body = bytearray(struct.pack("<I", len(mv_voxels)))
        for vx, vy, vz, c in mv_voxels:
            xyzi_body.extend((vx & 0xFF, vy & 0xFF, vz & 0xFF, c & 0xFF))
        xyzi_chunk = pack_chunk(b"XYZI", bytes(xyzi_body))

        rgba_body = bytearray()
        for r, g, b, a in self._palette:
            rgba_body.extend((r, g, b, a))
        rgba_body.extend((0, 0, 0, 255))
        rgba_chunk = pack_chunk(b"RGBA", bytes(rgba_body))

        matl_chunks = []
        for mat_id, (emit_val, flux_val) in sorted(self._emissive.items()):
            d_bytes = pack_dict(
                [
                    ("_type", "_emit"),
                    ("_emit", f"{emit_val:.2f}"),
                    ("_flux", f"{flux_val:.2f}"),
                ]
            )
            matl_chunks.append(pack_chunk(b"MATL", struct.pack("<i", mat_id) + d_bytes))

        children = size_chunk + xyzi_chunk + rgba_chunk + b"".join(matl_chunks)
        main_chunk = pack_chunk(b"MAIN", b"", children)
        return b"VOX " + struct.pack("<I", 150) + main_chunk

    def save(self, path: str | Path) -> Path:
        out_path = Path(path)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(self.to_vox_bytes())
        return out_path


def build_demo_harbor_watchtower() -> VoxCanvas:
    """Builds a high-detail 36x56x36 Harbor Lantern Watchtower Shrine demonstrating PPPixel V5 craft."""
    c = VoxCanvas(36, 56, 36)

    stone_dark = c.add_hex("#4c515c")
    stone_mid = c.add_hex("#767b87")
    stone_light = c.add_hex("#a2a7b2")
    stone_warm = c.add_hex("#b5aa97")

    oak_dark = c.add_hex("#463022")
    oak_mid = c.add_hex("#6e4c34")
    oak_light = c.add_hex("#956a49")
    plaster_mid = c.add_hex("#dfd2bc")
    plaster_shade = c.add_hex("#c2b39a")

    roof_dark = c.add_hex("#233447")
    roof_mid = c.add_hex("#354f6b")
    roof_light = c.add_hex("#4f7092")
    copper_mid = c.add_hex("#488878")
    copper_hi = c.add_hex("#6db39f")

    iron_dark = c.add_hex("#252932")
    iron_hi = c.add_hex("#4a5160")
    moss_dark = c.add_hex("#3a5934")
    moss_hi = c.add_hex("#5a8248")

    glow_amber = c.add_hex("#ff922b", emit=0.72, flux=1.6)
    glow_gold = c.add_hex("#ffd460", emit=0.88, flux=2.2)
    glow_core = c.add_hex("#fff7cc", emit=0.98, flux=2.8)

    # 1. Grounded stepped stone foundation plinth (y = 0..5)
    c.box(4, 0, 4, 31, 1, 31, stone_dark)
    c.box(5, 2, 5, 30, 3, 30, stone_mid)
    c.box(6, 4, 6, 29, 5, 29, stone_warm)
    c.box(13, 0, 32, 22, 0, 34, stone_mid)
    c.box(14, 1, 32, 21, 1, 33, stone_light)
    c.box(14, 2, 31, 21, 3, 31, stone_warm)
    for px in (4, 30):
        for pz in (4, 30):
            c.box(px, 0, pz, px + 1, 4, pz + 1, stone_light)
    for mx, mz in ((6, 31), (7, 31), (28, 31), (5, 16), (30, 20), (10, 4)):
        c.box(mx, 2, mz, mx + 1, 3, mz, moss_dark)
        c.set(mx, 4, mz, moss_hi)

    # 2. Lower stone tower body (y = 6..23, x/z in 8..27)
    c.hollow_box(8, 6, 8, 27, 23, 27, stone_mid, thickness=2, open_top=True, open_bottom=False)
    for y in range(6, 24):
        for x in range(8, 28):
            for z in (8, 27):
                if (x + y * 3) % 5 == 0:
                    c.set(x, y, z, stone_dark)
                elif (x * 2 + y) % 7 == 0:
                    c.set(x, y, z, stone_light)
        for z in range(8, 28):
            for x in (8, 27):
                if (z + y * 3) % 5 == 0:
                    c.set(x, y, z, stone_dark)
                elif (z * 2 + y) % 7 == 0:
                    c.set(x, y, z, stone_light)
        q_color = stone_light if (y // 2) % 2 == 0 else stone_warm
        q_span = 2 if (y // 2) % 2 == 0 else 1
        for cx0, dx in ((8, 1), (27, -1)):
            for cz0, dz in ((8, 1), (27, -1)):
                c.box(cx0, y, cz0, cx0 + dx * q_span, y, cz0 + dz * q_span, q_color)

    # Rear & side stone buttresses for grounded 360-degree silhouette
    for bx in (11, 23):
        c.box(bx, 2, 6, bx + 1, 13, 7, stone_dark)
        c.box(bx, 14, 7, bx + 1, 18, 7, stone_light)
    for bz in (11, 23):
        c.box(6, 2, bz, 7, 13, bz + 1, stone_dark)
        c.box(7, 14, bz, 7, 18, bz + 1, stone_light)
        c.box(28, 2, bz, 29, 13, bz + 1, stone_dark)
        c.box(28, 14, bz, 28, 18, bz + 1, stone_light)

    # Front recessed arched doorway (+Z wall, z=26..27)
    c.arch_opening(17, 6, 26, 27, half_width=3, rect_height=6, color_fill=0)
    c.arch_opening(18, 6, 26, 27, half_width=3, rect_height=6, color_fill=0)
    c.box(14, 6, 25, 21, 14, 25, oak_mid)
    for x in (15, 17, 18, 20):
        c.box(x, 6, 25, x, 13, 25, oak_dark)
    c.box(14, 8, 26, 17, 8, 26, iron_dark)
    c.box(14, 12, 26, 17, 12, 26, iron_dark)
    c.set(20, 10, 26, iron_hi)
    for dx in (-4, 5):
        c.box(17 + dx, 6, 27, 17 + dx, 12, 28, stone_warm)
    c.box(13, 13, 27, 22, 14, 28, stone_warm)
    c.box(15, 15, 27, 20, 15, 28, stone_light)

    # Lower stone glowing lancet windows on Left, Right, and Back (recessed 1 vx)
    for side in ("left", "right", "back"):
        if side == "left":
            c.carve(8, 13, 16, 9, 19, 19)
            c.box(9, 13, 16, 9, 19, 19, glow_amber)
            c.box(9, 14, 17, 9, 18, 18, glow_gold)
            c.box(9, 15, 17, 9, 17, 18, glow_core)
            c.box(8, 12, 15, 9, 12, 20, stone_light)
            c.box(8, 20, 15, 9, 20, 20, stone_warm)
        elif side == "right":
            c.carve(26, 13, 16, 27, 19, 19)
            c.box(26, 13, 16, 26, 19, 19, glow_amber)
            c.box(26, 14, 17, 26, 18, 18, glow_gold)
            c.box(26, 15, 17, 26, 17, 18, glow_core)
            c.box(26, 12, 15, 27, 12, 20, stone_light)
            c.box(26, 20, 15, 27, 20, 20, stone_warm)
        else:
            c.carve(16, 13, 8, 19, 19, 9)
            c.box(16, 13, 9, 19, 19, 9, glow_amber)
            c.box(17, 14, 9, 18, 18, 9, glow_gold)
            c.box(17, 15, 9, 18, 17, 9, glow_core)
            c.box(15, 12, 8, 20, 12, 9, stone_light)
            c.box(15, 20, 8, 20, 20, 9, stone_warm)

    # 3. Corbelled timber overhang & upper watch gallery (y = 23..35)
    c.box(7, 23, 7, 28, 23, 28, stone_light)
    c.box(6, 24, 6, 29, 25, 29, oak_dark)
    for k in (8, 13, 18, 22, 27):
        c.box(k, 21, 7, k, 23, 7, oak_mid)
        c.box(k, 21, 28, k, 23, 28, oak_mid)
        c.box(7, 21, k, 7, 23, k, oak_mid)
        c.box(28, 21, k, 28, 23, k, oak_mid)

    c.box(6, 25, 6, 29, 25, 29, oak_mid)
    for x in range(6, 30):
        c.set(x, 28, 6, oak_light)
        c.set(x, 28, 29, oak_light)
        if x % 3 == 0:
            c.box(x, 26, 6, x, 27, 6, oak_dark)
            c.box(x, 26, 29, x, 27, 29, oak_dark)
    for z in range(6, 30):
        c.set(6, 28, z, oak_light)
        c.set(29, 28, z, oak_light)
        if z % 3 == 0:
            c.box(6, 26, z, 6, 27, z, oak_dark)
            c.box(29, 26, z, 29, 27, z, oak_dark)
    for px in (6, 29):
        for pz in (6, 29):
            c.box(px, 25, pz, px, 35, pz, oak_dark)
            c.set(px, 29, pz, oak_light)

    c.hollow_box(10, 26, 10, 25, 35, 25, plaster_mid, thickness=2, open_top=True, open_bottom=False)
    for y in range(26, 36):
        if y % 3 == 0:
            c.hollow_box(10, y, 10, 25, y, 25, plaster_shade, thickness=1, open_top=True, open_bottom=True)
    for px in (10, 25):
        for pz in (10, 25):
            c.box(px, 26, pz, px, 35, pz, oak_dark)
    c.hollow_box(10, 35, 10, 25, 35, 25, oak_mid, thickness=2, open_top=True, open_bottom=True)

    # Large 4-sided glowing watchtower beacon windows (y = 28..33) with dark iron mullions
    for wz, inset in ((25, 24), (10, 11)):
        c.carve(13, 28, min(wz, inset), 22, 33, max(wz, inset))
        c.box(13, 28, inset, 22, 33, inset, glow_amber)
        c.box(14, 29, inset, 21, 32, inset, glow_gold)
        c.box(15, 30, inset, 20, 31, inset, glow_core)
        c.box(17, 28, wz, 18, 33, wz, iron_dark)
        c.box(13, 30, wz, 22, 30, wz, iron_dark)
        c.box(12, 27, wz, 23, 27, wz, oak_light)
    for wx, inset in ((10, 11), (25, 24)):
        c.carve(min(wx, inset), 28, 13, max(wx, inset), 33, 22)
        c.box(inset, 28, 13, inset, 33, 22, glow_amber)
        c.box(inset, 29, 14, inset, 32, 21, glow_gold)
        c.box(inset, 30, 15, inset, 31, 20, glow_core)
        c.box(wx, 28, 17, wx, 33, 18, iron_dark)
        c.box(wx, 30, 13, wx, 30, 22, iron_dark)
        c.box(wx, 27, 12, wx, 27, 23, oak_light)

    # 4. Steep overhanging slate-blue hipped spire roof (y = 35..49)
    c.box(5, 35, 5, 30, 35, 30, oak_dark)
    c.hip_roof(
        4,
        36,
        4,
        31,
        31,
        height=14,
        color_main=roof_mid,
        color_edge=roof_light,
        color_ridge=copper_mid,
    )
    for layer in range(1, 11, 2):
        inset = layer
        lx0, lx1 = 4 + inset, 31 - inset
        if lx0 + 2 < lx1:
            for x in range(lx0 + 1, lx1, 2):
                c.set(x, 36 + layer, lx0, roof_dark)
                c.set(x, 36 + layer, lx1, roof_dark)
                c.set(lx0, 36 + layer, x, roof_dark)
                c.set(lx1, 36 + layer, x, roof_dark)

    # Copper cap & wrought-iron weathervane spire finial (y = 50..55)
    c.box(16, 49, 16, 19, 50, 19, copper_mid)
    c.box(17, 51, 17, 18, 52, 18, copper_hi)
    c.box(17, 53, 17, 18, 55, 18, iron_dark)
    c.box(14, 54, 17, 22, 54, 18, iron_hi)
    c.box(21, 53, 17, 23, 55, 18, copper_hi)

    # 5. Hanging harbor iron lantern on front-right facade (grounded to wall via bracket)
    c.box(23, 18, 28, 24, 18, 31, iron_dark)
    c.box(23, 17, 28, 24, 17, 29, iron_hi)
    c.box(23, 16, 30, 24, 17, 31, iron_dark)
    c.box(23, 13, 30, 24, 15, 31, glow_gold)
    c.set(23, 14, 31, glow_core)
    c.box(23, 12, 30, 24, 12, 31, iron_dark)

    return c


def main() -> None:
    parser = argparse.ArgumentParser(description="PPPixel V5 MagicaVoxel (.vox) builder")
    parser.add_argument("--demo", type=str, required=True, help="Output path for demo harbor watchtower .vox")
    args = parser.parse_args()
    canvas = build_demo_harbor_watchtower()
    out = canvas.save(args.demo)
    print(f"wrote {out} ({canvas.width}x{canvas.height}x{canvas.depth}, {canvas.voxel_count()} voxels)")


if __name__ == "__main__":
    main()

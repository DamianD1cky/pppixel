use std::f32::consts::PI;

pub const OCEAN_CURRENTS_SIZE: u32 = 512;

struct LcgRng {
    state: u32,
}

impl LcgRng {
    fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        self.state = self.state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.state as f64 / 4_294_967_296.0) as f32
    }
}

struct PeriodicNoise {
    cols: usize,
    rows: usize,
    field: Vec<f32>,
}

impl PeriodicNoise {
    fn new(rng: &mut LcgRng, cols: usize, rows: usize) -> Self {
        let mut field = Vec::with_capacity(cols * rows);
        for _ in 0..(cols * rows) {
            field.push(rng.next_f32() * 2.0 - 1.0);
        }
        Self { cols, rows, field }
    }

    #[inline]
    fn read(&self, col: isize, row: isize) -> f32 {
        let c = (col.rem_euclid(self.cols as isize)) as usize;
        let r = (row.rem_euclid(self.rows as isize)) as usize;
        self.field[r * self.cols + c]
    }

    #[inline]
    fn sample(&self, pos_x: f32, pos_y: f32) -> f32 {
        let coord_x = pos_x * (self.cols as f32) / (OCEAN_CURRENTS_SIZE as f32);
        let coord_y = pos_y * (self.rows as f32) / (OCEAN_CURRENTS_SIZE as f32);
        let col = coord_x.floor() as isize;
        let row = coord_y.floor() as isize;
        let fx = smooth(coord_x - col as f32);
        let fy = smooth(coord_y - row as f32);
        let a = mix(self.read(col, row), self.read(col + 1, row), fx);
        let b = mix(self.read(col, row + 1), self.read(col + 1, row + 1), fx);
        mix(a, b, fy)
    }
}

#[inline]
fn smooth(v: f32) -> f32 {
    v * v * (3.0 - 2.0 * v)
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn pack_signed(v: f32) -> u8 {
    ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * 255.0).round() as u8
}

#[inline]
fn pack_unorm(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Deterministically generates the seamless 512x512 RGBA8 ocean currents & Voronoi caustic field:
/// - `R`: broad ocean swell (`[-1, 1]` packed to `[0, 255]`)
/// - `G`: wind-warped small chop waves (`[-1, 1]` packed to `[0, 255]`)
/// - `B`: high-frequency capillary ripple detail (`[-1, 1]` packed to `[0, 255]`)
/// - `A`: periodic Voronoi cell edge distance `sqrt(d2) - sqrt(d1)` for sun caustics (`[0, 1]`)
pub fn build_ocean_currents_rgba8() -> Vec<u8> {
    let size = OCEAN_CURRENTS_SIZE as usize;
    let mut rng = LcgRng::new(4171);

    let _tide = PeriodicNoise::new(&mut rng, 4, 4);
    let current = PeriodicNoise::new(&mut rng, 8, 8);
    let chop = PeriodicNoise::new(&mut rng, 16, 16);
    let knots = PeriodicNoise::new(&mut rng, 32, 32);
    let wind = PeriodicNoise::new(&mut rng, 8, 64);
    let ripple = PeriodicNoise::new(&mut rng, 32, 128);
    let glint = PeriodicNoise::new(&mut rng, 64, 256);

    let mut sites = Vec::with_capacity(16 * 16 * 2);
    for _ in 0..(16 * 16 * 2) {
        sites.push(rng.next_f32());
    }

    let light_net = |coord_x: f32, coord_y: f32| -> f32 {
        let column = coord_x.floor() as isize;
        let row = coord_y.floor() as isize;
        let mut first = 10.0f32;
        let mut second = 10.0f32;
        for down in (row - 1)..=(row + 1) {
            for right in (column - 1)..=(column + 1) {
                let idx = 2 * (((down & 15) as usize) * 16 + ((right & 15) as usize));
                let dx = (right as f32) + sites[idx] - coord_x;
                let dy = (down as f32) + sites[idx + 1] - coord_y;
                let d2 = dx * dx + dy * dy;
                if d2 < first {
                    second = first;
                    first = d2;
                } else if d2 < second {
                    second = d2;
                }
            }
        }
        second.sqrt() - first.sqrt()
    };

    let mut rgba = vec![0u8; size * size * 4];
    for row in 0..size {
        let rf = row as f32;
        for col in 0..size {
            let cf = col as f32;
            let c_val = current.sample(cf, rf);
            let ch_val = chop.sample(cf, rf);
            let k_val = knots.sample(cf, rf);
            let bend = c_val * 13.0 + ch_val * 4.0 + k_val * 1.5;
            let warped = rf + bend + 10.5 * (cf * PI / 128.0).cos();

            let broad = 0.53 * c_val + 0.31 * ch_val + 0.16 * k_val;
            let small = wind.sample(cf, warped) * 0.53
                + ripple.sample(cf, warped) * 0.33
                + glint.sample(cf, warped) * 0.14;
            let detail = 0.48 * ripple.sample(cf, rf + bend * 0.17)
                + 0.38 * glint.sample(cf, rf)
                + 0.14 * (rng.next_f32() * 2.0 - 1.0);
            let caustic = light_net(
                (cf + bend) / 32.0,
                (rf + 8.0 * chop.sample(rf, cf) + 2.0 * knots.sample(rf, cf)) / 32.0,
            );

            let off = (row * size + col) * 4;
            rgba[off] = pack_signed(broad);
            rgba[off + 1] = pack_signed(small);
            rgba[off + 2] = pack_signed(detail);
            rgba[off + 3] = pack_unorm(caustic);
        }
    }

    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocean_currents_lut_is_deterministic_and_has_rich_variance() {
        let a = build_ocean_currents_rgba8();
        let b = build_ocean_currents_rgba8();
        assert_eq!(a.len(), (OCEAN_CURRENTS_SIZE * OCEAN_CURRENTS_SIZE * 4) as usize);
        assert_eq!(a, b);
        let mut min_c = 255u8;
        let mut max_c = 0u8;
        for px in a.as_chunks::<4>().0 {
            min_c = min_c.min(px[3]);
            max_c = max_c.max(px[3]);
        }
        assert!(min_c < 8 && max_c > 120, "caustic channel should span cell ridges: {min_c}..{max_c}");
    }
}

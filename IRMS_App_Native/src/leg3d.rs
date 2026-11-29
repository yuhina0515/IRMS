//! 3D pose view drawn on the CPU, so it works with the software renderer: tapered shaded segments and
//! joint spheres over a floor grid, seen from an orbit camera. Space: x forward, y up, z sideways, in
//! leg-length units. Gravity sensing has no heading, so the leg is always drawn facing forward.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Side of the square stage in logical pixels (must match `live.slint`).
pub const STAGE: f64 = 300.0;
const FOCUS_Y: f64 = 1.1;
const PERSPECTIVE: f64 = 0.12;
const FOCUS_X: f64 = 0.45;
const UNIT_PX: f64 = 86.0;

pub type Point = (f64, f64, f64);
pub type Rgb = (u8, u8, u8);

/// Direction of a segment pointing down the leg, from its forward tilt (pitch about the hinge) and its
/// out-of-plane tilt (roll).
pub fn segment_dir(pitch_deg: f64, roll_deg: f64) -> Point {
    let (p, r) = (pitch_deg.to_radians(), roll_deg.to_radians());
    let d = (p.sin() * r.cos(), -p.cos() * r.cos(), r.sin());
    let n = (d.0 * d.0 + d.1 * d.1 + d.2 * d.2).sqrt().max(1e-9);
    (d.0 / n, d.1 / n, d.2 / n)
}

/// Hip, knee, ankle and toe from both segments' pitch and roll.
pub fn leg3d_points(knee_deg: f64, thigh_deg: f64, thigh_roll: f64, shin_roll: f64) -> [Point; 4] {
    let hip = (0.0, 2.1, 0.25);
    let t = segment_dir(thigh_deg, thigh_roll);
    let f = segment_dir(thigh_deg - knee_deg, shin_roll);
    let knee = (hip.0 + 1.05 * t.0, hip.1 + 1.05 * t.1, hip.2 + 1.05 * t.2);
    let ankle = (
        knee.0 + 1.05 * f.0,
        knee.1 + 1.05 * f.1,
        knee.2 + 1.05 * f.2,
    );
    // The foot points forward, perpendicular to the shin within its sagittal tilt.
    let fp = (thigh_deg - knee_deg).to_radians();
    let toe = (
        ankle.0 + 0.32 * fp.cos(),
        ankle.1 + 0.32 * fp.sin(),
        ankle.2,
    );
    [hip, knee, ankle, toe]
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub zoom: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub grid: Rgb,
    pub thigh: Rgb,
    pub shin: Rgb,
    pub joint: Rgb,
    pub knee: Rgb,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Scene {
    pub points: [Point; 4],
    pub camera: Camera,
    pub palette: Palette,
}

#[derive(Clone, Copy)]
struct Projected {
    x: f64,
    y: f64,
    /// Larger is farther from the viewer.
    depth: f64,
    /// Pixels per world unit at this depth.
    scale: f64,
}

/// Orbit camera looking slightly down at the middle of the leg.
fn project(p: Point, cam: Camera, px: f64) -> Projected {
    let (yaw, pitch) = (cam.yaw_deg.to_radians(), cam.pitch_deg.to_radians());
    let y = p.1 - FOCUS_Y;
    let x = p.0 - FOCUS_X;
    let xr = x * yaw.cos() + p.2 * yaw.sin();
    let zr = -x * yaw.sin() + p.2 * yaw.cos();
    let yr = y * pitch.cos() + zr * pitch.sin();
    let depth = zr * pitch.cos() - y * pitch.sin();
    let persp = 1.0 / (1.0 + PERSPECTIVE * depth).max(0.2);
    let scale = UNIT_PX * cam.zoom * persp * px / STAGE;
    Projected {
        x: px / 2.0 + xr * scale,
        y: px * 0.46 - yr * scale,
        depth,
        scale,
    }
}

struct Canvas {
    side: usize,
    pixels: SharedPixelBuffer<Rgba8Pixel>,
    depth: Vec<f64>,
}

impl Canvas {
    fn new(side: usize) -> Self {
        Canvas {
            side,
            pixels: SharedPixelBuffer::new(side as u32, side as u32),
            depth: vec![f64::INFINITY; side * side],
        }
    }

    /// Premultiplied "source over".
    fn blend(&mut self, index: usize, color: [f64; 3], alpha: f64) {
        let px = &mut self.pixels.make_mut_slice()[index];
        let mix = |src: f64, dst: u8| (src * alpha + f64::from(dst) * (1.0 - alpha)).round() as u8;
        *px = Rgba8Pixel {
            r: mix(color[0], px.r),
            g: mix(color[1], px.g),
            b: mix(color[2], px.b),
            a: mix(255.0, px.a),
        };
    }

    /// A tapered capsule from `a` to `b` with world radii `ra` and `rb` (a sphere when `a == b`).
    /// `solid` capsules are shaded and hide what lies behind them; the rest are flat lines.
    fn capsule(&mut self, a: Projected, b: Projected, ra: f64, rb: f64, color: Rgb, solid: bool) {
        let (pa, pb) = ((ra * a.scale).max(0.5), (rb * b.scale).max(0.5));
        let r = pa.max(pb) + 1.0;
        let max = self.side as f64 - 1.0;
        let x0 = (a.x.min(b.x) - r).floor().clamp(0.0, max) as usize;
        let x1 = (a.x.max(b.x) + r).ceil().clamp(0.0, max) as usize;
        let y0 = (a.y.min(b.y) - r).floor().clamp(0.0, max) as usize;
        let y1 = (a.y.max(b.y) + r).ceil().clamp(0.0, max) as usize;
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let t = if len2 < 1e-9 {
                    0.0
                } else {
                    (((cx - a.x) * dx + (cy - a.y) * dy) / len2).clamp(0.0, 1.0)
                };
                let (ox, oy) = (cx - (a.x + dx * t), cy - (a.y + dy * t));
                let radius = pa + (pb - pa) * t;
                let dist = ox.hypot(oy);
                let coverage = (radius - dist + 0.5).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                let index = y * self.side + x;
                let base = [f64::from(color.0), f64::from(color.1), f64::from(color.2)];
                if !solid {
                    self.blend(index, base, coverage);
                    continue;
                }
                // Surface normal of the round cross-section, lit from the upper left front.
                let (nx, ny) = (ox / radius, -oy / radius);
                let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                let world = ra + (rb - ra) * t;
                let depth = a.depth + (b.depth - a.depth) * t - nz * world;
                if depth >= self.depth[index] {
                    continue;
                }
                let light = (-0.45 * nx + 0.6 * ny + 0.66 * nz).max(0.0);
                let shade = 0.55 + 0.6 * light;
                self.blend(index, base.map(|c| (c * shade).min(255.0)), coverage);
                if coverage >= 0.5 {
                    self.depth[index] = depth;
                }
            }
        }
    }
}

/// Render the scene into a square image of `side` physical pixels.
pub fn render(scene: &Scene, side: u32) -> Image {
    Image::from_rgba8_premultiplied(draw(scene, side.max(1)).pixels)
}

fn draw(scene: &Scene, side: u32) -> Canvas {
    let mut canvas = Canvas::new(side as usize);
    let px = f64::from(side);
    let at = |p: Point| project(p, scene.camera, px);
    let pal = scene.palette;

    for i in -3..=3 {
        let v = f64::from(i) * 0.35;
        for (a, b) in [
            ((FOCUS_X + v, 0.0, -1.05), (FOCUS_X + v, 0.0, 1.05)),
            ((FOCUS_X - 1.05, 0.0, v), (FOCUS_X + 1.05, 0.0, v)),
        ] {
            let (a, b) = (at(a), at(b));
            canvas.capsule(a, b, 0.006, 0.006, pal.grid, false);
        }
    }

    let [hip, knee, ankle, toe] = scene.points;
    let other_hip = (hip.0, hip.1, -hip.2);
    // (from, to, radius at from, radius at to, color)
    let mut parts = [
        (other_hip, hip, 0.07, 0.07, pal.joint),
        (other_hip, other_hip, 0.1, 0.1, pal.joint),
        (hip, knee, 0.15, 0.095, pal.thigh),
        (knee, ankle, 0.105, 0.065, pal.shin),
        (ankle, toe, 0.07, 0.045, pal.shin),
        (hip, hip, 0.155, 0.155, pal.joint),
        (knee, knee, 0.135, 0.135, pal.knee),
        (ankle, ankle, 0.092, 0.092, pal.joint),
    ];
    // Far to near, so antialiased edges blend over what is behind them.
    parts.sort_by(|a, b| {
        let mid = |p: &(Point, Point, f64, f64, Rgb)| at(p.0).depth + at(p.1).depth;
        mid(b).total_cmp(&mid(a))
    });
    for (a, b, ra, rb, color) in parts {
        canvas.capsule(at(a), at(b), ra, rb, color, true);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAM: Camera = Camera {
        yaw_deg: 35.0,
        pitch_deg: 18.0,
        zoom: 1.0,
    };

    #[test]
    fn the_camera_looks_down_on_the_floor() {
        // With no yaw, a point farther away on the floor appears higher on screen and smaller.
        let cam = Camera {
            yaw_deg: 0.0,
            ..CAM
        };
        let near = project((0.0, 0.0, -1.0), cam, STAGE);
        let far = project((0.0, 0.0, 1.0), cam, STAGE);
        assert!(far.depth > near.depth && far.y < near.y && far.scale < near.scale);
    }

    #[test]
    fn the_leg_stays_inside_the_stage_through_its_range() {
        for knee in [0.0, 45.0, 90.0, 140.0] {
            for thigh in [-20.0, 0.0, 45.0, 90.0] {
                for p in leg3d_points(knee, thigh, 0.0, 0.0) {
                    let s = project(p, CAM, STAGE);
                    assert!(
                        (0.0..=STAGE).contains(&s.x) && (0.0..=STAGE).contains(&s.y),
                        "knee {knee} thigh {thigh}: ({:.0}, {:.0})",
                        s.x,
                        s.y
                    );
                }
            }
        }
    }

    #[test]
    fn the_nearer_part_hides_the_farther_one() {
        let cam = Camera {
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            zoom: 1.0,
        };
        let at = |z: f64| project((FOCUS_X, FOCUS_Y, z), cam, 100.0);
        let mut canvas = Canvas::new(100);
        canvas.capsule(at(-0.5), at(-0.5), 0.3, 0.3, (255, 0, 0), true);
        canvas.capsule(at(0.5), at(0.5), 0.3, 0.3, (0, 255, 0), true);
        let center = canvas.pixels.as_slice()[50 * 100 + 50];
        assert!(center.r > 100 && center.g == 0 && center.a == 255);
    }
}

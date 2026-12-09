//! Just enough matrix math for a fly camera. Matrices are column-major, as GLSL reads uniforms.

#[derive(Clone, Copy, Debug)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    /// Right-handed perspective, OpenGL clip space (z from -w to w).
    pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        let f = 1.0 / (fov_y * 0.5).tan();
        let nf = 1.0 / (near - far);
        Mat4([
            f / aspect, 0.0, 0.0, 0.0,
            0.0, f, 0.0, 0.0,
            0.0, 0.0, (far + near) * nf, -1.0,
            0.0, 0.0, 2.0 * far * near * nf, 0.0,
        ])
    }

    /// Pixels from the top left of a screen `w` × `h` of them, `deep` either way.
    pub fn flat(w: f32, h: f32, deep: f32) -> Mat4 {
        Mat4([2.0 / w, 0.0, 0.0, 0.0, 0.0, -2.0 / h, 0.0, 0.0, 0.0, 0.0, -1.0 / deep, 0.0, -1.0, 1.0, 0.0, 1.0])
    }

    /// A camera at `eye` looking along yaw/pitch (radians; yaw 0 looks down -z).
    pub fn view(eye: [f32; 3], yaw: f32, pitch: f32) -> Mat4 {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let forward = [sy * cp, sp, -cy * cp];
        let right = [cy, 0.0, sy];
        let up = cross(right, forward);
        let t = |a: [f32; 3]| -(a[0] * eye[0] + a[1] * eye[1] + a[2] * eye[2]);
        Mat4([
            right[0], up[0], -forward[0], 0.0,
            right[1], up[1], -forward[1], 0.0,
            right[2], up[2], -forward[2], 0.0,
            t(right), t(up), -t(forward), 1.0,
        ])
    }

    pub fn mul(&self, o: &Mat4) -> Mat4 {
        let (a, b) = (&self.0, &o.0);
        let mut r = [0.0; 16];
        for c in 0..4 {
            for row in 0..4 {
                r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
            }
        }
        Mat4(r)
    }
}

pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The six planes of a view-projection's clip volume (Gribb–Hartmann), each `a·x + b·y + c·z + d`,
/// positive inside.
pub struct Frustum([[f32; 4]; 6]);

impl Frustum {
    pub fn new(m: &Mat4) -> Frustum {
        let m = &m.0;
        let row = |i: usize| [m[i], m[4 + i], m[8 + i], m[12 + i]];
        let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
        let add = |a: [f32; 4], b: [f32; 4], s: f32| std::array::from_fn(|k| a[k] + s * b[k]);
        Frustum([add(r3, r0, 1.0), add(r3, r0, -1.0), add(r3, r1, 1.0), add(r3, r1, -1.0), add(r3, r2, 1.0), add(r3, r2, -1.0)])
    }

    /// Whether any of the box `lo`..`hi` may be inside (false only when it is wholly outside a plane).
    pub fn contains_box(&self, lo: [f32; 3], hi: [f32; 3]) -> bool {
        self.0.iter().all(|p| {
            // The box corner furthest along the plane's normal.
            let x = if p[0] >= 0.0 { hi[0] } else { lo[0] };
            let y = if p[1] >= 0.0 { hi[1] } else { lo[1] };
            let z = if p[2] >= 0.0 { hi[2] } else { lo[2] };
            p[0] * x + p[1] * y + p[2] * z + p[3] >= 0.0
        })
    }
}

/// A turn, stretch and move: three rows of four. What a pose stack holds.
#[derive(Clone, Copy, Debug)]
pub struct Place(pub [[f32; 4]; 3]);

impl Place {
    pub const HERE: Place = Place([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    pub fn moved(x: f32, y: f32, z: f32) -> Place {
        Place([[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]])
    }

    pub fn scaled(x: f32, y: f32, z: f32) -> Place {
        Place([[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0]])
    }

    /// Turned about an axis (0 x, 1 y, 2 z) by degrees, right-handed.
    pub fn turned(axis: usize, degrees: f32) -> Place {
        let (s, c) = degrees.to_radians().sin_cos();
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut m = Place::HERE;
        m.0[a][a] = c;
        m.0[a][b] = -s;
        m.0[b][a] = s;
        m.0[b][b] = c;
        m
    }

    /// A model part's pose: moved, turned about x, y, then z (radians), scaled.
    /// A turn by a unit quaternion.
    pub fn quat([x, y, z, w]: [f32; 4]) -> Place {
        Place([
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
        ])
    }

    pub fn pose(p: [f32; 3], turn: [f32; 3], scale: [f32; 3]) -> Place {
        // Most parts aren't turned some way, and the console's sines are slow.
        let sin_cos = |a: f32| if a == 0.0 { (0.0, 1.0) } else { a.sin_cos() };
        let ((sx, cx), (sy, cy), (sz, cz)) = (sin_cos(turn[0]), sin_cos(turn[1]), sin_cos(turn[2]));
        let m = [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ];
        Place(std::array::from_fn(|r| [m[r][0] * scale[0], m[r][1] * scale[1], m[r][2] * scale[2], p[r]]))
    }

    /// `self` after `inner`.
    pub fn mul(&self, inner: &Place) -> Place {
        let (a, b) = (&self.0, &inner.0);
        Place(std::array::from_fn(|r| {
            std::array::from_fn(|c| a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c] + if c == 3 { a[r][3] } else { 0.0 })
        }))
    }

    /// One after another, the first outermost.
    pub fn all(list: &[Place]) -> Place {
        list.iter().fold(Place::HERE, |m, p| m.mul(p))
    }

    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| self.0[r][0] * p[0] + self.0[r][1] * p[1] + self.0[r][2] * p[2] + self.0[r][3])
    }

    pub fn way(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| self.0[r][0] * p[0] + self.0[r][1] * p[1] + self.0[r][2] * p[2])
    }

    pub fn matrix(&self) -> Mat4 {
        let m = &self.0;
        Mat4([m[0][0], m[1][0], m[2][0], 0.0, m[0][1], m[1][1], m[2][1], 0.0, m[0][2], m[1][2], m[2][2], 0.0, m[0][3], m[1][3], m[2][3], 1.0])
    }
}

impl From<glam::Mat4> for Place {
    fn from(m: glam::Mat4) -> Place {
        let c = m.to_cols_array_2d();
        Place(std::array::from_fn(|r| std::array::from_fn(|k| c[k][r])))
    }
}

/// `Mth.getSeed`: a number for a block's place.
pub fn place_seed(x: i32, y: i32, z: i32) -> i64 {
    let l = i64::from(x.wrapping_mul(3_129_871)) ^ i64::from(z).wrapping_mul(116_129_781) ^ i64::from(y);
    l.wrapping_mul(l).wrapping_mul(42_317_861).wrapping_add(l.wrapping_mul(11)) >> 16
}

/// Java's Random.
#[derive(Clone)]
pub struct Random(i64);

impl Random {
    pub const fn new(seed: i64) -> Random {
        Random((seed ^ 0x5_DEEC_E66D) & ((1 << 48) - 1))
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5_DEEC_E66D).wrapping_add(11) & ((1 << 48) - 1);
        (self.0 >> (48 - bits)) as i32
    }

    pub fn below(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    /// 0 to 1.
    pub fn float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5e-8
    }

    /// `a` to `b`.
    pub fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.float()
    }

    pub fn double(&mut self) -> f64 {
        ((i64::from(self.next(26)) << 27) + i64::from(self.next(27))) as f64 * 1.110_223_024_625_156_5e-16
    }
}

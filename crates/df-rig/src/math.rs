//! The vector, rotation and matrix arithmetic of rigs, in our own types: metres, y up, a figure
//! facing +Z with its left at +X. Matrices are column-major, as glTF and WGSL keep them.
use std::ops::{Add, Mul, Neg, Sub};

/// A point or direction in metres.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);
    pub const ONE: Self = Self::new(1.0, 1.0, 1.0);
    pub const UP: Self = Self::new(0.0, 1.0, 0.0);

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub const fn splat(value: f32) -> Self {
        Self::new(value, value, value)
    }

    pub fn from_array(values: [f32; 3]) -> Self {
        Self::new(values[0], values[1], values[2])
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    #[inline]
    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// This direction at unit length; `None` for a zero vector.
    #[inline]
    pub fn normalized(self) -> Option<Self> {
        let length = self.length();
        (length > 1e-8).then(|| self * (1.0 / length))
    }

    /// Each component times the other's.
    #[inline]
    pub fn scaled(self, other: Self) -> Self {
        Self::new(self.x * other.x, self.y * other.y, self.z * other.z)
    }

    #[inline]
    pub fn lerp(self, other: Self, share: f32) -> Self {
        self + (other - self) * share
    }
}

impl Add for Vec3 {
    type Output = Self;

    #[inline]
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    #[inline]
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;

    #[inline]
    fn mul(self, factor: f32) -> Self {
        Self::new(self.x * factor, self.y * factor, self.z * factor)
    }
}

impl Neg for Vec3 {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        self * -1.0
    }
}

/// A rotation as a unit quaternion (x, y, z, w); `a * b` turns by `b`, then by `a`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Quat {
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    /// From glTF's (x, y, z, w), normalised; a zero quaternion reads as no turn.
    pub fn from_array(values: [f32; 4]) -> Self {
        Self {
            x: values[0],
            y: values[1],
            z: values[2],
            w: values[3],
        }
        .normalized()
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }

    /// A turn of `radians` about `axis` (right-handed).
    pub fn from_axis_angle(axis: Vec3, radians: f32) -> Self {
        let Some(axis) = axis.normalized() else {
            return Self::IDENTITY;
        };
        let (sin, cos) = (radians * 0.5).sin_cos();
        Self {
            x: axis.x * sin,
            y: axis.y * sin,
            z: axis.z * sin,
            w: cos,
        }
    }

    /// From a right-handed orthonormal basis whose columns are `(x, y, z)` (Shepperd's method).
    #[must_use]
    pub fn from_basis(x: Vec3, y: Vec3, z: Vec3) -> Self {
        let m = |row: usize, column: usize| [x, y, z][column].to_array()[row];
        let trace = m(0, 0) + m(1, 1) + m(2, 2);
        let values = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [
                (m(2, 1) - m(1, 2)) / s,
                (m(0, 2) - m(2, 0)) / s,
                (m(1, 0) - m(0, 1)) / s,
                0.25 * s,
            ]
        } else if m(0, 0) > m(1, 1) && m(0, 0) > m(2, 2) {
            let s = (1.0 + m(0, 0) - m(1, 1) - m(2, 2)).sqrt() * 2.0;
            [
                0.25 * s,
                (m(0, 1) + m(1, 0)) / s,
                (m(0, 2) + m(2, 0)) / s,
                (m(2, 1) - m(1, 2)) / s,
            ]
        } else if m(1, 1) > m(2, 2) {
            let s = (1.0 + m(1, 1) - m(0, 0) - m(2, 2)).sqrt() * 2.0;
            [
                (m(0, 1) + m(1, 0)) / s,
                0.25 * s,
                (m(1, 2) + m(2, 1)) / s,
                (m(0, 2) - m(2, 0)) / s,
            ]
        } else {
            let s = (1.0 + m(2, 2) - m(0, 0) - m(1, 1)).sqrt() * 2.0;
            [
                (m(0, 2) + m(2, 0)) / s,
                (m(1, 2) + m(2, 1)) / s,
                0.25 * s,
                (m(1, 0) - m(0, 1)) / s,
            ]
        };
        Self::from_array(values)
    }

    /// The shortest turn taking unit direction `from` onto unit direction `to`.
    pub fn from_to(from: Vec3, to: Vec3) -> Self {
        let (Some(from), Some(to)) = (from.normalized(), to.normalized()) else {
            return Self::IDENTITY;
        };
        let cosine = from.dot(to);
        if cosine < -0.999_999 {
            // Opposite directions: half a turn about any axis square to `from`.
            let axis = from
                .cross(Vec3::new(1.0, 0.0, 0.0))
                .normalized()
                .or_else(|| from.cross(Vec3::new(0.0, 0.0, 1.0)).normalized())
                .unwrap_or(Vec3::UP);
            return Self::from_axis_angle(axis, std::f32::consts::PI);
        }
        let axis = from.cross(to);
        Self {
            x: axis.x,
            y: axis.y,
            z: axis.z,
            w: 1.0 + cosine,
        }
        .normalized()
    }

    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    #[inline]
    pub fn normalized(self) -> Self {
        let length = self.dot(self).sqrt();
        if length <= 1e-12 {
            return Self::IDENTITY;
        }
        let inverse = 1.0 / length;
        Self {
            x: self.x * inverse,
            y: self.y * inverse,
            z: self.z * inverse,
            w: self.w * inverse,
        }
    }

    /// The opposite turn (the conjugate of a unit quaternion).
    #[inline]
    pub fn inverse(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
            z: -self.z,
            w: self.w,
        }
    }

    #[inline]
    pub fn rotate(self, vector: Vec3) -> Vec3 {
        let axis = Vec3::new(self.x, self.y, self.z);
        let twice = axis.cross(vector) * 2.0;
        vector + twice * self.w + axis.cross(twice)
    }

    /// The turn `share` of the way from `self` to `other`, along the shorter arc.
    #[inline]
    pub fn slerp(self, other: Self, share: f32) -> Self {
        let mut cosine = self.dot(other);
        let other = if cosine < 0.0 {
            cosine = -cosine;
            Self {
                x: -other.x,
                y: -other.y,
                z: -other.z,
                w: -other.w,
            }
        } else {
            other
        };
        let (from_weight, to_weight) = if cosine > 0.9995 {
            (1.0 - share, share)
        } else {
            let angle = cosine.acos();
            let inv_sin = 1.0 / angle.sin();
            (
                ((1.0 - share) * angle).sin() * inv_sin,
                (share * angle).sin() * inv_sin,
            )
        };
        Self {
            x: self.x * from_weight + other.x * to_weight,
            y: self.y * from_weight + other.y * to_weight,
            z: self.z * from_weight + other.z * to_weight,
            w: self.w * from_weight + other.w * to_weight,
        }
        .normalized()
    }

    /// The angle between two rotations, in radians (0 to pi), whichever sign each is written in.
    pub fn angle_to(self, other: Self) -> f32 {
        2.0 * self.dot(other).abs().min(1.0).acos()
    }
}

impl Mul for Quat {
    type Output = Self;

    #[inline]
    fn mul(self, other: Self) -> Self {
        Self {
            x: self.w * other.x + self.x * other.w + self.y * other.z - self.z * other.y,
            y: self.w * other.y - self.x * other.z + self.y * other.w + self.z * other.x,
            z: self.w * other.z + self.x * other.y - self.y * other.x + self.z * other.w,
            w: self.w * other.w - self.x * other.x - self.y * other.y - self.z * other.z,
        }
    }
}

/// A node's place relative to its parent: scaled, then turned, then moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    #[inline]
    pub fn matrix(&self) -> Mat4 {
        let Quat { x, y, z, w } = self.rotation;
        let Vec3 {
            x: sx,
            y: sy,
            z: sz,
        } = self.scale;
        let t = self.translation;
        let x2 = x + x;
        let y2 = y + y;
        let z2 = z + z;
        let xx = x * x2;
        let xy = x * y2;
        let xz = x * z2;
        let yy = y * y2;
        let yz = y * z2;
        let zz = z * z2;
        let wx = w * x2;
        let wy = w * y2;
        let wz = w * z2;
        Mat4([
            (1.0 - (yy + zz)) * sx,
            (xy + wz) * sx,
            (xz - wy) * sx,
            0.0,
            (xy - wz) * sy,
            (1.0 - (xx + zz)) * sy,
            (yz + wx) * sy,
            0.0,
            (xz + wy) * sz,
            (yz - wx) * sz,
            (1.0 - (xx + yy)) * sz,
            0.0,
            t.x,
            t.y,
            t.z,
            1.0,
        ])
    }
}

/// A 4x4 matrix, column-major.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    #[inline]
    fn at(&self, row: usize, column: usize) -> f32 {
        self.0[column * 4 + row]
    }

    #[inline]
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        Vec3::new(
            self.at(0, 0) * point.x
                + self.at(0, 1) * point.y
                + self.at(0, 2) * point.z
                + self.at(0, 3),
            self.at(1, 0) * point.x
                + self.at(1, 1) * point.y
                + self.at(1, 2) * point.z
                + self.at(1, 3),
            self.at(2, 0) * point.x
                + self.at(2, 1) * point.y
                + self.at(2, 2) * point.z
                + self.at(2, 3),
        )
    }

    /// Transforms a direction vector by the upper-left 3x3 linear block (ignoring translation).
    #[inline]
    pub fn transform_vector(&self, vector: Vec3) -> Vec3 {
        Vec3::new(
            self.at(0, 0) * vector.x + self.at(0, 1) * vector.y + self.at(0, 2) * vector.z,
            self.at(1, 0) * vector.x + self.at(1, 1) * vector.y + self.at(1, 2) * vector.z,
            self.at(2, 0) * vector.x + self.at(2, 1) * vector.y + self.at(2, 2) * vector.z,
        )
    }

    /// Transforms a direction by the transpose of the upper-left 3x3 block (used with
    /// [`Self::inverse_affine`] to transform surface normals).
    #[inline]
    pub fn transform_vector_transpose(&self, vector: Vec3) -> Vec3 {
        Vec3::new(
            self.at(0, 0) * vector.x + self.at(1, 0) * vector.y + self.at(2, 0) * vector.z,
            self.at(0, 1) * vector.x + self.at(1, 1) * vector.y + self.at(2, 1) * vector.z,
            self.at(0, 2) * vector.x + self.at(1, 2) * vector.y + self.at(2, 2) * vector.z,
        )
    }

    /// Determinant of the upper-left 3x3 linear block.
    #[inline]
    pub fn determinant_3x3(&self) -> f32 {
        let m = |row: usize, column: usize| self.at(row, column);
        m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1))
            - m(0, 1) * (m(1, 0) * m(2, 2) - m(1, 2) * m(2, 0))
            + m(0, 2) * (m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0))
    }

    /// Extracts a strictly right-handed orthonormal rotation from the upper-left 3x3 block,
    /// stripping uniform or positive scale (returns [`Quat::IDENTITY`] on degenerate columns).
    #[must_use]
    pub fn rotation_quat(&self) -> Quat {
        let c0 = Vec3::new(self.0[0], self.0[1], self.0[2]);
        let c1 = Vec3::new(self.0[4], self.0[5], self.0[6]);
        let c2 = Vec3::new(self.0[8], self.0[9], self.0[10]);
        let Some(x) = c0.normalized() else {
            return Quat::IDENTITY;
        };
        let y_ortho = c1 - x * c1.dot(x);
        let Some(y) = y_ortho.normalized().or_else(|| {
            let z_fallback = c2.normalized()?;
            z_fallback.cross(x).normalized()
        }) else {
            return Quat::IDENTITY;
        };
        let z = x.cross(y);
        Quat::from_basis(x, y, z)
    }

    /// Where the matrix moves the origin.
    #[inline]
    pub fn translation(&self) -> Vec3 {
        Vec3::new(self.0[12], self.0[13], self.0[14])
    }

    /// The inverse of an affine matrix (its last row 0, 0, 0, 1); `None` when it flattens space.
    pub fn inverse_affine(&self) -> Option<Self> {
        let m = |row: usize, column: usize| self.at(row, column);
        let cofactor = [
            m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1),
            m(0, 2) * m(2, 1) - m(0, 1) * m(2, 2),
            m(0, 1) * m(1, 2) - m(0, 2) * m(1, 1),
            m(1, 2) * m(2, 0) - m(1, 0) * m(2, 2),
            m(0, 0) * m(2, 2) - m(0, 2) * m(2, 0),
            m(0, 2) * m(1, 0) - m(0, 0) * m(1, 2),
            m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0),
            m(0, 1) * m(2, 0) - m(0, 0) * m(2, 1),
            m(0, 0) * m(1, 1) - m(0, 1) * m(1, 0),
        ];
        let determinant = m(0, 0) * cofactor[0] + m(0, 1) * cofactor[3] + m(0, 2) * cofactor[6];
        if determinant.abs() < 1e-12 {
            return None;
        }
        let inverse = 1.0 / determinant;
        // `rows[r][c]` is the inverse's 3x3 part, row r and column c.
        let rows = [
            [cofactor[0], cofactor[1], cofactor[2]].map(|value| value * inverse),
            [cofactor[3], cofactor[4], cofactor[5]].map(|value| value * inverse),
            [cofactor[6], cofactor[7], cofactor[8]].map(|value| value * inverse),
        ];
        let t = self.translation();
        let moved: [f32; 3] = std::array::from_fn(|row| {
            -(rows[row][0] * t.x + rows[row][1] * t.y + rows[row][2] * t.z)
        });
        Some(Self([
            rows[0][0], rows[1][0], rows[2][0], 0.0, rows[0][1], rows[1][1], rows[2][1], 0.0,
            rows[0][2], rows[1][2], rows[2][2], 0.0, moved[0], moved[1], moved[2], 1.0,
        ]))
    }
}

impl Mul for Mat4 {
    type Output = Self;

    #[inline]
    fn mul(self, other: Self) -> Self {
        let a = &self.0;
        let b = &other.0;
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            let c = col * 4;
            let b0 = b[c];
            let b1 = b[c + 1];
            let b2 = b[c + 2];
            let b3 = b[c + 3];
            out[c] = a[0] * b0 + a[4] * b1 + a[8] * b2 + a[12] * b3;
            out[c + 1] = a[1] * b0 + a[5] * b1 + a[9] * b2 + a[13] * b3;
            out[c + 2] = a[2] * b0 + a[6] * b1 + a[10] * b2 + a[14] * b3;
            out[c + 3] = a[3] * b0 + a[7] * b1 + a[11] * b2 + a[15] * b3;
        }
        Self(out)
    }
}

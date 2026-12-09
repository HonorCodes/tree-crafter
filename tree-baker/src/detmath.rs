//! Deterministic elementary functions built from IEEE-754 add, subtract, multiply, divide and
//! square root only, so every result is bit-identical on every x86-64 host.

pub const PI: f32 = std::f32::consts::PI;
pub const TAU: f32 = std::f32::consts::TAU;

const PI64: f64 = std::f64::consts::PI;
const HALF_PI64: f64 = std::f64::consts::FRAC_PI_2;
const LN2: f64 = std::f64::consts::LN_2;
const SQRT2: f64 = std::f64::consts::SQRT_2;
const SQRT3: f64 = 1.732_050_807_568_877_2;
const TAN_PI_12: f64 = 0.267_949_192_431_122_7;

fn sin_poly(r: f64) -> f64 {
    let r2 = r * r;
    r * (1.0
        + r2 * (-1.0 / 6.0
            + r2 * (1.0 / 120.0
                + r2 * (-1.0 / 5040.0
                    + r2 * (1.0 / 362_880.0
                        + r2 * (-1.0 / 39_916_800.0 + r2 * (1.0 / 6_227_020_800.0)))))))
}

fn cos_poly(r: f64) -> f64 {
    let r2 = r * r;
    1.0 + r2
        * (-0.5
            + r2 * (1.0 / 24.0
                + r2 * (-1.0 / 720.0
                    + r2 * (1.0 / 40_320.0
                        + r2 * (-1.0 / 3_628_800.0
                            + r2 * (1.0 / 479_001_600.0 + r2 * (-1.0 / 87_178_291_200.0)))))))
}

/// Sine and cosine of `x` radians in double precision.
pub fn sin_cos64(x: f64) -> (f64, f64) {
    if !x.is_finite() {
        return (0.0, 1.0);
    }
    let k = (x / HALF_PI64).round();
    let r = x - k * HALF_PI64;
    let (s, c) = (sin_poly(r), cos_poly(r));
    match (k as i64).rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// Sine of `x` radians.
pub fn sin(x: f32) -> f32 {
    sin_cos64(x as f64).0 as f32
}

/// Cosine of `x` radians.
pub fn cos(x: f32) -> f32 {
    sin_cos64(x as f64).1 as f32
}

/// Sine and cosine of `x` radians.
pub fn sin_cos(x: f32) -> (f32, f32) {
    let (s, c) = sin_cos64(x as f64);
    (s as f32, c as f32)
}

fn exp64(x: f64) -> f64 {
    if x.is_nan() {
        return 0.0;
    }
    if x > 700.0 {
        return f64::MAX;
    }
    if x < -700.0 {
        return 0.0;
    }
    let k = (x / LN2).round();
    let r = x - k * LN2;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut n = 1.0;
    while n <= 14.0 {
        term *= r / n;
        sum += term;
        n += 1.0;
    }
    sum * f64::from_bits(((1023 + k as i64) as u64) << 52)
}

fn ln64(x: f64) -> f64 {
    if x.is_nan() || x <= 1e-300 {
        return -690.0;
    }
    let bits = x.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > SQRT2 {
        m *= 0.5;
        e += 1;
    }
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    let mut power = z;
    let mut sum = z;
    let mut n = 3.0;
    while n <= 21.0 {
        power *= z2;
        sum += power / n;
        n += 2.0;
    }
    e as f64 * LN2 + 2.0 * sum
}

/// `e` raised to `x`.
pub fn exp(x: f32) -> f32 {
    exp64(x as f64) as f32
}

/// `x` raised to `y` for `x >= 0`; a negative base gives `0`.
pub fn powf(x: f32, y: f32) -> f32 {
    if y == 0.0 {
        return 1.0;
    }
    if x.is_nan() || x <= 0.0 {
        return 0.0;
    }
    exp64(y as f64 * ln64(x as f64)) as f32
}

fn atan64(x: f64) -> f64 {
    let negative = x < 0.0;
    let mut a = x.abs();
    let inverted = a > 1.0;
    if inverted {
        a = 1.0 / a;
    }
    let shifted = a > TAN_PI_12;
    if shifted {
        a = (a * SQRT3 - 1.0) / (SQRT3 + a);
    }
    let a2 = a * a;
    let mut power = a;
    let mut sum = a;
    let mut n = 3.0;
    let mut sign = -1.0;
    while n <= 19.0 {
        power *= a2;
        sum += sign * power / n;
        sign = -sign;
        n += 2.0;
    }
    if shifted {
        sum += PI64 / 6.0;
    }
    if inverted {
        sum = HALF_PI64 - sum;
    }
    if negative { -sum } else { sum }
}

/// Angle of the vector `(x, y)` in radians, in `(-PI, PI]`.
pub fn atan2(y: f32, x: f32) -> f32 {
    let (y, x) = (y as f64, x as f64);
    let angle = if x == 0.0 && y == 0.0 {
        0.0
    } else if x.abs() >= y.abs() {
        let base = atan64(y / x);
        if x > 0.0 {
            base
        } else if y >= 0.0 {
            base + PI64
        } else {
            base - PI64
        }
    } else {
        let base = atan64(x / y);
        if y > 0.0 {
            HALF_PI64 - base
        } else {
            -HALF_PI64 - base
        }
    };
    angle as f32
}

/// Hermite step from 0 at `lo` to 1 at `hi`.
pub fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Linear blend from `a` at `t = 0` to `b` at `t = 1`, exact at both ends.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trig_matches_known_angles() {
        let cases: [(f32, f32, f32); 6] = [
            (0.0, 0.0, 1.0),
            (PI / 6.0, 0.5, 0.866_025_4),
            (PI / 2.0, 1.0, 0.0),
            (PI, 0.0, -1.0),
            (-PI / 2.0, -1.0, 0.0),
            (7.0 * PI / 4.0, -0.707_106_77, 0.707_106_77),
        ];
        for (angle, s, c) in cases {
            assert!((sin(angle) - s).abs() < 2e-6, "sin({angle})");
            assert!((cos(angle) - c).abs() < 2e-6, "cos({angle})");
        }
    }

    #[test]
    fn exp_and_pow_match_known_values() {
        assert!((exp(1.0) - 2.718_281_7).abs() < 1e-6);
        assert!((exp(-2.5) - 0.082_085).abs() < 1e-6);
        assert!((powf(2.0, 10.0) - 1024.0).abs() < 1e-3);
        assert!((powf(9.0, 0.5) - 3.0).abs() < 1e-6);
        assert!((powf(0.3, 1.15) - 0.250_431_78).abs() < 1e-6);
        assert_eq!(powf(0.0, 2.0), 0.0);
        assert_eq!(powf(5.0, 0.0), 1.0);
    }

    #[test]
    fn atan2_covers_all_quadrants() {
        let cases: [(f32, f32, f32); 7] = [
            (0.0, 1.0, 0.0),
            (1.0, 1.0, PI / 4.0),
            (1.0, 0.0, PI / 2.0),
            (1.0, -1.0, 3.0 * PI / 4.0),
            (0.0, -1.0, PI),
            (-1.0, -1.0, -3.0 * PI / 4.0),
            (-1.0, 0.0, -PI / 2.0),
        ];
        for (y, x, expected) in cases {
            assert!((atan2(y, x) - expected).abs() < 2e-6, "atan2({y}, {x})");
        }
        assert!((atan2(0.2, 1.0) - 0.197_395_56).abs() < 2e-6);
    }

    #[test]
    fn lerp_is_exact_at_both_ends() {
        assert_eq!(lerp(0.1, 7.3, 0.0), 0.1);
        assert_eq!(lerp(0.1, 7.3, 1.0), 7.3);
    }
}

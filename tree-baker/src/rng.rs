//! Deterministic random streams. Each limb, cluster and socket draws from its own stream, keyed
//! by the seed and its identity, so a change in one part of a tree never reorders another part.

use crate::math::Vec3;

/// SplitMix64 stream.
#[derive(Debug, Clone)]
pub struct Rng(u64);

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Rng {
    /// Stream for `seed` and the part named by `label` and the indices `a` and `b`.
    pub fn keyed(seed: u64, label: &str, a: u64, b: u64) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in label.bytes() {
            h = (h ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
        let s = mix(seed ^ mix(h))
            ^ mix(a.wrapping_add(0x9e37_79b9_7f4a_7c15))
            ^ mix(b.wrapping_mul(0xd6e8_feb8_6659_fd93).wrapping_add(1));
        Self(mix(s))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// Uniform value in `[0, 1)`.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }

    /// Uniform value in `[lo, hi)`.
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    /// True with probability `p`.
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }

    /// Uniform direction on the unit sphere.
    pub fn unit_vec(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(
                self.range(-1.0, 1.0),
                self.range(-1.0, 1.0),
                self.range(-1.0, 1.0),
            );
            let len2 = v.length_squared();
            if (0.01..=1.0).contains(&len2) {
                return v / len2.sqrt();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_differ_by_key_and_repeat_by_key() {
        let draw = |index: u64| -> Vec<f32> {
            let mut r = Rng::keyed(7, "bough", index, 0);
            (0..8).map(|_| r.unit()).collect()
        };
        assert_eq!(draw(3), draw(3));
        assert_ne!(draw(3), draw(4));
        assert!(draw(3).iter().all(|v| (0.0..1.0).contains(v)));
    }

    #[test]
    fn unit_values_fill_the_range() {
        let mut r = Rng::keyed(1, "fill", 0, 0);
        let values: Vec<f32> = (0..4000).map(|_| r.unit()).collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!((mean - 0.5).abs() < 0.02, "mean {mean}");
        assert!(values.iter().any(|v| *v < 0.01));
        assert!(values.iter().any(|v| *v > 0.99));
    }
}

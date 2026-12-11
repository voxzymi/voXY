//! 128-bit FNV-1a, in-tree (design note §15 Q8: keys are not adversarial,
//! so no new dependency is needed).
//!
//! Every variable-length field is written with its length first, so two
//! different field sequences never hash the same byte stream.

const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

/// A streaming FNV-1a 128 hasher.
#[derive(Debug, Clone)]
pub struct Fnv128(u128);

impl Default for Fnv128 {
    fn default() -> Self {
        Fnv128(OFFSET_BASIS)
    }
}

impl Fnv128 {
    pub fn new() -> Self {
        Self::default()
    }

    /// Raw bytes, no length prefix.
    pub fn write_raw(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u128::from(b);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }

    pub fn u8(&mut self, v: u8) {
        self.write_raw(&[v]);
    }

    pub fn u32(&mut self, v: u32) {
        self.write_raw(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.write_raw(&v.to_le_bytes());
    }

    pub fn i64(&mut self, v: i64) {
        self.write_raw(&v.to_le_bytes());
    }

    pub fn u128(&mut self, v: u128) {
        self.write_raw(&v.to_le_bytes());
    }

    /// Length-prefixed bytes.
    pub fn bytes(&mut self, v: &[u8]) {
        self.u64(v.len() as u64);
        self.write_raw(v);
    }

    /// Length-prefixed UTF-8.
    pub fn str(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }

    /// A present/absent marker followed by the value.
    pub fn option<T>(&mut self, v: Option<T>, f: impl FnOnce(&mut Self, T)) {
        match v {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                f(self, v);
            }
        }
    }

    pub fn finish(&self) -> u128 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(s: &[u8]) -> u128 {
        let mut h = Fnv128::new();
        h.write_raw(s);
        h.finish()
    }

    #[test]
    fn reference_vectors() {
        // Published FNV-1a 128 test vectors.
        assert_eq!(hash(b""), 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d);
        assert_eq!(hash(b"a"), 0xd228_cb69_6f1a_8caf_7891_2b70_4e4a_8964);
        assert_eq!(hash(b"foobar"), 0x343e_1662_793c_64bf_6f0d_3597_ba44_6f18);
    }

    #[test]
    fn length_prefix_separates_fields() {
        let mut a = Fnv128::new();
        a.str("ab");
        a.str("c");
        let mut b = Fnv128::new();
        b.str("a");
        b.str("bc");
        assert_ne!(a.finish(), b.finish());
    }
}

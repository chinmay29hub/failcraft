const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

fn fnv_fold(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(FNV_PRIME);
    }
    h
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv_fold(FNV_OFFSET, bytes)
}

pub fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[derive(Clone, Debug)]
/// Incremental FNV-1a: `write_u64` folds little-endian words, `io::Write` folds raw bytes
/// (so `serde_json::to_writer` can hash JSON without buffering it).
pub struct TraceHasher(u64);

impl TraceHasher {
    pub fn new() -> Self {
        TraceHasher(FNV_OFFSET)
    }

    pub fn write_u64(&mut self, v: u64) {
        self.0 = fnv_fold(self.0, &v.to_le_bytes());
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

impl Default for TraceHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl std::io::Write for TraceHasher {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = fnv_fold(self.0, buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"buyers"), 0xeccd148592af8081);
    }

    #[test]
    fn byte_writes_are_plain_fnv1a() {
        use std::io::Write;
        let mut h = TraceHasher::new();
        h.write_all(b"buy").unwrap();
        h.write_all(b"ers").unwrap();
        assert_eq!(h.finish(), fnv1a64(b"buyers"));
    }

    #[test]
    fn splitmix_vectors() {
        assert_eq!(splitmix64(0), 0xe220a8397b1dcdaf);
        assert_eq!(splitmix64(42), 0xbdd732262feb6e95);
    }

    #[test]
    fn write_u64_is_stable_and_distinguishes_inputs() {
        let hash_one = |v: u64| {
            let mut h = TraceHasher::new();
            h.write_u64(v);
            h.finish()
        };
        let h0 = hash_one(0);
        let h1 = hash_one(1);
        let h_large = hash_one(u64::MAX);

        assert_eq!(h0, fnv1a64(&0u64.to_le_bytes()));
        assert_eq!(h_large, fnv1a64(&u64::MAX.to_le_bytes()));
        assert_eq!(h0, hash_one(0));
        assert_eq!(h_large, hash_one(u64::MAX));
        assert_ne!(h0, h1);
        assert_ne!(h0, h_large);
        assert_ne!(h1, h_large);

        let mut seq_a = TraceHasher::new();
        seq_a.write_u64(0);
        seq_a.write_u64(u64::MAX);

        let mut seq_b = TraceHasher::new();
        seq_b.write_u64(0);
        seq_b.write_u64(u64::MAX);

        let mut swapped = TraceHasher::new();
        swapped.write_u64(u64::MAX);
        swapped.write_u64(0);

        assert_eq!(seq_a.finish(), seq_b.finish());
        assert_ne!(seq_a.finish(), swapped.finish());
    }
}

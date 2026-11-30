//! Sampled request tokens for the canvas (spec §8.4). Recording is a side channel: it never
//! draws randomness, schedules events or feeds `result_hash` / `output_hash`.
//!
//! Frames buffer v1, little-endian structure of arrays (every typed-array view is aligned):
//! `"FCT1"`, `count: u32`, `weight: u32` (the stride), `0u32`, then `t_ns: f64 × count`,
//! `token: u32 × count`, `box: u16 × count`, `status: u8 × count`.

/// About this many tokens stay visible (spec §8.4: ~5k).
pub const TOKEN_POPULATION_CAP: u64 = 5_000;
/// Lifetime cap: bounds memory when nobody drains.
pub const MAX_TOKEN_RECORDS: usize = 262_144;
pub const FRAMES_MAGIC: [u8; 4] = *b"FCT1";

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenStatus {
    Moving = 0,
    Ok = 1,
    Rejected = 2,
    Failed = 3,
}

pub struct Tokens {
    stride: u32,
    t_ns: Vec<u64>,
    token: Vec<u32>,
    box_ix: Vec<u16>,
    status: Vec<u8>,
    /// Records kept over the whole run, drained or not.
    recorded: usize,
}

impl Tokens {
    /// Keeps every `stride`-th entity, so at most about `TOKEN_POPULATION_CAP` are sampled.
    pub fn new(population: u64) -> Tokens {
        let stride = population.div_ceil(TOKEN_POPULATION_CAP).max(1);
        Tokens {
            stride: u32::try_from(stride).unwrap_or(u32::MAX),
            t_ns: Vec::new(),
            token: Vec::new(),
            box_ix: Vec::new(),
            status: Vec::new(),
            recorded: 0,
        }
    }

    /// Requests per sampled token (the frames' `weight`).
    pub fn stride(&self) -> u32 {
        self.stride
    }

    pub fn sampled(&self, entity: u32) -> bool {
        entity.is_multiple_of(self.stride)
    }

    /// Appends one record; a no-op once `MAX_TOKEN_RECORDS` have been kept.
    pub fn record(&mut self, t_ns: u64, token: u32, box_ix: u16, status: TokenStatus) {
        if self.recorded >= MAX_TOKEN_RECORDS {
            return;
        }
        self.recorded += 1;
        self.t_ns.push(t_ns);
        self.token.push(token);
        self.box_ix.push(box_ix);
        self.status.push(status as u8);
    }

    /// The pending records as a frames buffer (empty when none are pending), then drains them.
    pub fn take_packed(&mut self) -> Vec<u8> {
        let n = self.t_ns.len();
        if n == 0 {
            return Vec::new();
        }
        let mut b = Vec::with_capacity(16 + 15 * n);
        b.extend_from_slice(&FRAMES_MAGIC);
        b.extend_from_slice(&(n as u32).to_le_bytes());
        b.extend_from_slice(&self.stride.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        // integer ns are exact as f64: run ends are capped to fit a JavaScript number
        b.extend(self.t_ns.drain(..).flat_map(|t| (t as f64).to_le_bytes()));
        b.extend(self.token.drain(..).flat_map(u32::to_le_bytes));
        b.extend(self.box_ix.drain(..).flat_map(u16::to_le_bytes));
        b.append(&mut self.status);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stride_keeps_at_most_the_cap() {
        assert_eq!(Tokens::new(0).stride(), 1);
        assert_eq!(Tokens::new(5_000).stride(), 1);
        assert_eq!(Tokens::new(5_001).stride(), 2);
        assert_eq!(Tokens::new(1_000_000).stride(), 200);
    }

    #[test]
    fn sampled_is_every_stride_th_entity() {
        let t = Tokens::new(20_000); // stride 4
        assert!(t.sampled(0) && t.sampled(4) && !t.sampled(1) && !t.sampled(7));
    }

    #[test]
    fn packed_layout_is_soa_little_endian() {
        let mut t = Tokens::new(10);
        t.record(5, 7, 2, TokenStatus::Moving);
        t.record(9, 7, 3, TokenStatus::Ok);
        let b = t.take_packed();
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let f64_at = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        assert_eq!(b.len(), 16 + 2 * 15);
        assert_eq!(&b[0..4], b"FCT1");
        assert_eq!((u32_at(4), u32_at(8), u32_at(12)), (2, 1, 0));
        assert_eq!((f64_at(16), f64_at(24)), (5.0, 9.0));
        assert_eq!((u32_at(32), u32_at(36)), (7, 7));
        assert_eq!(u16::from_le_bytes([b[40], b[41]]), 2);
        assert_eq!(u16::from_le_bytes([b[42], b[43]]), 3);
        assert_eq!((b[44], b[45]), (0, 1));
    }

    #[test]
    fn take_packed_drains_and_is_empty_when_idle() {
        let mut t = Tokens::new(10);
        assert!(t.take_packed().is_empty());
        t.record(1, 0, 0, TokenStatus::Failed);
        let b = t.take_packed();
        assert_eq!((b.len(), b[16 + 14]), (16 + 15, 3));
        assert!(t.take_packed().is_empty());
    }

    #[test]
    fn recording_stops_at_max_token_records() {
        let mut t = Tokens::new(10);
        for i in 0..MAX_TOKEN_RECORDS + 5 {
            t.record(i as u64, 0, 0, TokenStatus::Moving);
        }
        let b = t.take_packed();
        let count = u32::from_le_bytes(b[4..8].try_into().unwrap());
        assert_eq!(count as usize, MAX_TOKEN_RECORDS);
        assert_eq!(b.len(), 16 + 15 * MAX_TOKEN_RECORDS);
        t.record(0, 0, 0, TokenStatus::Rejected);
        assert!(t.take_packed().is_empty());
    }
}

//! A ChaCha20-based random generator with fast key erasure.
//!
//! The generator itself has no entropy: [`Drbg::mix`] folds seed material
//! into a 256-bit key and [`Drbg::fill`] produces output from that key, then
//! replaces the key with fresh output so earlier outputs cannot be recomputed
//! from a later state. Where the seed material comes from (a hardware
//! instruction, timing jitter) is the kernel's concern; this module is pure and
//! is checked against the RFC 8439 test vectors on the host.

/// One ChaCha20 block (RFC 8439 section 2.3) for `key`, `counter` and `nonce`.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    fn quarter(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        state[a] = state[a].wrapping_add(state[b]);
        state[d] = (state[d] ^ state[a]).rotate_left(16);
        state[c] = state[c].wrapping_add(state[d]);
        state[b] = (state[b] ^ state[c]).rotate_left(12);
        state[a] = state[a].wrapping_add(state[b]);
        state[d] = (state[d] ^ state[a]).rotate_left(8);
        state[c] = state[c].wrapping_add(state[d]);
        state[b] = (state[b] ^ state[c]).rotate_left(7);
    }
    let mut initial = [0u32; 16];
    initial[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    for (i, chunk) in key.as_chunks::<4>().0.iter().enumerate() {
        initial[4 + i] = u32::from_le_bytes(*chunk);
    }
    initial[12] = counter;
    for (i, chunk) in nonce.as_chunks::<4>().0.iter().enumerate() {
        initial[13 + i] = u32::from_le_bytes(*chunk);
    }
    let mut state = initial;
    for _ in 0..10 {
        quarter(&mut state, 0, 4, 8, 12);
        quarter(&mut state, 1, 5, 9, 13);
        quarter(&mut state, 2, 6, 10, 14);
        quarter(&mut state, 3, 7, 11, 15);
        quarter(&mut state, 0, 5, 10, 15);
        quarter(&mut state, 1, 6, 11, 12);
        quarter(&mut state, 2, 7, 8, 13);
        quarter(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&state[i].wrapping_add(initial[i]).to_le_bytes());
    }
    out
}

/// The generator: a 256-bit key plus a count of seed bytes absorbed.
#[derive(Clone)]
pub struct Drbg {
    key: [u8; 32],
    absorbed: u64,
    outputs: u64,
}

impl Default for Drbg {
    fn default() -> Self {
        Self::new()
    }
}

impl Drbg {
    pub const fn new() -> Self {
        Self { key: [0; 32], absorbed: 0, outputs: 0 }
    }

    /// Total seed bytes folded in so far (not a measure of their entropy).
    pub fn absorbed(&self) -> u64 {
        self.absorbed
    }

    /// Folds `seed` into the key. The new key is the first half of a ChaCha20
    /// block keyed by the old key and the (cyclically XOR-folded) seed, so a
    /// seed can only add unpredictability, never remove it.
    pub fn mix(&mut self, seed: &[u8]) {
        let mut folded = [0u8; 32];
        for (i, byte) in seed.iter().enumerate() {
            folded[i % 32] ^= byte.rotate_left((i / 32 % 8) as u32);
        }
        // Length and position separate seeds that fold to the same bytes.
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&(seed.len() as u64).to_le_bytes());
        nonce[8..].copy_from_slice(&(self.absorbed as u32).to_le_bytes());
        let mut keyed = self.key;
        for (k, f) in keyed.iter_mut().zip(folded) {
            *k ^= f;
        }
        let block = chacha20_block(&keyed, 1, &nonce);
        self.key.copy_from_slice(&block[..32]);
        self.absorbed = self.absorbed.wrapping_add(seed.len() as u64);
    }

    /// Fills `out` with pseudo-random bytes and erases the key used.
    pub fn fill(&mut self, out: &mut [u8]) {
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&self.outputs.to_le_bytes());
        self.outputs = self.outputs.wrapping_add(1);
        // Block 0 is the next key; output starts at block 1.
        let next = chacha20_block(&self.key, 0, &nonce);
        let mut counter = 1u32;
        for chunk in out.chunks_mut(64) {
            let block = chacha20_block(&self.key, counter, &nonce);
            chunk.copy_from_slice(&block[..chunk.len()]);
            counter = counter.wrapping_add(1);
        }
        self.key.copy_from_slice(&next[..32]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chacha20_matches_rfc_8439() {
        // RFC 8439 section 2.3.2.
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
        let block = chacha20_block(&key, 1, &nonce);
        let expected_start = [0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20, 0x71, 0xc4];
        assert_eq!(&block[..16], &expected_start);
        assert_eq!(&block[48..], &[0xb5, 0x12, 0x9c, 0xd1, 0xde, 0x16, 0x4e, 0xb9, 0xcb, 0xd0, 0x83, 0xe8, 0xa2, 0x50, 0x3c, 0x4e]);
    }

    #[test]
    fn output_depends_on_seed_and_never_repeats() {
        let mut a = Drbg::new();
        let mut b = Drbg::new();
        a.mix(b"seed one");
        b.mix(b"seed two");
        let (mut x, mut y) = ([0u8; 48], [0u8; 48]);
        a.fill(&mut x);
        b.fill(&mut y);
        assert_ne!(x, y);
        let mut x2 = [0u8; 48];
        a.fill(&mut x2);
        assert_ne!(x, x2, "a second request must differ from the first");
        let mut c = Drbg::new();
        c.mix(b"seed one");
        let mut z = [0u8; 48];
        c.fill(&mut z);
        assert_eq!(x, z, "same seed, same first output");
    }

    #[test]
    fn mixing_more_changes_later_output_and_lengths_work() {
        let mut a = Drbg::new();
        a.mix(&[1, 2, 3]);
        let mut b = a.clone();
        b.mix(&[0]);
        let (mut x, mut y) = ([0u8; 5], [0u8; 5]);
        a.fill(&mut x);
        b.fill(&mut y);
        assert_ne!(x, y);
        let mut big = [0u8; 1000];
        a.fill(&mut big);
        assert!(big.iter().any(|&v| v != 0));
        // Roughly balanced bits.
        let ones: u32 = big.iter().map(|v| v.count_ones()).sum();
        assert!((3600..4400).contains(&ones), "ones = {ones}");
        assert_eq!(a.absorbed(), 3);
    }
}

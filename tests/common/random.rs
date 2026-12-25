/// Numbers that look random, but are always the same for a seed: a failed test can be repeated
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut number = self.0;
        number = (number ^ (number >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        number = (number ^ (number >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);

        number ^ (number >> 31)
    }

    /// Less than the limit
    pub fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    pub fn bytes(&mut self, size: usize) -> Vec<u8> {
        (0..size).map(|_| self.next() as u8).collect()
    }

    /// Another version of a content: almost the same, but with something new in the middle
    pub fn change(&mut self, content: &[u8]) -> Vec<u8> {
        let position = self.below(content.len() as u64 + 1) as usize;
        let size = 1 + self.below(8) as usize;

        [&content[..position], &self.bytes(size), &content[position..]].concat()
    }
}

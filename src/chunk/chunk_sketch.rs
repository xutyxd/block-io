/// How many numbers a sketch has
const FEATURES: usize = 2;
/// Each number mixes this many maximums. With more, two chunks must look more alike to share it
const MAXIMUMS: usize = 4;
/// Only 1 of each 128 positions is looked at. It is enough, and it is much faster
const SAMPLE_MASK: u64 = 127 << 57;

/// A random number for each byte
const GEAR: [u64; 256] = random_numbers(1);
/// Each maximum multiplies and adds its own numbers, so each one looks at the chunk in a different way
const FACTORS: [u64; FEATURES * MAXIMUMS] = random_numbers(2);
const ADDENDS: [u64; FEATURES * MAXIMUMS] = random_numbers(3);

/// Two numbers that summarize a chunk. The chunks that look alike almost always share one of them
///
/// A hash changes completely when a byte changes. This is the opposite: it takes the maximum of the numbers of many
/// pieces of the chunk, so it only changes if the piece that has the maximum changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChunkSketch(pub [u32; FEATURES]);

impl ChunkSketch {
    /// It does not look like any other. Also for the chunks that are too small
    pub const EMPTY: ChunkSketch = ChunkSketch([0; FEATURES]);

    pub fn of(content: &[u8]) -> ChunkSketch {
        let mut maximums = [0; FEATURES * MAXIMUMS];
        let mut rolling: u64 = 0;

        for byte in content {
            // Summary of the last 64 bytes: the older ones go out by the left
            rolling = (rolling << 1).wrapping_add(GEAR[*byte as usize]);
            // Choose the positions by their content, so they are the same ones if everything moves
            if rolling & SAMPLE_MASK != 0 {
                continue;
            }

            for number in 0..maximums.len() {
                let value = rolling.wrapping_mul(FACTORS[number]).wrapping_add(ADDENDS[number]);
                maximums[number] = value.max(maximums[number]);
            }
        }

        let mut sketch = ChunkSketch::EMPTY;

        for (number, group) in maximums.chunks(MAXIMUMS).enumerate() {
            sketch.0[number] = mix(group, number as u64);
        }

        sketch
    }
}

/// One number from some maximums. Zero if there was nothing to look at
fn mix(maximums: &[u64], seed: u64) -> u32 {
    if maximums[0] == 0 {
        return 0;
    }

    let mut mixed = seed + 1;

    for maximum in maximums {
        mixed = (mixed ^ maximum).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }

    mixed as u32
}

/// Numbers that look random, but are always the same. They can not change: the sketches are saved on disk
const fn random_numbers<const SIZE: usize>(seed: u64) -> [u64; SIZE] {
    let mut numbers = [0; SIZE];
    let mut state = seed << 32;
    let mut position = 0;

    while position < SIZE {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut number = state;
        number = (number ^ (number >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        number = (number ^ (number >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        // An even number would lose a bit when multiplying
        numbers[position] = (number ^ (number >> 31)) | 1;
        position += 1;
    }

    numbers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32, size: usize) -> Vec<u8> {
        let mut bytes = vec![0; size];
        blake3::Hasher::new()
            .update(&seed.to_le_bytes())
            .finalize_xof()
            .fill(&mut bytes);

        bytes
    }

    fn look_alike(one: &[u8], other: &[u8]) -> bool {
        let (one, other) = (ChunkSketch::of(one), ChunkSketch::of(other));

        one.0[0] == other.0[0] || one.0[1] == other.0[1]
    }

    #[test]
    fn should_recognize_chunks_with_small_changes() {
        let mut recognized = 0;

        for seed in 0..100 {
            let original = noise(seed, 128 * 1024);
            let mut changed = original.clone();
            // Some bytes more, and others that change
            changed.splice(50_000..50_000, *b"something new");
            changed[100_000..100_020].fill(7);

            recognized += look_alike(&original, &changed) as u32;
        }

        assert!(recognized >= 95, "{recognized}");
    }

    #[test]
    fn should_not_confuse_different_chunks() {
        let same = (0..200).filter(|seed| look_alike(&noise(*seed, 50_000), &noise(seed + 1000, 50_000)));

        assert_eq!(same.count(), 0);
    }

    #[test]
    fn should_not_change() {
        // The ones on disk were calculated like this. If this fails, the new chunks will not find the old ones
        assert_eq!(
            ChunkSketch::of(&noise(1, 50_000)),
            ChunkSketch([3914117838, 1685621366])
        );
        assert_eq!(ChunkSketch::of(b"too small"), ChunkSketch::EMPTY);
    }
}

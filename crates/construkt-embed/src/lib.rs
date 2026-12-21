//! Similarity fingerprints ("embeddings") for chip designs.
//!
//! A fingerprint is a short list of numbers that describes what something
//! is *like*, so that similar things get similar fingerprints. CONSTRUKT
//! computes them straight from the design data, with no AI model and no
//! download:
//!
//! - **Layout cells** ([`cell_fingerprints`]): how much of each layer the
//!   cell uses, how many shapes, and what its pins are called.
//! - **Netlist modules and subcircuits** ([`module_fingerprints`]): which
//!   cells or devices they are built from and how those are wired.
//! - **Netlist instances** ([`instance_fingerprint`]): what a cell is and
//!   what kind of cells surround it.
//! - **Names** ([`NameMatcher`]): fuzzy matching that tolerates typos,
//!   abbreviations and different separators.
//! - **Descriptions** ([`describe_cell`], [`describe_module`]): short
//!   plain-text summaries for an optional text model to read (see the
//!   `construkt-text` crate).
//!
//! Each fingerprint is split into named [`Block`]s (for example "layers"
//! or "pins"), and a [`Comparison`] reports the similarity of every block
//! as well as the overall score, so a result can always be explained.
//!
//! ```
//! use construkt_embed::{nearest, Fingerprint};
//!
//! let a = Fingerprint::new().with_block("parts", 1.0, vec![1.0, 0.0, 2.0]);
//! let b = Fingerprint::new().with_block("parts", 1.0, vec![2.0, 0.0, 4.0]);
//! let c = Fingerprint::new().with_block("parts", 1.0, vec![0.0, 3.0, 0.0]);
//! let items = vec![("b", b), ("c", c)];
//! let best = nearest(&a, items.iter().map(|(k, f)| (*k, f)), 1);
//! assert_eq!(best[0].0, "b");
//! assert!((best[0].1.score - 1.0).abs() < 1e-6);
//! ```

mod describe;
mod layout;
mod names;
mod netlist;

pub use describe::{describe_cell, describe_module, split_words};
pub use layout::cell_fingerprints;
pub use names::NameMatcher;
pub use netlist::{function_name, instance_fingerprint, module_fingerprints};

/// One named part of a fingerprint.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// What this part describes, such as `"layers"`.
    pub name: &'static str,
    /// How much this part counts in the overall score.
    pub weight: f32,
    /// The numbers, scaled to length 1 (or all zero if empty).
    pub values: Vec<f32>,
}

/// A fingerprint: named blocks of numbers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fingerprint {
    /// The blocks, in a fixed order for each kind of fingerprint.
    pub blocks: Vec<Block>,
}

impl Fingerprint {
    /// An empty fingerprint.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a block. The values are scaled to length 1, so only their
    /// proportions matter.
    #[must_use]
    pub fn with_block(mut self, name: &'static str, weight: f32, mut values: Vec<f32>) -> Self {
        // Hostile files can push counts to infinity or NaN. Treat NaN as
        // nothing, cap infinities, and divide by the largest value before
        // squaring so the length cannot overflow.
        for v in &mut values {
            *v = if v.is_nan() {
                0.0
            } else {
                v.clamp(-f32::MAX, f32::MAX)
            };
        }
        let largest = values.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        if largest > 0.0 {
            for v in &mut values {
                *v /= largest;
            }
            let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
            for v in &mut values {
                *v /= length;
            }
        }
        self.blocks.push(Block {
            name,
            weight,
            values,
        });
        self
    }

    /// Compares two fingerprints of the same kind.
    ///
    /// Each block is compared by cosine similarity (1 = same proportions,
    /// 0 = nothing in common). Blocks that are empty in both fingerprints
    /// are left out of the overall score instead of counting as a match.
    #[must_use]
    pub fn compare(&self, other: &Self) -> Comparison {
        let mut blocks = Vec::new();
        let (mut total, mut weights) = (0.0f32, 0.0f32);
        for (a, b) in self.blocks.iter().zip(&other.blocks) {
            let empty_a = a.values.iter().all(|v| *v == 0.0);
            let empty_b = b.values.iter().all(|v| *v == 0.0);
            if empty_a && empty_b {
                continue;
            }
            let similarity: f32 = a.values.iter().zip(&b.values).map(|(x, y)| x * y).sum();
            let similarity = similarity.clamp(0.0, 1.0);
            total += similarity * a.weight;
            weights += a.weight;
            blocks.push((a.name, similarity));
        }
        Comparison {
            score: if weights > 0.0 { total / weights } else { 0.0 },
            blocks,
        }
    }
}

/// How similar two fingerprints are, overall and part by part.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// Weighted average of the block similarities, from 0 to 1.
    pub score: f32,
    /// Similarity of each block that was compared, from 0 to 1.
    pub blocks: Vec<(&'static str, f32)>,
}

/// The `k` most similar items to `query`, best first. Items with equal
/// scores keep their input order. Items are compared
/// one by one, which is exact and fast enough for the thousands of cells or
/// modules in a library.
pub fn nearest<'a, K>(
    query: &Fingerprint,
    items: impl IntoIterator<Item = (K, &'a Fingerprint)>,
    k: usize,
) -> Vec<(K, Comparison)> {
    let mut scored: Vec<(K, Comparison)> = items
        .into_iter()
        .map(|(key, f)| (key, query.compare(f)))
        .collect();
    scored.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
    scored.truncate(k);
    scored
}

/// Stable 64-bit FNV-1a hash, used to place names into buckets. (The
/// standard library's hasher is randomized per run, which would make
/// fingerprints change between runs.)
pub(crate) fn hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Adds `amount` to the bucket for `key` in a vector of `buckets` slots.
pub(crate) fn add_hashed(values: &mut [f32], key: &str, amount: f32) {
    if values.is_empty() {
        return;
    }
    // The bucket count is tiny, so the remainder always fits in usize.
    #[allow(clippy::cast_possible_truncation)]
    let slot = (hash(key) % values.len() as u64) as usize;
    values[slot] += amount;
}

/// `ln(1 + x)`, which keeps big counts from drowning out small ones.
pub(crate) fn soft(x: f64) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let v = x.max(0.0).ln_1p() as f32;
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_values_stay_finite() {
        let f = Fingerprint::new().with_block("x", 1.0, vec![f32::INFINITY, f32::NAN, 1e30, 1.0]);
        let g = Fingerprint::new().with_block("x", 1.0, vec![1.0, 0.0, 0.0, 0.0]);
        assert!(f.blocks[0].values.iter().all(|v| v.is_finite()));
        let score = f.compare(&g).score;
        assert!(
            score.is_finite() && (0.0..=1.0001).contains(&score),
            "{score}"
        );
    }

    #[test]
    fn empty_blocks_do_not_count_as_matches() {
        let a = Fingerprint::new()
            .with_block("x", 1.0, vec![1.0, 0.0])
            .with_block("y", 1.0, vec![0.0, 0.0]);
        let b = Fingerprint::new()
            .with_block("x", 1.0, vec![1.0, 0.0])
            .with_block("y", 1.0, vec![0.0, 0.0]);
        let c = a.compare(&b);
        assert!((c.score - 1.0).abs() < 1e-6);
        assert_eq!(c.blocks.len(), 1);
    }

    #[test]
    fn weights_shape_the_score() {
        let a = Fingerprint::new()
            .with_block("x", 3.0, vec![1.0, 0.0])
            .with_block("y", 1.0, vec![1.0, 0.0]);
        let b = Fingerprint::new()
            .with_block("x", 3.0, vec![1.0, 0.0])
            .with_block("y", 1.0, vec![0.0, 1.0]);
        assert!((a.compare(&b).score - 0.75).abs() < 1e-6);
    }

    #[test]
    fn hashing_is_stable() {
        assert_eq!(hash("metal1"), hash("metal1"));
        assert_eq!(hash(""), 0xcbf2_9ce4_8422_2325);
    }
}

//! Fuzzy name matching.

use std::collections::HashSet;

/// Finds names that look like a query even when spelled differently:
/// `clkgate`, `clk_gate` and `CLK_GATE_1` all match each other.
///
/// Names are compared by their three-letter pieces (trigrams), ignoring
/// case and separators. The score is the Dice coefficient: twice the shared
/// pieces divided by the total, from 0 (nothing shared) to 1 (same).
///
/// ```
/// use construkt_embed::NameMatcher;
///
/// let m = NameMatcher::new("clk gate");
/// assert!(m.score("u_core/CLK_GATE_3") > m.score("u_core/data_reg"));
/// ```
#[derive(Debug, Clone)]
pub struct NameMatcher {
    grams: HashSet<[u8; 3]>,
}

impl NameMatcher {
    /// Prepares a query.
    #[must_use]
    pub fn new(query: &str) -> Self {
        Self {
            grams: trigrams(query),
        }
    }

    /// How alike `name` is to the query, from 0 to 1.
    #[must_use]
    pub fn score(&self, name: &str) -> f32 {
        let grams = trigrams(name);
        let total = self.grams.len() + grams.len();
        if total == 0 {
            return 0.0;
        }
        let shared = self.grams.intersection(&grams).count();
        #[allow(clippy::cast_precision_loss)]
        let score = (2 * shared) as f32 / total as f32;
        score
    }

    /// The `k` best-matching names, best first, skipping those scoring
    /// below `min_score`.
    #[must_use]
    pub fn best<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
        k: usize,
        min_score: f32,
    ) -> Vec<(&'a str, f32)> {
        let mut scored: Vec<(&str, f32)> = names
            .into_iter()
            .map(|n| (n, self.score(n)))
            .filter(|(_, s)| *s >= min_score)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.len().cmp(&b.0.len())));
        scored.truncate(k);
        scored
    }
}

/// Lower-case letters and digits only, each word padded with spaces so
/// that word starts and ends count.
fn trigrams(text: &str) -> HashSet<[u8; 3]> {
    let mut grams = HashSet::new();
    for word in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let padded: Vec<u8> = std::iter::once(b' ')
            .chain(word.bytes().map(|b| b.to_ascii_lowercase()))
            .chain(std::iter::once(b' '))
            .collect();
        for w in padded.windows(3) {
            grams.insert([w[0], w[1], w[2]]);
        }
    }
    grams
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_names_score_one_and_strangers_zero() {
        let m = NameMatcher::new("VPWR");
        assert!((m.score("vpwr") - 1.0).abs() < 1e-6);
        assert!(m.score("xyz").abs() < 1e-6);
        assert!(NameMatcher::new("").score("").abs() < 1e-6);
    }

    #[test]
    fn separators_do_not_matter_much() {
        let m = NameMatcher::new("clk_gate");
        assert!(m.score("CLK GATE") > 0.99);
        let best = m.best(["data", "clkgate_cell", "clk_gate_2", "reset"], 2, 0.1);
        assert_eq!(best[0].0, "clk_gate_2");
        assert_eq!(best.len(), 2);
    }
}

//! Finds memories that sit close to each other, for the Studio map and its link suggestions.
//!
//! Stored embeddings are compared when they cover a Space. Without an embedding endpoint,
//! closeness falls back to shared vocabulary (TF-IDF cosine), so the map still says something
//! true. Affinities are derived on request and never persisted: a saved link is always a
//! deliberate `concept_edges` row.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Most items compared pairwise in one Space (cost grows with the square of this number).
pub const MAX_AFFINITY_ITEMS: usize = 500;

/// Fewest pairs needed before the similarity distribution of a Space sets its own floor.
const MIN_PAIRS_FOR_STATS: usize = 10;
const EMBEDDING_FLOOR: f64 = 0.35;
const WORDS_FLOOR: f64 = 0.06;

/// What [`AffinityPair::similarity`] was measured on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffinityBasis {
    /// Cosine similarity between stored embedding vectors.
    Embeddings,
    /// TF-IDF cosine similarity over the words of each memory.
    Words,
}

/// Two memories in one Space that sit close to each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AffinityPair {
    /// First fact ID (sorts before [`Self::b`]).
    pub a: String,
    /// Second fact ID.
    pub b: String,
    /// Raw cosine similarity.
    pub similarity: f64,
    /// Closeness relative to the rest of the Space, `0.0..=1.0`.
    pub strength: f64,
}

/// Closest pairs inside one Space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AffinityView {
    /// Owning Space.
    pub space: String,
    /// How closeness was measured.
    pub basis: AffinityBasis,
    /// Pairs ordered from closest to loosest.
    pub pairs: Vec<AffinityPair>,
}

/// Pairs up items whose embedding vectors are close, keeping at most `per_item` choices each.
///
/// Items whose vector length differs from the first item's are ignored.
#[must_use]
pub fn embedding_pairs(items: &[(String, Vec<f32>)], per_item: usize) -> Vec<AffinityPair> {
    let Some(dims) = items.first().map(|(_, v)| v.len()) else {
        return Vec::new();
    };
    let mut ids = Vec::with_capacity(items.len());
    let mut units: Vec<Vec<f32>> = Vec::with_capacity(items.len());
    for (id, vector) in items {
        if vector.len() != dims {
            continue;
        }
        let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
        if !norm.is_normal() {
            continue;
        }
        ids.push(id.as_str());
        units.push(vector.iter().map(|x| x / norm).collect());
    }
    rank_pairs(&ids, per_item, EMBEDDING_FLOOR, |i, j| {
        let dot: f32 = units[i].iter().zip(&units[j]).map(|(x, y)| x * y).sum();
        f64::from(dot).clamp(-1.0, 1.0)
    })
}

/// Pairs up items that use the same distinctive words, keeping at most `per_item` choices each.
#[must_use]
pub fn word_pairs(items: &[(String, String)], per_item: usize) -> Vec<AffinityPair> {
    let ids: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
    let vectors = tf_idf_vectors(items);
    rank_pairs(&ids, per_item, WORDS_FLOOR, |i, j| {
        sparse_dot(&vectors[i], &vectors[j])
    })
}

/// Keeps each item's nearest neighbours that also stand out from the Space's average closeness.
fn rank_pairs(
    ids: &[&str],
    per_item: usize,
    absolute_floor: f64,
    similarity: impl Fn(usize, usize) -> f64,
) -> Vec<AffinityPair> {
    let n = ids.len();
    if n < 2 || per_item == 0 {
        return Vec::new();
    }
    let mut table = vec![0.0_f64; n * n];
    let (mut count, mut sum, mut sum_sq, mut max) = (0.0_f64, 0.0_f64, 0.0_f64, f64::MIN);
    for i in 0..n {
        for j in (i + 1)..n {
            let s = similarity(i, j);
            table[i * n + j] = s;
            table[j * n + i] = s;
            count += 1.0;
            sum += s;
            sum_sq += s * s;
            max = max.max(s);
        }
    }
    let floor = if n * (n - 1) / 2 >= MIN_PAIRS_FOR_STATS {
        let mean = sum / count;
        let spread = (sum_sq / count - mean * mean).max(0.0).sqrt();
        (mean + 0.75 * spread).max(absolute_floor)
    } else {
        absolute_floor
    };

    let mut chosen: BTreeSet<(usize, usize)> = BTreeSet::new();
    for i in 0..n {
        let row = &table[i * n..(i + 1) * n];
        let mut near: Vec<usize> = (0..n).filter(|&j| j != i && row[j] >= floor).collect();
        near.sort_by(|&x, &y| row[y].total_cmp(&row[x]).then_with(|| ids[x].cmp(ids[y])));
        chosen.extend(
            near.into_iter()
                .take(per_item)
                .map(|j| (i.min(j), i.max(j))),
        );
    }

    let range = (max - floor).max(1e-9);
    let mut pairs: Vec<AffinityPair> = chosen
        .into_iter()
        .map(|(i, j)| {
            let s = table[i * n + j];
            let (a, b) = if ids[i] <= ids[j] { (i, j) } else { (j, i) };
            AffinityPair {
                a: ids[a].to_owned(),
                b: ids[b].to_owned(),
                similarity: s,
                strength: ((s - floor) / range).clamp(0.0, 1.0),
            }
        })
        .collect();
    pairs.sort_by(|x, y| {
        y.similarity
            .total_cmp(&x.similarity)
            .then_with(|| x.a.cmp(&y.a))
            .then_with(|| x.b.cmp(&y.b))
    });
    pairs
}

/// Unit-length TF-IDF vectors sorted by term index.
fn tf_idf_vectors(items: &[(String, String)]) -> Vec<Vec<(usize, f64)>> {
    let mut vocabulary: BTreeMap<String, usize> = BTreeMap::new();
    let mut document_frequency: Vec<u32> = Vec::new();
    let mut counts: Vec<BTreeMap<usize, u32>> = Vec::with_capacity(items.len());
    for (_, text) in items {
        let mut terms: BTreeMap<usize, u32> = BTreeMap::new();
        for word in words(text) {
            let next = vocabulary.len();
            let index = *vocabulary.entry(word).or_insert(next);
            if index == document_frequency.len() {
                document_frequency.push(0);
            }
            *terms.entry(index).or_insert(0) += 1;
        }
        for &index in terms.keys() {
            document_frequency[index] += 1;
        }
        counts.push(terms);
    }

    let documents = f64::from(u32::try_from(items.len()).unwrap_or(u32::MAX));
    counts
        .into_iter()
        .map(|terms| {
            let mut vector: Vec<(usize, f64)> = terms
                .into_iter()
                .map(|(index, tf)| {
                    let df = f64::from(document_frequency[index]);
                    let idf = ((1.0 + documents) / (1.0 + df)).ln();
                    (index, (1.0 + f64::from(tf).ln()) * idf)
                })
                .collect();
            let norm = vector.iter().map(|(_, w)| w * w).sum::<f64>().sqrt();
            if norm > 0.0 {
                for (_, weight) in &mut vector {
                    *weight /= norm;
                }
            }
            vector
        })
        .collect()
}

/// Lowercase alphanumeric words long enough to carry meaning, in any script.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            let letters = w.chars().count();
            let shortest = if w.is_ascii() { 3 } else { 2 };
            letters >= shortest && !w.chars().all(|c| c.is_ascii_digit())
        })
        .map(str::to_lowercase)
}

/// Dot product of two sparse vectors sorted by index.
fn sparse_dot(a: &[(usize, f64)], b: &[(usize, f64)]) -> f64 {
    let (mut i, mut j, mut dot) = (0, 0, 0.0);
    while i < a.len() && j < b.len() {
        match a[i].0.cmp(&b[j].0) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                dot += a[i].1 * b[j].1;
                i += 1;
                j += 1;
            }
        }
    }
    dot
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(pairs: &[AffinityPair]) -> Vec<(&str, &str)> {
        pairs.iter().map(|p| (p.a.as_str(), p.b.as_str())).collect()
    }

    #[test]
    fn embeddings_pair_the_nearest_and_skip_the_far() {
        let items = vec![
            ("tea".to_owned(), vec![1.0, 0.05, 0.0]),
            ("coffee".to_owned(), vec![0.95, 0.1, 0.0]),
            ("tax".to_owned(), vec![0.0, 0.1, 1.0]),
            ("odd-length".to_owned(), vec![1.0, 0.0]),
        ];
        let pairs = embedding_pairs(&items, 2);
        assert_eq!(ids(&pairs), vec![("coffee", "tea")]);
        assert!(pairs[0].similarity > 0.99);
        assert!((pairs[0].strength - 1.0).abs() < 1e-9);
    }

    #[test]
    fn words_pair_shared_vocabulary_in_any_script() {
        let items: Vec<(String, String)> = [
            ("a", "The release checklist needs a signed installer"),
            ("b", "Signed installer steps for the desktop release"),
            ("c", "Prefers mint tea in the evening"),
            ("d", "يفضل الشاي بالنعناع في المساء"),
            ("e", "الشاي بالنعناع أفضل من القهوة"),
        ]
        .into_iter()
        .map(|(id, text)| (id.to_owned(), text.to_owned()))
        .collect();
        let pairs = word_pairs(&items, 3);
        let found = ids(&pairs);
        assert!(found.contains(&("a", "b")), "{found:?}");
        assert!(found.contains(&("d", "e")), "{found:?}");
        assert!(!found.contains(&("a", "c")), "{found:?}");
    }

    #[test]
    fn each_item_keeps_only_its_closest_choices() {
        let items: Vec<(String, Vec<f32>)> = (0_u8..12)
            .map(|i| {
                let angle = f32::from(i) * 0.12;
                (format!("m{i:02}"), vec![angle.cos(), angle.sin()])
            })
            .collect();
        let pairs = embedding_pairs(&items, 1);
        assert!(pairs.len() < items.len());
        assert!(pairs.windows(2).all(|w| w[0].similarity >= w[1].similarity));
    }

    #[test]
    fn too_few_items_have_no_pairs() {
        let alone = [("a".to_owned(), "alone here".to_owned())];
        assert_eq!(embedding_pairs(&[], 3), Vec::new());
        assert_eq!(word_pairs(&alone, 3), Vec::new());
    }
}

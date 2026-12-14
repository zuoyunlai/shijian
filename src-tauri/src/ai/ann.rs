//! In-memory HNSW approximate nearest-neighbour index over note vectors.
//!
//! Vectors still persist in SQLite (`note_vectors`); this graph is rebuilt from
//! them on demand and invalidated whenever the vector table changes. It keeps
//! semantic search near logarithmic instead of decoding and scanning every
//! vector on each query. Small collections are still searched by the same graph
//! and behave effectively exactly; the parameters favour recall over speed.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashSet};

use super::vector;

const M: usize = 16;
const M0: usize = 32;
const EF_CONSTRUCTION: usize = 200;
const EF_SEARCH: usize = 100;
const MAX_LEVEL: usize = 16;

#[derive(Clone, Copy)]
struct Dist(usize, f32);

impl PartialEq for Dist {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl Eq for Dist {}

impl Ord for Dist {
    fn cmp(&self, other: &Self) -> Ordering {
        self.1
            .total_cmp(&other.1)
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Dist {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct Node {
    path: String,
    vector: Vec<f32>,
    neighbors: Vec<Vec<usize>>,
}

/// An HNSW graph built from `(path, vector)` pairs of one dimension.
pub struct AnnIndex {
    nodes: Vec<Node>,
    entry: Option<usize>,
    max_level: usize,
    dim: usize,
    rng: u64,
}

impl AnnIndex {
    /// Builds the graph from vectors sharing the first vector's dimension.
    /// Empty vectors or vectors of another dimension are skipped.
    pub fn build(items: Vec<(String, Vec<f32>)>) -> Self {
        let dim = items
            .iter()
            .find(|(_, vector)| !vector.is_empty())
            .map_or(0, |(_, vector)| vector.len());
        let mut index = Self {
            nodes: Vec::with_capacity(items.len()),
            entry: None,
            max_level: 0,
            dim,
            rng: 0x9E37_79B9_7F4A_7C15,
        };
        for (path, vector) in items {
            if dim > 0 && vector.len() == dim && vector.iter().all(|v| v.is_finite()) {
                index.insert(path, vector);
            }
        }
        index
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn next_unit(&mut self) -> f64 {
        // xorshift64*: deterministic graph topology across runs.
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let value = self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((value >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn random_level(&mut self) -> usize {
        let ml = 1.0 / (M as f64).ln();
        let unit = self.next_unit().max(1e-12);
        ((-unit.ln() * ml).floor() as usize).min(MAX_LEVEL)
    }

    fn distance(&self, query: &[f32], index: usize) -> f32 {
        1.0 - vector::cosine(&self.nodes[index].vector, query)
    }

    fn greedy(
        &self,
        query: &[f32],
        mut entry: usize,
        mut entry_dist: f32,
        level: usize,
    ) -> (usize, f32) {
        loop {
            let mut changed = false;
            if let Some(neighbors) = self.nodes[entry].neighbors.get(level) {
                for &neighbor in neighbors {
                    let dist = self.distance(query, neighbor);
                    if dist < entry_dist {
                        entry = neighbor;
                        entry_dist = dist;
                        changed = true;
                    }
                }
            }
            if !changed {
                return (entry, entry_dist);
            }
        }
    }

    fn search_layer(
        &self,
        query: &[f32],
        entries: &[usize],
        ef: usize,
        level: usize,
    ) -> Vec<(usize, f32)> {
        let ef = ef.max(1);
        let mut visited: HashSet<usize> = HashSet::with_capacity(ef * 2);
        // Best-first candidates (min-heap on distance) and the current worst
        // result set (max-heap on distance).
        let mut candidates: BinaryHeap<Reverse<Dist>> = BinaryHeap::new();
        let mut results: BinaryHeap<Dist> = BinaryHeap::new();
        for &entry in entries {
            if !visited.insert(entry) {
                continue;
            }
            let dist = self.distance(query, entry);
            candidates.push(Reverse(Dist(entry, dist)));
            results.push(Dist(entry, dist));
            if results.len() > ef {
                results.pop();
            }
        }
        while let Some(Reverse(best)) = candidates.pop() {
            let worst = results.peek().map_or(f32::INFINITY, |d| d.1);
            if best.1 > worst && results.len() >= ef {
                break;
            }
            let Some(neighbors) = self.nodes[best.0].neighbors.get(level) else {
                continue;
            };
            for &neighbor in neighbors {
                if !visited.insert(neighbor) {
                    continue;
                }
                let dist = self.distance(query, neighbor);
                let worst = results.peek().map_or(f32::INFINITY, |d| d.1);
                if results.len() < ef || dist < worst {
                    candidates.push(Reverse(Dist(neighbor, dist)));
                    results.push(Dist(neighbor, dist));
                    if results.len() > ef {
                        results.pop();
                    }
                }
            }
        }
        let mut out: Vec<(usize, f32)> = results
            .into_vec()
            .into_iter()
            .map(|dist| (dist.0, dist.1))
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    fn insert(&mut self, path: String, vector: Vec<f32>) {
        let level = self.random_level();
        let index = self.nodes.len();
        self.nodes.push(Node {
            path,
            vector,
            neighbors: vec![Vec::new(); level + 1],
        });
        let Some(mut entry) = self.entry else {
            self.entry = Some(index);
            self.max_level = level;
            return;
        };

        let query = self.nodes[index].vector.clone();
        let mut entry_dist = self.distance(&query, entry);
        let mut current_level = self.max_level;
        while current_level > level {
            let (next, dist) = self.greedy(&query, entry, entry_dist, current_level);
            entry = next;
            entry_dist = dist;
            current_level -= 1;
        }

        let top = level.min(self.max_level);
        let mut closest = entry;
        for layer in (0..=top).rev() {
            let candidates = self.search_layer(&query, &[closest], EF_CONSTRUCTION, layer);
            if let Some(&(best, _)) = candidates.first() {
                closest = best;
            }
            let cap = if layer == 0 { M0 } else { M };
            let neighbors: Vec<usize> = candidates
                .into_iter()
                .map(|(idx, _)| idx)
                .filter(|&idx| idx != index)
                .take(cap)
                .collect();
            self.nodes[index].neighbors[layer] = neighbors.clone();
            for &neighbor in &neighbors {
                if neighbor >= self.nodes.len() {
                    continue;
                }
                if !self.nodes[neighbor].neighbors[layer].contains(&index) {
                    self.nodes[neighbor].neighbors[layer].push(index);
                }
                self.prune_links(neighbor, layer, cap);
            }
        }

        if level > self.max_level {
            self.max_level = level;
            self.entry = Some(index);
        }
    }

    fn prune_links(&mut self, node: usize, level: usize, cap: usize) {
        if self.nodes[node].neighbors[level].len() <= cap {
            return;
        }
        let base = self.nodes[node].vector.clone();
        let mut neighbors = std::mem::take(&mut self.nodes[node].neighbors[level]);
        neighbors.sort_by(|&a, &b| {
            let da = self.distance(&base, a);
            let db = self.distance(&base, b);
            da.total_cmp(&db).then_with(|| a.cmp(&b))
        });
        neighbors.truncate(cap);
        self.nodes[node].neighbors[level] = neighbors;
    }

    /// Approximate top-`limit` results as `(path, cosine score)`, best first.
    pub fn search(&self, query: &[f32], limit: usize) -> Vec<(String, f32)> {
        if limit == 0 || self.dim == 0 || query.len() != self.dim {
            return Vec::new();
        }
        let Some(entry) = self.entry else {
            return Vec::new();
        };
        let mut current = entry;
        let mut current_dist = self.distance(query, current);
        for level in (1..=self.max_level).rev() {
            let (next, dist) = self.greedy(query, current, current_dist, level);
            current = next;
            current_dist = dist;
        }
        let ef = EF_SEARCH.max(limit.saturating_mul(4)).min(self.nodes.len());
        let candidates = self.search_layer(query, &[current], ef, 0);
        let mut scored: Vec<(String, f32)> = candidates
            .into_iter()
            .map(|(index, dist)| (self.nodes[index].path.clone(), 1.0 - dist))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(limit);
        scored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo(seed: &mut u64) -> f32 {
        *seed ^= *seed >> 12;
        *seed ^= *seed << 25;
        *seed ^= *seed >> 27;
        let value = seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((value >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0 - 1.0
    }

    fn vector(seed: &mut u64, dim: usize) -> Vec<f32> {
        (0..dim).map(|_| pseudo(seed)).collect()
    }

    fn exact(items: &[(String, Vec<f32>)], query: &[f32], limit: usize) -> Vec<String> {
        let mut scored: Vec<(String, f32)> = items
            .iter()
            .map(|(path, vector)| (path.clone(), vector::cosine(vector, query)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored
            .into_iter()
            .take(limit)
            .map(|(path, _)| path)
            .collect()
    }

    #[test]
    fn rebuilds_a_searchable_graph() {
        let mut seed = 42u64;
        let items: Vec<(String, Vec<f32>)> = (0..120)
            .map(|i| (format!("notes/{i}.md"), vector(&mut seed, 12)))
            .collect();
        let index = AnnIndex::build(items.clone());
        assert_eq!(index.len(), 120);
        let query = items[37].1.clone();
        let hits = index.search(&query, 5);
        assert_eq!(hits[0].0, "notes/37.md");
        assert!(hits[0].1 > 0.99);

        let mut matches = 0;
        for i in (0..120).step_by(13) {
            let query = &items[i].1;
            let approx = index.search(query, 5);
            let truth = exact(&items, query, 5);
            assert_eq!(approx[0].0, truth[0], "nearest neighbour should match");
            if approx.iter().any(|(path, _)| path == &truth[0]) {
                matches += 1;
            }
        }
        assert_eq!(matches, 10);
    }

    #[test]
    fn handles_empty_and_dimension_mismatches() {
        let index = AnnIndex::build(Vec::new());
        assert!(index.is_empty());
        assert!(index.search(&[1.0, 0.0], 5).is_empty());

        let index = AnnIndex::build(vec![
            ("a.md".into(), vec![1.0, 0.0]),
            ("b.md".into(), vec![0.0, 1.0]),
            ("wrong-dim.md".into(), vec![1.0, 0.0, 0.0]),
            ("nan.md".into(), vec![f32::NAN, 0.0]),
        ]);
        assert_eq!(index.len(), 2);
        assert_eq!(index.search(&[1.0, 0.0], 1)[0].0, "a.md");
        // A query with another dimension returns nothing rather than a panic.
        assert!(index.search(&[1.0, 0.0, 0.0], 1).is_empty());
        // Asking for more results than exist is harmless.
        assert_eq!(index.search(&[1.0, 0.0], 99).len(), 2);
    }
}

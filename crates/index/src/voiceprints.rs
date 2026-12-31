//! Voiceprints (section 8 step 5, M7). The only data that is not in the vault.
//! The file `~/LocalMinutes/voiceprints.json` holds them; the index has a copy.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use lm_core::fsutil::atomic_write;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Voiceprint {
    /// L2-normalized running mean of the speaker embeddings.
    pub embedding: Vec<f32>,
    /// Number of meetings that added to the mean.
    pub samples: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceprintStore {
    pub version: u32,
    /// Next number for `p-NNNN` / `Unknown speaker NNN`.
    pub next_person: u32,
    pub people: BTreeMap<String, Voiceprint>,
    /// Persons that the user joined into another person: old ID to new ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merged: BTreeMap<String, String>,
}

impl Default for VoiceprintStore {
    fn default() -> Self {
        Self { version: 1, next_person: 1, people: BTreeMap::new(), merged: BTreeMap::new() }
    }
}

pub fn person_id(n: u32) -> String {
    format!("p-{n:04}")
}

pub fn person_number(id: &str) -> Option<u32> {
    id.strip_prefix("p-")?.parse().ok()
}

pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa == 0.0 || bb == 0.0 { 0.0 } else { ab / (aa.sqrt() * bb.sqrt()) }
}

impl VoiceprintStore {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).with_context(|| format!("invalid {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        atomic_write(path, serde_json::to_string(self)?.as_bytes())
    }

    /// A new person number, higher than every number in use.
    pub fn allocate(&mut self, used_ids: impl IntoIterator<Item = String>) -> u32 {
        let max_used = used_ids
            .into_iter()
            .filter_map(|id| person_number(&id))
            .chain(self.people.keys().filter_map(|id| person_number(id)))
            .max()
            .unwrap_or(0);
        let n = self.next_person.max(max_used + 1).max(1);
        self.next_person = n + 1;
        n
    }

    /// Adds one meeting's embedding to the running mean.
    pub fn add_sample(&mut self, id: &str, embedding: &[f32]) {
        let mut e = embedding.to_vec();
        normalize(&mut e);
        match self.people.get_mut(id) {
            Some(vp) if vp.embedding.len() == e.len() => {
                let n = vp.samples as f32;
                for (m, x) in vp.embedding.iter_mut().zip(&e) {
                    *m = (*m * n + x) / (n + 1.0);
                }
                normalize(&mut vp.embedding);
                vp.samples += 1;
            }
            _ => {
                self.people.insert(id.to_string(), Voiceprint { embedding: e, samples: 1 });
            }
        }
    }

    /// Moves the voiceprint of `from` into `into` (weighted by samples).
    pub fn merge(&mut self, from: &str, into: &str) {
        if from != into {
            self.merged.insert(from.to_string(), into.to_string());
        }
        let Some(a) = self.people.remove(from) else { return };
        match self.people.get_mut(into) {
            Some(b) if b.embedding.len() == a.embedding.len() => {
                let (na, nb) = (a.samples as f32, b.samples as f32);
                for (m, x) in b.embedding.iter_mut().zip(&a.embedding) {
                    *m = (*m * nb + x * na) / (na + nb).max(1.0);
                }
                normalize(&mut b.embedding);
                b.samples += a.samples;
            }
            _ => {
                self.people.insert(into.to_string(), a);
            }
        }
    }

    /// Matches each embedding to a stored voiceprint with similarity at or above
    /// `threshold`. Each person gets at most one embedding (best pairs first).
    /// `exclude` IDs are not candidates (for example the `is_me` person).
    pub fn match_speakers(&self, embeddings: &[Vec<f32>], threshold: f32, exclude: &[String]) -> Vec<Option<(String, f32)>> {
        let mut pairs: Vec<(f32, usize, &String)> = Vec::new();
        for (i, e) in embeddings.iter().enumerate() {
            for (id, vp) in &self.people {
                if exclude.contains(id) {
                    continue;
                }
                let s = cosine(e, &vp.embedding);
                if s >= threshold {
                    pairs.push((s, i, id));
                }
            }
        }
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<Option<(String, f32)>> = vec![None; embeddings.len()];
        let mut used = std::collections::HashSet::new();
        for (s, i, id) in pairs {
            if out[i].is_none() && used.insert(id.clone()) {
                out[i] = Some((id.clone(), s));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_merge_and_allocate() {
        let mut s = VoiceprintStore::default();
        s.add_sample("p-0001", &[1.0, 0.0, 0.0]);
        s.add_sample("p-0002", &[0.0, 1.0, 0.0]);
        let m = s.match_speakers(&[vec![0.1, 0.9, 0.0], vec![0.9, 0.2, 0.0], vec![0.0, 0.0, 1.0]], 0.7, &[]);
        assert_eq!(m[0].as_ref().unwrap().0, "p-0002");
        assert_eq!(m[1].as_ref().unwrap().0, "p-0001");
        assert!(m[2].is_none());
        // Two embeddings near one person: only the best one gets it.
        let m = s.match_speakers(&[vec![0.95, 0.05, 0.0], vec![1.0, 0.0, 0.0]], 0.7, &[]);
        assert!(m[0].is_none() && m[1].is_some());
        s.add_sample("p-0001", &[0.0, 0.0, 1.0]);
        assert_eq!(s.people["p-0001"].samples, 2);
        s.merge("p-0002", "p-0001");
        assert_eq!(s.people.len(), 1);
        assert_eq!(s.people["p-0001"].samples, 3);
        assert_eq!(s.allocate(["p-0007".to_string()]), 8);
        assert_eq!(s.allocate([]), 9);
    }
}

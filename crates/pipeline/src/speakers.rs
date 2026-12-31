//! Step 5: speaker naming with voiceprints (M7).

use anyhow::Result;
use lm_core::transcript::{SpeakerRef, TranscriptFile};
use lm_index::VoiceprintStore;
use lm_index::voiceprints::{person_id, person_number};
use lm_vault::{NoteKind, NoteRef, SavedVoice, Vault};

/// Clusters with less speech than this do not change a voiceprint.
const MIN_SPEECH_MS_FOR_SAMPLE: u64 = 2_000;
pub const ME_ID: &str = "p-0000";

#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub lm_person_id: String,
    /// Person note name (the link target).
    pub name: String,
    pub path: std::path::PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerNames {
    pub me: Person,
    pub map: Vec<(SpeakerRef, Person)>,
}

impl SpeakerNames {
    pub fn get(&self, s: SpeakerRef) -> &Person {
        match s {
            SpeakerRef::Me => &self.me,
            other => self.map.iter().find(|(r, _)| *r == other).map(|(_, p)| p).unwrap_or(&self.me),
        }
    }
}

fn unknown_name(n: u32) -> String {
    format!("Unknown speaker {n:03}")
}

fn person_ids(notes: &[NoteRef]) -> Vec<String> {
    notes.iter().filter(|n| n.kind == NoteKind::Person).filter_map(|n| n.lm_person_id.clone()).collect()
}

fn to_person(n: &NoteRef) -> Person {
    Person { lm_person_id: n.lm_person_id.clone().unwrap_or_default(), name: n.name.clone(), path: n.path.clone() }
}

/// True for a name that the app gave to a new voice (`Unknown speaker 003`).
pub fn is_unknown_name(name: &str) -> bool {
    name.strip_prefix("Unknown speaker ").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// What the app knows about the voices of one meeting before the naming.
pub struct MeetingVoices<'a> {
    pub transcript: &'a TranscriptFile,
    /// The persons of the last run (from `vault_state.json`).
    pub saved: &'a [SavedVoice],
    /// Names in the `speakers` list of the present meeting note.
    pub in_note: &'a [String],
    /// Add this meeting's embeddings to the voiceprints (false for a re-process).
    pub add_samples: bool,
}

/// The note of a person. Follows the merges when the user joined the person into another one.
fn person_note(notes: &[NoteRef], store: &VoiceprintStore, id: &str) -> Option<NoteRef> {
    let mut id = id;
    for _ in 0..=store.merged.len() {
        if let Some(n) = notes.iter().find(|n| n.kind == NoteKind::Person && n.lm_person_id.as_deref() == Some(id)) {
            return Some(n.clone());
        }
        id = store.merged.get(id)?;
    }
    None
}

/// Links each speaker of the transcript to a person note. Creates
/// `Unknown speaker NNN` notes for new voices.
///
/// A voice with little speech has no voiceprint, so its sound cannot match
/// later. It keeps the person of the last run. A meeting from before the app
/// saved this uses its note: one voice without a person and one person
/// without a voiceprint belong together.
pub fn name_speakers(
    vault: &Vault,
    notes: &mut Vec<NoteRef>,
    store: &mut VoiceprintStore,
    voices: &MeetingVoices,
    my_name: &str,
    threshold: f32,
) -> Result<SpeakerNames> {
    let t = voices.transcript;
    let me = match notes.iter().find(|n| n.kind == NoteKind::Person && n.is_me) {
        Some(n) => n.clone(),
        None => {
            let name = if my_name.trim().is_empty() { "Me" } else { my_name.trim() };
            vault.ensure_person(notes, ME_ID, name, true)?
        }
    };
    let me_id = me.lm_person_id.clone().unwrap_or_default();

    let mut refs: Vec<SpeakerRef> = Vec::new();
    for u in &t.utterances {
        if u.speaker != SpeakerRef::Me && !refs.contains(&u.speaker) {
            refs.push(u.speaker);
        }
    }
    let clusters: Vec<(SpeakerRef, Vec<f32>, u64)> = refs
        .iter()
        .map(|r| match r {
            SpeakerRef::Local(i) => t
                .speakers
                .iter()
                .find(|s| s.local_speaker == *i)
                .map(|s| (*r, s.embedding.clone(), s.speech_ms))
                .unwrap_or((*r, Vec::new(), 0)),
            _ => (*r, Vec::new(), 0),
        })
        .collect();
    let embeddings: Vec<Vec<f32>> = clusters.iter().map(|(_, e, _)| e.clone()).collect();
    let matches = store.match_speakers(&embeddings, threshold, std::slice::from_ref(&me_id));

    let mut before: Vec<Option<NoteRef>> = clusters
        .iter()
        .zip(&matches)
        .map(|((r, _, speech_ms), m)| {
            let v = voices.saved.iter().find(|v| m.is_none() && v.speaker == *r && v.speech_ms == *speech_ms)?;
            person_note(notes, store, &v.lm_person_id)
        })
        .collect();
    let open: Vec<usize> = (0..clusters.len()).filter(|&i| matches[i].is_none() && before[i].is_none()).collect();
    if let [i] = open[..] {
        let used = |id: &str| {
            id == me_id
                || matches.iter().flatten().any(|(m, _)| m == id)
                || before.iter().flatten().any(|n| n.lm_person_id.as_deref() == Some(id))
        };
        let left: Vec<&NoteRef> = notes
            .iter()
            .filter(|n| n.kind == NoteKind::Person && voices.in_note.contains(&n.name))
            .filter(|n| n.lm_person_id.as_deref().is_some_and(|id| !used(id) && !store.people.contains_key(id)))
            .collect();
        if let [n] = left[..] {
            before[i] = Some(n.clone());
        }
    }

    let mut map = Vec::new();
    for (((r, emb, speech_ms), m), earlier) in clusters.iter().zip(matches).zip(before) {
        let person = match m {
            Some((id, score)) => {
                tracing::info!(person = %id, score, "voice matched a voiceprint");
                match notes.iter().find(|n| n.kind == NoteKind::Person && n.lm_person_id.as_deref() == Some(id.as_str())) {
                    Some(n) => n.clone(),
                    None => {
                        let n = person_number(&id).unwrap_or_else(|| store.allocate(person_ids(notes)));
                        vault.ensure_person(notes, &id, &unknown_name(n), false)?
                    }
                }
            }
            None => match earlier {
                Some(n) => n,
                None => {
                    let n = store.allocate(person_ids(notes));
                    vault.ensure_person(notes, &person_id(n), &unknown_name(n), false)?
                }
            },
        };
        let id = person.lm_person_id.clone().unwrap_or_default();
        if voices.add_samples && !emb.is_empty() && *speech_ms >= MIN_SPEECH_MS_FOR_SAMPLE {
            store.add_sample(&id, emb);
        }
        map.push((*r, to_person(&person)));
    }
    Ok(SpeakerNames { me: to_person(&me), map })
}

/// The result of [`name_speakers`] for `vault_state.json`.
pub fn saved_voices(t: &TranscriptFile, names: &SpeakerNames) -> Vec<SavedVoice> {
    let speech_ms = |r: &SpeakerRef| match r {
        SpeakerRef::Local(i) => t.speakers.iter().find(|s| s.local_speaker == *i).map_or(0, |s| s.speech_ms),
        _ => 0,
    };
    names
        .map
        .iter()
        .map(|(r, p)| SavedVoice { speaker: *r, speech_ms: speech_ms(r), lm_person_id: p.lm_person_id.clone() })
        .collect()
}

#[cfg(test)]
mod name_tests {
    use super::*;
    use lm_core::transcript::Utterance;
    use lm_core::types::LocalSpeaker;

    fn transcript(short_ms: u64) -> TranscriptFile {
        let say = |speaker| Utterance { start_ms: 0, end_ms: 1_000, speaker, text: "Hello.".into() };
        TranscriptFile {
            version: 1,
            lm_id: "m-1".into(),
            asr_model: String::new(),
            created_at: String::new(),
            duration_ms: 60_000,
            speakers: vec![
                LocalSpeaker { local_speaker: 0, speech_ms: 30_000, embedding: vec![1.0, 0.0] },
                LocalSpeaker { local_speaker: 1, speech_ms: short_ms, embedding: vec![0.0, 1.0] },
            ],
            utterances: vec![say(SpeakerRef::Me), say(SpeakerRef::Local(0)), say(SpeakerRef::Local(1))],
            echo_removed: vec![],
        }
    }

    struct Run {
        vault: Vault,
        store: VoiceprintStore,
        saved: Vec<SavedVoice>,
        in_note: Vec<String>,
        first: bool,
    }

    impl Run {
        fn new(root: &std::path::Path) -> Self {
            let settings = lm_core::Settings { vault_path: Some(root.into()), ..Default::default() };
            Self {
                vault: Vault::from_settings(&settings).unwrap(),
                store: VoiceprintStore::default(),
                saved: vec![],
                in_note: vec![],
                first: true,
            }
        }

        /// Names the voices, and returns the names of the two other speakers.
        fn go(&mut self, t: &TranscriptFile) -> Vec<String> {
            let voices = MeetingVoices { transcript: t, saved: &self.saved, in_note: &self.in_note, add_samples: self.first };
            let mut notes = self.vault.scan();
            let names = name_speakers(&self.vault, &mut notes, &mut self.store, &voices, "Me", 0.7).unwrap();
            self.saved = saved_voices(t, &names);
            self.first = false;
            names.map.iter().map(|(_, p)| p.name.clone()).collect()
        }

        fn people(&self) -> usize {
            self.vault.scan().iter().filter(|n| n.kind == NoteKind::Person).count()
        }
    }

    #[test]
    fn a_short_voice_keeps_its_person_at_a_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = Run::new(tmp.path());
        let t = transcript(1_500);
        let first = run.go(&t);
        assert_eq!(first, ["Unknown speaker 001", "Unknown speaker 002"]);
        assert_eq!(run.go(&t), first);
        assert_eq!(run.go(&t), first);
        assert_eq!(run.people(), 3);
    }

    #[test]
    fn a_meeting_without_saved_voices_uses_its_note() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = Run::new(tmp.path());
        let t = transcript(1_500);
        let first = run.go(&t);
        run.saved.clear();
        run.in_note = [&["Me".to_string()][..], &first].concat();
        assert_eq!(run.go(&t), first);
        assert_eq!(run.people(), 3);
    }

    #[test]
    fn a_new_transcript_does_not_get_a_known_person_by_mistake() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = Run::new(tmp.path());
        // Both voices have a voiceprint, then the second one sounds different.
        let first = run.go(&transcript(9_000));
        run.in_note = first.clone();
        let mut t = transcript(1_500);
        t.speakers[1].embedding = vec![-1.0, 0.0];
        assert_eq!(run.go(&t), ["Unknown speaker 001", "Unknown speaker 003"]);
    }

    #[test]
    fn a_retry_follows_a_merge() {
        let tmp = tempfile::tempdir().unwrap();
        let mut run = Run::new(tmp.path());
        let t = transcript(1_500);
        run.go(&t);
        let notes = run.vault.scan();
        let short = notes.iter().find(|n| n.name == "Unknown speaker 002").unwrap();
        run.store.merge("p-0002", "p-0001");
        run.vault.trash(&short.path).unwrap();
        assert_eq!(run.go(&t), ["Unknown speaker 001", "Unknown speaker 001"]);
        assert_eq!(run.people(), 2);
    }

    #[test]
    fn unknown_names_are_found() {
        assert!(is_unknown_name(&unknown_name(3)));
        assert!(is_unknown_name("Unknown speaker 12"));
        assert!(!is_unknown_name("Unknown speaker "));
        assert!(!is_unknown_name("Unknown speaker 3b"));
        assert!(!is_unknown_name("Asha"));
    }
}

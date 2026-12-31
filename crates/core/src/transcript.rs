//! Builds one transcript from the two tracks (section 8, steps 4–5).
//!
//! - `others` text gets the diarization speaker with the largest time overlap,
//!   word by word, so one ASR segment can split at a speaker change.
//! - `me` text gets the local user.
//! - Echo filter: a `me` utterance is dropped when more than 80 % of it repeats
//!   `others` text at the same time (speaker sound that the microphone picked up).

use serde::{Deserialize, Serialize};

use crate::types::{AsrSegment, DiarSegment, LocalSpeaker, Word};

/// Who spoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum SpeakerRef {
    /// The local user (`me` track).
    Me,
    /// A diarization speaker of the `others` track (local to this meeting).
    Local(u32),
    /// `others` text with no diarization speaker.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Utterance {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: SpeakerRef,
    pub text: String,
}

/// Share of a `me` utterance that must repeat `others` text to count as echo.
pub const ECHO_THRESHOLD: f64 = 0.8;
/// Echo can arrive a little later than the original.
const ECHO_SLACK_MS: u64 = 1_000;
/// A word with no overlapping diarization segment takes a segment this close.
const NEAREST_MS: u64 = 1_000;

/// `others` ASR segments with diarization speakers.
pub fn assign_speakers(asr: &[AsrSegment], diar: &[DiarSegment]) -> Vec<Utterance> {
    let mut out: Vec<Utterance> = Vec::new();
    for seg in asr {
        let words: Vec<Word> = if seg.words.is_empty() {
            vec![Word { start_ms: seg.start_ms, end_ms: seg.end_ms, text: seg.text.clone() }]
        } else {
            seg.words.clone()
        };
        let mut current: Option<Utterance> = None;
        let mut last_speaker = None;
        for w in &words {
            let speaker = speaker_for(w.start_ms, w.end_ms.max(w.start_ms + 1), diar)
                .or(last_speaker)
                .map_or(SpeakerRef::Unknown, SpeakerRef::Local);
            if let SpeakerRef::Local(id) = speaker {
                last_speaker = Some(id);
            }
            match &mut current {
                Some(u) if u.speaker == speaker => {
                    u.text.push(' ');
                    u.text.push_str(&w.text);
                    u.end_ms = w.end_ms.max(u.end_ms);
                }
                _ => {
                    out.extend(current.take());
                    current = Some(Utterance { start_ms: w.start_ms, end_ms: w.end_ms, speaker, text: w.text.clone() });
                }
            }
        }
        out.extend(current);
    }
    out
}

/// Speaker with the most overlap with `[start, end)`, else the nearest one
/// within [`NEAREST_MS`].
fn speaker_for(start: u64, end: u64, diar: &[DiarSegment]) -> Option<u32> {
    let mut best: Option<(u64, u32)> = None;
    for d in diar {
        let ov = end.min(d.end_ms).saturating_sub(start.max(d.start_ms));
        if ov > 0 && best.is_none_or(|(b, _)| ov > b) {
            best = Some((ov, d.local_speaker));
        }
    }
    if let Some((_, s)) = best {
        return Some(s);
    }
    diar.iter()
        .map(|d| {
            let gap = if d.end_ms <= start { start - d.end_ms } else { d.start_ms.saturating_sub(end) };
            (gap, d.local_speaker)
        })
        .filter(|(gap, _)| *gap <= NEAREST_MS)
        .min_by_key(|(gap, _)| *gap)
        .map(|(_, s)| s)
}

/// `me` ASR segments as utterances.
pub fn me_utterances(asr: &[AsrSegment]) -> Vec<Utterance> {
    asr.iter()
        .map(|s| Utterance { start_ms: s.start_ms, end_ms: s.end_ms, speaker: SpeakerRef::Me, text: s.text.clone() })
        .collect()
}

/// Splits `me` utterances into (kept, echo).
pub fn remove_echo(me: Vec<Utterance>, others: &[Utterance]) -> (Vec<Utterance>, Vec<Utterance>) {
    let mut kept = Vec::new();
    let mut echo = Vec::new();
    for u in me {
        let near: Vec<&Utterance> =
            others.iter().filter(|o| o.start_ms < u.end_ms + ECHO_SLACK_MS && u.start_ms < o.end_ms + ECHO_SLACK_MS).collect();
        let me_words = normalize(&u.text);
        let is_echo = !me_words.is_empty()
            && if me_words.len() < 3 {
                // Short replies ("yes", "okay") are echo only when an `others`
                // utterance at the same time says the same thing.
                near.iter().any(|o| dice(&me_words, &normalize(&o.text)) >= ECHO_THRESHOLD)
            } else {
                let other_words: Vec<String> = near.iter().flat_map(|o| normalize(&o.text)).collect();
                lcs(&me_words, &other_words) as f64 / me_words.len() as f64 >= ECHO_THRESHOLD
            };
        if is_echo { echo.push(u) } else { kept.push(u) }
    }
    (kept, echo)
}

/// Both lists in time order.
pub fn merge(mut a: Vec<Utterance>, b: Vec<Utterance>) -> Vec<Utterance> {
    a.extend(b);
    a.sort_by_key(|u| (u.start_ms, u.end_ms));
    a
}

/// Lower-case words without punctuation.
pub fn normalize(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Length of the longest common subsequence of two word lists.
fn lcs(a: &[String], b: &[String]) -> usize {
    let mut prev = vec![0usize; b.len() + 1];
    for x in a {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y { prev[j] + 1 } else { prev[j + 1].max(cur[j]) };
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Dice similarity of two word lists (LCS based), 0..=1.
pub fn dice(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    2.0 * lcs(a, b) as f64 / (a.len() + b.len()) as f64
}

/// The transcript file (`transcript.json` in the audio folder).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptFile {
    pub version: u32,
    pub lm_id: String,
    pub asr_model: String,
    /// RFC 3339 local time.
    pub created_at: String,
    pub duration_ms: u64,
    /// Diarization speakers of the `others` track, with voice embeddings.
    pub speakers: Vec<LocalSpeaker>,
    pub utterances: Vec<Utterance>,
    /// `me` utterances that the echo filter removed.
    pub echo_removed: Vec<Utterance>,
}

/// Display name of a speaker. `Local(0)` is "Speaker 1".
pub fn speaker_name(s: SpeakerRef, my_name: &str) -> String {
    match s {
        SpeakerRef::Me if my_name.trim().is_empty() => "Me".into(),
        SpeakerRef::Me => my_name.trim().into(),
        SpeakerRef::Local(i) => format!("Speaker {}", i + 1),
        SpeakerRef::Unknown => "Unknown speaker".into(),
    }
}

pub fn timestamp(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Plain text: one line per utterance; next utterances of one speaker are joined.
pub fn render_text(utterances: &[Utterance], my_name: &str) -> String {
    let mut out = String::new();
    let mut last: Option<SpeakerRef> = None;
    for u in utterances {
        if last == Some(u.speaker) {
            out.pop();
            out.push(' ');
            out.push_str(&u.text);
            out.push('\n');
        } else {
            out.push_str(&format!("[{}] {}: {}\n", timestamp(u.start_ms), speaker_name(u.speaker, my_name), u.text));
        }
        last = Some(u.speaker);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: u64, e: u64, t: &str) -> Word {
        Word { start_ms: s, end_ms: e, text: t.into() }
    }
    fn d(s: u64, e: u64, id: u32) -> DiarSegment {
        DiarSegment { start_ms: s, end_ms: e, local_speaker: id }
    }
    fn u(s: u64, e: u64, sp: SpeakerRef, t: &str) -> Utterance {
        Utterance { start_ms: s, end_ms: e, speaker: sp, text: t.into() }
    }

    #[test]
    fn segment_splits_at_speaker_change() {
        let asr = vec![AsrSegment {
            start_ms: 0,
            end_ms: 3000,
            text: "hello there hi back".into(),
            words: vec![w(0, 500, "hello"), w(500, 1000, "there"), w(1600, 2000, "hi"), w(2000, 2600, "back")],
        }];
        let diar = vec![d(0, 1200, 0), d(1400, 3000, 1)];
        let out = assign_speakers(&asr, &diar);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].speaker, out[0].text.as_str()), (SpeakerRef::Local(0), "hello there"));
        assert_eq!((out[1].speaker, out[1].text.as_str()), (SpeakerRef::Local(1), "hi back"));
    }

    #[test]
    fn word_in_a_gap_takes_the_nearest_speaker() {
        let asr = vec![AsrSegment { start_ms: 5000, end_ms: 5400, text: "ok".into(), words: vec![] }];
        assert_eq!(assign_speakers(&asr, &[d(0, 4800, 2)])[0].speaker, SpeakerRef::Local(2));
        assert_eq!(assign_speakers(&asr, &[d(0, 1000, 2)])[0].speaker, SpeakerRef::Unknown);
        assert_eq!(assign_speakers(&asr, &[])[0].speaker, SpeakerRef::Unknown);
    }

    #[test]
    fn echo_is_removed_but_real_speech_is_kept() {
        let others = vec![
            u(1000, 4000, SpeakerRef::Local(0), "We should ship the release on Friday."),
            u(5000, 5500, SpeakerRef::Local(0), "Okay."),
        ];
        let me = vec![
            // Speaker sound picked up by the mic, a little late and partly misheard.
            u(1200, 4300, SpeakerRef::Me, "we should ship the release on friday"),
            // A real reply at the same time.
            u(3500, 6000, SpeakerRef::Me, "No, Monday is better for the team."),
            // Short echo and a short real reply.
            u(5100, 5600, SpeakerRef::Me, "okay"),
            u(9000, 9300, SpeakerRef::Me, "okay"),
        ];
        let (kept, echo) = remove_echo(me, &others);
        let kept: Vec<&str> = kept.iter().map(|u| u.text.as_str()).collect();
        assert_eq!(kept, vec!["No, Monday is better for the team.", "okay"]);
        assert_eq!(echo.len(), 2);
        assert_eq!(echo[1].start_ms, 5100);
    }

    #[test]
    fn partial_echo_below_threshold_is_kept() {
        let others = vec![u(0, 3000, SpeakerRef::Local(0), "the budget is ten thousand")];
        let me = vec![u(0, 3000, SpeakerRef::Me, "the budget is too small for this plan")];
        let (kept, echo) = remove_echo(me, &others);
        assert_eq!((kept.len(), echo.len()), (1, 0));
    }

    #[test]
    fn text_rendering_joins_one_speaker() {
        let utts = vec![
            u(0, 1000, SpeakerRef::Local(0), "Hello."),
            u(1000, 2000, SpeakerRef::Local(0), "How are you?"),
            u(65_000, 66_000, SpeakerRef::Me, "Fine."),
        ];
        assert_eq!(render_text(&utts, "Alex"), "[00:00:00] Speaker 1: Hello. How are you?\n[00:01:05] Alex: Fine.\n");
    }
}

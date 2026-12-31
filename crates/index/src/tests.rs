use super::*;
use lm_core::settings::TasksFormat;
use lm_core::summary::*;
use lm_vault::{MeetingMeta, MeetingWrite, Status, SummaryContent, Turn, Vault, VaultState};
use sync::Syncer;

/// Bag-of-letters vectors: texts with the same words are near.
struct FakeEmbedder;
impl Embedder for FakeEmbedder {
    fn model(&self) -> &str {
        "fake"
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts
            .iter()
            .map(|t| {
                let mut v = vec![0.0f32; 26];
                for c in t.to_lowercase().chars().filter(|c| c.is_ascii_lowercase()) {
                    v[(c as u8 - b'a') as usize] += 1.0;
                }
                voiceprints::normalize(&mut v);
                v
            })
            .collect())
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    vault: Vault,
    vp_path: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault {
        root: dir.path().join("vault"),
        meetings_folder: "Meetings".into(),
        people_folder: "People".into(),
        tasks_format: TasksFormat::ObsidianTasks,
        note_name_template: "{date} {title}".into(),
    };
    std::fs::create_dir_all(&vault.root).unwrap();
    let mut notes = vault.scan();
    vault.ensure_person(&mut notes, "p-0000", "Hisham", true).unwrap();
    let asha = vault.ensure_person(&mut notes, "p-0001", "Unknown speaker 001", false).unwrap();
    let bob = vault.ensure_person(&mut notes, "p-0002", "Unknown speaker 002", false).unwrap();
    for (i, (id, who, task)) in [("m-1", &asha, "Fix the login bug"), ("m-2", &bob, "Order new laptops")].iter().enumerate() {
        let turns = vec![
            Turn {
                block_id: "t-0001".into(),
                start_ms: 0,
                end_ms: 4000,
                speaker: "Hisham".into(),
                text: "Welcome to the planning call.".into(),
            },
            Turn {
                block_id: "t-0002".into(),
                start_ms: 5000,
                end_ms: 9000,
                speaker: who.name.clone(),
                text: format!("I will {}.", task.to_lowercase()),
            },
        ];
        let s = Summary {
            title: format!("Planning {}", i + 1),
            overview: "A short call.".into(),
            topics: vec![],
            decisions: vec![Decision { text: format!("{task} this week"), by: who.name.clone(), at: "00:05".into() }],
            action_items: vec![ActionItem {
                task: task.to_string(),
                owner: who.name.clone(),
                due: "unknown".into(),
                at: "00:05".into(),
            }],
            open_questions: vec![],
            per_speaker: vec![],
        };
        let mut w = MeetingWrite {
            meta: MeetingMeta {
                lm_id: id.to_string(),
                title: "x".into(),
                date: format!("2026-12-1{}", i + 4),
                start: "10:00".into(),
                end: "10:30".into(),
                duration_min: 30,
                app: "teams".into(),
                status: Status::Processed,
                speakers: vec!["Hisham".into(), who.name.clone()],
                transcript_name: String::new(),
                audio_others: format!("/audio/{id}/others.wav"),
                audio_me: format!("/audio/{id}/me.wav"),
                llm_model: "m".into(),
            },
            title_is_default: true,
            turns: &turns,
            summary: SummaryContent::Ready(&s),
            warning: None,
        };
        let written = vault.write_meeting(&mut w, &vault.scan(), &mut VaultState::default()).unwrap();
        vault.add_meeting_link(&who.path, &written.meeting_name, None).unwrap();
    }
    Fixture { vp_path: dir.path().join("voiceprints.json"), _dir: dir, vault }
}

fn full_snapshot(f: &Fixture) -> String {
    let mut index = Index::open_in_memory().unwrap();
    let mut vp = VoiceprintStore::load(&f.vp_path).unwrap();
    Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    }
    .full()
    .unwrap();
    index.snapshot().unwrap()
}

/// macOS can refuse the access to the vault: the old index must stay.
#[test]
fn a_vault_that_cannot_be_read_keeps_the_index() {
    let mut f = fixture();
    let mut index = Index::open_in_memory().unwrap();
    let mut vp = VoiceprintStore::default();
    let mut full = |vault: &Vault, index: &mut Index| {
        Syncer { vault, index, voiceprints: &mut vp, voiceprints_path: &f.vp_path, embedder: None }.full().map(|_| ())
    };
    full(&f.vault, &mut index).unwrap();
    let before = index.snapshot().unwrap();
    f.vault.root = f.vault.root.join("gone");
    assert!(full(&f.vault, &mut index).is_err());
    assert_eq!(index.snapshot().unwrap(), before);
    assert_eq!(index.meetings().unwrap().len(), 2);
}

#[test]
fn full_reindex_search_and_actions() {
    let f = fixture();
    let mut vp = VoiceprintStore::default();
    vp.add_sample("p-0001", &[1.0, 0.0]);
    vp.save(&f.vp_path).unwrap();
    let mut index = Index::open_in_memory().unwrap();
    let report = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    }
    .full()
    .unwrap();
    assert_eq!(report.meetings_indexed.len(), 2);

    // One voice sample for each person and meeting, the newest meeting first.
    let samples = index.voice_samples().unwrap();
    assert!(samples.windows(2).all(|w| w[0].date >= w[1].date));
    let mut keys: Vec<_> = samples.iter().map(|s| (s.lm_person_id.clone(), s.lm_id.clone())).collect();
    keys.dedup();
    assert!(!keys.is_empty() && keys.len() == samples.len());
    for s in &samples {
        let lines = index.transcript_range(&s.lm_id, 0, i64::MAX).unwrap();
        let line = lines.iter().find(|l| l.start_ms == s.start_ms).unwrap();
        let longest = lines.iter().filter(|l| l.speaker == line.speaker).map(|l| l.text.len()).max();
        assert_eq!(longest, Some(s.text.len()));
    }

    let hits = index.search_text("login", TextFilter::default(), 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].meeting_note, "2026-12-14 Planning 1");
    assert_eq!(hits[0].transcript_note.as_deref(), Some("2026-12-14 Planning 1 - transcript"));
    assert_eq!(hits[0].block_id.as_deref(), Some("t-0002"));
    let by_person = TextFilter { person: Some("Unknown speaker 002"), ..Default::default() };
    assert_eq!(index.search_text("laptops", by_person, 10).unwrap().len(), 1);
    assert_eq!(index.search_text("login", by_person, 10).unwrap().len(), 0);
    let dated = TextFilter { date_from: Some("2026-12-15"), ..Default::default() };
    assert_eq!(index.search_text("planning", dated, 10).unwrap().len(), 1);
    assert!(index.search_text("\"(*", TextFilter::default(), 10).unwrap().is_empty());

    let q = FakeEmbedder.embed(&["order laptops".into()]).unwrap().remove(0);
    let sem = index.search_vector(&q, 3).unwrap();
    assert!(!sem.is_empty());

    let open = index.action_items(None, Some(false)).unwrap();
    assert_eq!(open.len(), 2);
    assert!(open.iter().all(|a| a.block_id.is_none() || a.start_ms.is_some()));
    assert!(open.iter().any(|a| a.start_ms.is_some_and(|ms| ms > 0)), "{open:?}");
    assert_eq!(index.action_items(Some("unknown speaker 001"), None).unwrap()[0].task, "Fix the login bug");
    let people = index.people().unwrap();
    assert_eq!(people.iter().find(|p| p.lm_person_id == "p-0001").unwrap().samples, 1);
}

#[test]
fn watcher_changes_give_the_same_index_as_full() {
    let f = fixture();
    let mut index = Index::open_in_memory().unwrap();
    let mut vp = VoiceprintStore::default();
    vp.add_sample("p-0001", &[1.0, 0.0]);
    vp.add_sample("p-0002", &[0.0, 1.0]);
    vp.save(&f.vp_path).unwrap();
    Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    }
    .full()
    .unwrap();
    let notes = f.vault.scan();
    let find = |name: &str| notes.iter().find(|n| n.name == name).unwrap().path.clone();

    // 1. Tick an action item.
    let m1 = find("2026-12-14 Planning 1");
    let t = std::fs::read_to_string(&m1).unwrap().replace("- [ ] Fix the login bug", "- [x] Fix the login bug");
    std::fs::write(&m1, t).unwrap();
    let mut sync = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    };
    sync.apply(std::slice::from_ref(&m1), &[]).unwrap();
    assert!(index.action_items(None, Some(true)).unwrap().iter().any(|a| a.task == "Fix the login bug"));
    assert_eq!(index.snapshot().unwrap(), full_snapshot(&f));

    // 2. Rename a person note the way Obsidian does: new file and updated links.
    let old = find("Unknown speaker 001");
    let new = old.with_file_name("Asha.md");
    std::fs::rename(&old, &new).unwrap();
    let mut changed = vec![new.clone()];
    for n in f.vault.scan().iter().filter(|n| n.lm_id.is_some()) {
        let t = std::fs::read_to_string(&n.path).unwrap();
        if t.contains("[[Unknown speaker 001") {
            std::fs::write(&n.path, t.replace("[[Unknown speaker 001", "[[Asha")).unwrap();
            changed.push(n.path.clone());
        }
    }
    let mut sync = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    };
    sync.apply(&changed, std::slice::from_ref(&old)).unwrap();
    let asha = index.person_by_name("Asha").unwrap().unwrap();
    assert_eq!(asha.lm_person_id, "p-0001");
    assert_eq!(asha.samples, 1, "the voiceprint stays with the person ID");
    assert_eq!(index.action_items(Some("Asha"), None).unwrap().len(), 1);
    assert_eq!(index.snapshot().unwrap(), full_snapshot(&f));

    // 3. Merge: same_as in the other person note.
    let bob = find("Unknown speaker 002");
    let t = std::fs::read_to_string(&bob).unwrap().replace("same_as: \"\"", "same_as: \"[[Asha]]\"");
    std::fs::write(&bob, t).unwrap();
    let mut sync = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    };
    let report = sync.apply(std::slice::from_ref(&bob), &[]).unwrap();
    assert_eq!(report.merges, vec![("Unknown speaker 002".to_string(), "Asha".to_string())]);
    assert!(!bob.exists());
    assert!(f.vault.root.join(".trash/Unknown speaker 002.md").exists());
    assert_eq!(vp.people["p-0001"].samples, 2);
    assert!(!vp.people.contains_key("p-0002"));
    let m2 = std::fs::read_to_string(find("2026-12-15 Planning 2")).unwrap();
    assert!(m2.contains("[[Asha]]") && !m2.contains("Unknown speaker 002"));
    let asha_note = std::fs::read_to_string(&new).unwrap();
    assert!(asha_note.contains("[[2026-12-15 Planning 2]]"));
    assert_eq!(index.action_items(Some("Asha"), None).unwrap().len(), 2);
    assert_eq!(index.snapshot().unwrap(), full_snapshot(&f));

    // 4. Delete a meeting note: it leaves the index.
    let m2_path = find("2026-12-15 Planning 2");
    std::fs::remove_file(&m2_path).unwrap();
    let mut sync = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    };
    let report = sync.apply(&[], std::slice::from_ref(&m2_path)).unwrap();
    assert_eq!(report.meetings_removed, vec!["m-2".to_string()]);
    assert_eq!(index.snapshot().unwrap(), full_snapshot(&f));

    // 5. Delete a person note: its voiceprint goes.
    std::fs::remove_file(&new).unwrap();
    let mut sync = Syncer {
        vault: &f.vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &f.vp_path,
        embedder: Some(&FakeEmbedder),
    };
    sync.apply(&[], std::slice::from_ref(&new)).unwrap();
    assert!(!vp.people.contains_key("p-0001"));
    assert_eq!(VoiceprintStore::load(&f.vp_path).unwrap().people.len(), 0);
}

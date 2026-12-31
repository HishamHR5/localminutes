use super::*;
use lm_core::summary::*;

fn vault(root: &Path) -> Vault {
    Vault {
        root: root.to_path_buf(),
        meetings_folder: "Meetings".into(),
        people_folder: "People".into(),
        tasks_format: TasksFormat::ObsidianTasks,
        note_name_template: "{date} {title}".into(),
    }
}

fn meta() -> MeetingMeta {
    MeetingMeta {
        lm_id: "m-1".into(),
        title: "Meeting 18:30".into(),
        date: "2026-12-15".into(),
        start: "18:30".into(),
        end: "19:12".into(),
        duration_min: 42,
        app: "teams".into(),
        status: Status::Processed,
        speakers: vec!["Hisham".into(), "Unknown speaker 001".into()],
        transcript_name: String::new(),
        audio_others: "~/LocalMinutes/audio/m-1/others.m4a".into(),
        audio_me: "~/LocalMinutes/audio/m-1/me.m4a".into(),
        llm_model: "qwen3:8b".into(),
    }
}

fn turns() -> Vec<Turn> {
    vec![
        Turn { block_id: "t-0001".into(), start_ms: 12_000, end_ms: 15_000, speaker: "Hisham".into(), text: "Hi all.".into() },
        Turn {
            block_id: "t-0002".into(),
            start_ms: 20_000,
            end_ms: 40_000,
            speaker: "Unknown speaker 001".into(),
            text: "I will fix the login bug.".into(),
        },
    ]
}

fn summary(task: &str) -> Summary {
    Summary {
        title: "Team sync".into(),
        overview: "We talked.".into(),
        topics: vec![Topic { title: "Login".into(), summary: "Bug.".into(), speakers: vec![], start: "00:20".into() }],
        decisions: vec![],
        action_items: vec![ActionItem {
            task: task.into(),
            owner: "Unknown speaker 001".into(),
            due: "unknown".into(),
            at: "00:21".into(),
        }],
        open_questions: vec![],
        per_speaker: vec![],
    }
}

#[test]
fn write_then_reprocess_keeps_my_edits() {
    let dir = tempfile::tempdir().unwrap();
    let v = vault(dir.path());
    let mut notes = v.scan();
    let me = v.ensure_person(&mut notes, "p-0000", "Hisham", true).unwrap();
    v.ensure_person(&mut notes, "p-0001", "Unknown speaker 001", false).unwrap();
    let t = turns();
    let s = summary("Fix the login bug");
    let mut state = VaultState::default();

    // First run: there is no summary model.
    let mut w = MeetingWrite {
        meta: meta(),
        title_is_default: true,
        turns: &t,
        summary: SummaryContent::Pending("No summary model.".into()),
        warning: Some("The app got no sound from Microsoft Teams.".into()),
    };
    w.meta.status = Status::Processing;
    let first = v.write_meeting(&mut w, &notes, &mut state).unwrap();
    assert_eq!(first.meeting_name, "2026-12-15 Meeting 1830");
    assert!(first.meeting_path.ends_with("Meetings/2026/12/2026-12-15 Meeting 1830.md"));
    let text = std::fs::read_to_string(&first.meeting_path).unwrap();
    assert!(text.contains("status: processing"));
    assert!(text.contains("> [!warning] Sound problem\n> The app got no sound from Microsoft Teams.\n\n## Overview\n"));
    assert!(text.contains("Summary pending. No summary model."));
    v.add_meeting_link(&me.path, &first.meeting_name, None).unwrap();

    // Second run: the summary is ready. The note gets the LLM title.
    let notes = v.scan();
    let mut w =
        MeetingWrite { meta: meta(), title_is_default: true, turns: &t, summary: SummaryContent::Ready(&s), warning: None };
    let second = v.write_meeting(&mut w, &notes, &mut state).unwrap();
    assert_eq!(second.meeting_name, "2026-12-15 Team sync");
    assert_eq!(second.old_meeting_name.as_deref(), Some("2026-12-15 Meeting 1830"));
    assert_eq!(second.transcript_name, "2026-12-15 Team sync - transcript");
    assert!(!first.meeting_path.exists());
    v.add_meeting_link(&me.path, &second.meeting_name, second.old_meeting_name.as_deref()).unwrap();
    let person = std::fs::read_to_string(&me.path).unwrap();
    assert!(person.contains("- [[2026-12-15 Team sync]]") && !person.contains("1830"), "{person}");

    let text = std::fs::read_to_string(&second.meeting_path).unwrap();
    assert!(text.contains("\n# Team sync\n") && !text.contains("# Meeting 18:30"), "{text}");
    assert!(text.contains("status: processed"));
    assert!(text.contains("transcript: \"[[2026-12-15 Team sync - transcript]]\""));
    assert!(text.contains("### Login ([[2026-12-15 Team sync - transcript#^t-0002|00:20]])"));
    assert!(text.contains(
        "- [ ] Fix the login bug — [[Unknown speaker 001]] ([[2026-12-15 Team sync - transcript#^t-0002|00:20]]) ^lm-ai-001"
    ));
    let tr = std::fs::read_to_string(&second.transcript_path).unwrap();
    assert!(tr.contains("meeting: \"[[2026-12-15 Team sync]]\""));
    assert!(tr.contains("**[00:20] [[Unknown speaker 001]]:** I will fix the login bug. [▶](localminutes://open?meeting="));
    assert!(tr.contains("&t=20) ^t-0002"));

    // I edit the note: my notes, a frontmatter key, a tick, and I rename the note.
    let mine = text
        .replace("## My notes\n", "## My notes\nMy private text.\n")
        .replace("tags: [\"meeting\"]", "tags: [\"meeting\"]\nproject: apollo")
        .replace("- [ ] Fix the login bug", "- [x] Fix the login bug");
    let renamed = second.meeting_path.with_file_name("Apollo sync.md");
    std::fs::write(&renamed, mine).unwrap();
    std::fs::remove_file(&second.meeting_path).unwrap();

    // Re-process with a reworded task.
    let notes = v.scan();
    let s2 = summary("Fix the login bug today");
    let mut w =
        MeetingWrite { meta: meta(), title_is_default: true, turns: &t, summary: SummaryContent::Ready(&s2), warning: None };
    let third = v.write_meeting(&mut w, &notes, &mut state).unwrap();
    assert_eq!(third.meeting_path, renamed, "the app must not rename a note that I renamed");
    let text = std::fs::read_to_string(&renamed).unwrap();
    assert!(text.contains("My private text."));
    assert!(text.contains("project: apollo"));
    assert!(text.contains("- [x] Fix the login bug today"), "{text}");
    assert!(!v.root.join(OBSIDIAN_CONFIG_DIR).exists());
}

#[test]
fn deleted_blocks_are_not_added_again() {
    let dir = tempfile::tempdir().unwrap();
    let v = vault(dir.path());
    let t = turns();
    let s = summary("Fix it");
    let mut state = VaultState::default();
    let mut w =
        MeetingWrite { meta: meta(), title_is_default: false, turns: &t, summary: SummaryContent::Ready(&s), warning: None };
    let first = v.write_meeting(&mut w, &v.scan(), &mut state).unwrap();
    let text = std::fs::read_to_string(&first.meeting_path).unwrap();
    let a = text.find("<!-- lm:begin summary").unwrap();
    let b = text.find("<!-- lm:end summary -->").unwrap() + "<!-- lm:end summary -->".len();
    let without = format!("{}My own summary.{}", &text[..a], &text[b..]);
    std::fs::write(&first.meeting_path, &without).unwrap();
    let mut w =
        MeetingWrite { meta: meta(), title_is_default: false, turns: &t, summary: SummaryContent::Ready(&s), warning: None };
    v.write_meeting(&mut w, &v.scan(), &mut state).unwrap();
    let after = std::fs::read_to_string(&first.meeting_path).unwrap();
    assert!(after.contains("My own summary."));
    assert!(!after.contains("lm:begin summary"));
    assert!(after.contains("lm:begin actions"));
}

#[test]
fn link_replacement_stays_in_owned_parts() {
    let text = "---\ntype: meeting\nspeakers: [\"[[Old]]\"]\nnote: \"[[Old]]\"\n---\nI met [[Old]].\n<!-- lm:begin summary -->\n- **[[Old]]:** x [[Old|o]] [[Old#^a]]\n<!-- lm:end summary -->\nAgain [[Old]].\n";
    let out = replace_links_in_owned_parts(text, "Old", "New");
    assert_eq!(
        out,
        "---\ntype: meeting\nspeakers: [\"[[New]]\"]\nnote: \"[[Old]]\"\n---\nI met [[Old]].\n<!-- lm:begin summary -->\n- **[[New]]:** x [[New|o]] [[New#^a]]\n<!-- lm:end summary -->\nAgain [[Old]].\n"
    );
}

#[test]
fn update_file_writes_atomically_and_tracks_own_writes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.md");
    write_file(&p, "one").unwrap();
    assert!(is_own_write(&p, b"one"));
    assert!(update_file(&p, |t| Ok(Some(format!("{t} two")))).unwrap());
    assert!(is_own_write(&p, b"one two"));
    assert!(!is_own_write(&p, b"user text"));
    assert!(!update_file(&p, |_| Ok(None)).unwrap());
}

#[test]
fn reprocess_updates_the_title_that_the_app_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let v = vault(dir.path());
    let t = turns();
    let write = |id: &str, title: &str, state: &mut VaultState| {
        let mut s = summary("Fix it");
        s.title = title.into();
        let mut m = meta();
        m.lm_id = id.into();
        let mut w =
            MeetingWrite { meta: m, title_is_default: true, turns: &t, summary: SummaryContent::Ready(&s), warning: None };
        v.write_meeting(&mut w, &v.scan(), state).unwrap()
    };
    let (mut one, mut two) = (VaultState::default(), VaultState::default());
    write("m-1", "Minutes", &mut one);
    let b = write("m-2", "Minutes", &mut two);
    assert_eq!(b.meeting_name, "2026-12-15 Minutes (2)");
    // The same title again: the "(2)" note keeps its name, no error.
    assert_eq!(write("m-2", "Minutes", &mut two).meeting_name, "2026-12-15 Minutes (2)");

    // A note from an older version (no generated title in the state) and a better title.
    two.generated_title = None;
    let b = write("m-2", "Login bug", &mut two);
    assert_eq!(b.meeting_name, "2026-12-15 Login bug");
    let text = std::fs::read_to_string(&b.meeting_path).unwrap();
    assert!(text.contains("\n# Login bug\n"), "{text}");

    // I change the heading: it is the title from now on.
    std::fs::write(&b.meeting_path, text.replace("# Login bug", "# My title")).unwrap();
    let b = write("m-2", "Other", &mut two);
    assert_eq!(b.title, "My title");
    assert!(std::fs::read_to_string(&b.meeting_path).unwrap().contains("\n# My title\n"));
}

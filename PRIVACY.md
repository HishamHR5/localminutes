# Privacy and consent

LocalMinutes records meetings. This page tells you what it records, where the data is, and
what you must do before you record other people.

## You are responsible for consent

WARNING: In many countries and states, it is against the law to record a call without the
consent of the other people. Company rules can also forbid it.

1. Tell all participants before you record.
2. Do not record if a person does not agree.
3. Follow the rules of your company, for example for Teams or Zoom calls.
4. Ask a lawyer if you are not sure. This page is not legal advice.

The app helps you: **Ask before recording** is on by default. Each recording shows a sign in
the menu bar and a notification that reminds you to tell the others. The app itself does not
tell the other participants.

## What the app saves

All data stays on your Mac. There is no account and no server of LocalMinutes.

| Data | Place |
|---|---|
| Sound of the meeting app and of your microphone | `~/LocalMinutes/audio/`, or in your notes folder if you select this |
| Transcript, summary, tasks and names | Your notes folder, as Markdown files |
| Search index | `~/LocalMinutes/index.db` |
| Voiceprints: numbers that describe a voice, to know a speaker again | `~/LocalMinutes/voiceprints.json` and the search index |
| Technical logs. They can contain names of people and meetings | `~/LocalMinutes/logs/`, 14 files at most |
| Deleted meetings | `~/LocalMinutes/trash/` and `.trash` in your notes folder |

NOTE: In some countries, a voiceprint is biometric data with special rules.

The app does not encrypt these files. Use FileVault on your Mac.

## Internet connections

- The app has no telemetry, no analytics and no crash reports.
- Speech to text, summaries and questions run on your Mac, also without the internet.
- The app connects to the internet only when you download a model. The files come from GitHub
  and Hugging Face. These services see your IP address, as for each download.
- If your notes folder is in iCloud, Dropbox, OneDrive, Google Drive or Obsidian Sync, that
  service gets your notes. The app does not control this.

## How to delete your data

- **One meeting:** Click **Delete meeting**. The files go to the trash folders in the table.
  Delete them there to remove them fully. The voiceprints stay.
- **Recordings after some days:** Set this in **Settings**. The notes stay.
- **All data:** Quit the app. Delete `~/LocalMinutes` and the notes in your notes folder.

## Questions

Open an issue in this repository. Do not attach real recordings or transcripts.
For a security problem, follow [SECURITY.md](SECURITY.md).

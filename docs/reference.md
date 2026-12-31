# Models and settings

This page compares the models and explains the settings. To install the app, read
[the README](../README.md#install). For daily use, read [How to use LocalMinutes](how-to-use.md).

| Section | Content |
|---|---|
| [Models](#models) | Compare the speech models and the summary models |
| [Summaries](#summaries) | Processing settings, and how long a summary takes |
| [The main window](#the-main-window) | Each page of the app |
| [Supported apps](#supported-apps) | When the app asks to record |
| [Your data](#your-data) | Where the app saves your data |

## Models

The app downloads nothing on its own. Without models, it still records your meetings. It makes
the transcript and the summary after you download the models.

If a model is missing, you see a notification at the start, a badge at **Models**
in the sidebar (**Missing** or **Not ready**), and a line in the menu bar.

1. Open **Models** in the sidebar.
2. At **Speech to text**, click **Download** at one model.
3. At **Summaries**, click **Download** at one model.
4. To change a model later, click **Use this model** at a different installed model.
5. To free disk space, click **Delete** at a model, and then click **Delete** again.

| Speech model | Languages | Size |
|---|---|---|
| Parakeet TDT v3 (recommended) | English and 24 other European languages | 488 MB |
| Parakeet TDT v2 | English | 661 MB |
| Whisper large-v3 turbo | 99 languages. Slower | 1.0 GB |
| SenseVoice | Chinese, English, Japanese, Korean, Cantonese | 240 MB |
| Moonshine base | English | 287 MB |

All speech models also need the voice and speaker detection files (273 MB). They download with
the first speech model.

| Summary model | Memory of the Mac | Size |
|---|---|---|
| Qwen 3 8B (recommended) | 16 GB | 5.0 GB |
| Llama 3.2 3B | 8 GB | 2.0 GB |
| Qwen 3 4B | 8 GB | 2.5 GB |
| Gemma 4 E4B | 16 GB | 4.6 GB |
| Llama 3.1 8B | 16 GB | 4.9 GB |
| Qwen 3 14B | 24 GB or more | 9.0 GB |

To use a different model, click **Open folder** at **Your own model**. Put a model file (`.gguf`)
in this folder, and then open the **Models** page again.

NOTE: A download needs the internet. Without the internet, the page shows an error. Connect to
the internet, and then click **Download** again: the download continues where it stopped.

## Summaries

The summary, the search by meaning and **Ask** use an AI model that runs inside the app. You do not
install other software.

- The model starts when the app needs it. It stops after 5 minutes without work.
- It cannot connect to the internet. The app downloads the models, and only when you click **Download**.

If no summary model is installed, the app writes the transcript note with "Summary pending".
After you download a model, the app writes the summary.

### Processing settings

Open **Settings → Processing**.

| Setting | Choices |
|---|---|
| When to process | **After the meeting, when no meeting records** (default): processing waits while a recording runs. A new recording pauses the processing between steps. **Right after each meeting**: the summary is ready sooner, but the processing can run during your next call |
| Processing speed | **Normal** (default): the fastest. **Gentle**: the Mac stays cool and quiet, and the app uses less memory. The work takes about 4 times longer |

Measured on one Mac (M4 Pro, 24 GB) with a 60-minute test meeting:

| Step | Normal | Gentle |
|---|---|---|
| Speech to text | 2 min 35 s | 31 min 30 s |
| Find who spoke | 17 s | 13 s |
| Summary (4 parts) | 5 min 42 s | 4 min 45 s |
| Total | 8 min 37 s | 36 min 32 s |
| Memory of the summary model | 9.5 GB | 7.2 GB |

NOTE: The Mac sleeps when you close the lid. The processing stops during sleep and continues after.

## The main window

The main window opens when you start the app. You can also open it from the menu bar: **Open LocalMinutes**.

| Section | What you can do |
|---|---|
| Meetings | Read the summary. **Rename** changes the title. In the **Action items** tab you can tick, change and assign tasks. **Copy summary** and **Copy transcript** put plain text on the clipboard, for a Teams chat or an email. A card shows the voices without a name: play a sample, type the name, and the app knows the voice in later meetings. Play the meeting: click a transcript line to play both tracks from that time. **Delete meeting** moves the notes to the vault `.trash` folder and the audio to `~/LocalMinutes/trash` (you can restore both) |
| Search | Find words in all meetings ("Words"), or find text with the same meaning ("Meaning", needs the search model) |
| Ask | Ask a question about past meetings. The answer has links to the transcript lines |
| Action items | See the open tasks of all meetings, for one person or for everyone. Tick a task, or click **Edit** to change the text, the owner and the due date. The app writes the change to the meeting note |
| People | Play a voice sample and give an unknown speaker a name. Merge two entries of the same person |
| Models | Download, select and delete the speech models and the summary models |
| Settings | All settings: your name, the notes folder (Obsidian or a normal folder), recording, language, processing, audio files, search index |

During a recording, the sidebar shows a level bar for **Others** and for **Me**. If the bar for
**Others** stays empty for 60 s, the app shows a warning. If other people speak at that time, stop
the recording and start it again. When a track has no sound, the meeting note also has a warning.

Each transcript line in Obsidian ends with a ▶ link. A click opens the meeting in LocalMinutes and
plays from that line.

## Supported apps

| App | Starts when | Asks first | Setting |
|---|---|---|---|
| Microsoft Teams (also Teams Free) | Teams uses the microphone for 5 s | When **Ask before recording** is on | Always on |
| Zoom (desktop app) | Zoom uses the microphone for 5 s | When **Ask before recording** is on | **Detect Zoom calls** |
| WhatsApp (desktop app) | WhatsApp uses the microphone and the speaker for 5 s | Always | **Detect WhatsApp calls** |
| Google Meet (or another web call) | A browser uses the microphone for 5 s | Always | **Also detect calls in a web browser** |

When two apps are in a call at the same time, the order of the table selects the app.
A WhatsApp voice message uses only the microphone, so it does not start a recording.
Skype is not in the list: Microsoft retired it in May 2025 and replaced it with Teams Free.

NOTE: Zoom and WhatsApp are not yet checked with a real call. If the app does not see your call, open
an issue.

## Your data

| Path | Content |
|---|---|
| `~/LocalMinutes/settings.toml` | Settings |
| `~/LocalMinutes/index.db` | Search index. **Settings → Search index → Rebuild index** makes it again from your notes |
| `~/LocalMinutes/voiceprints.json` | The voices that the app knows |
| `~/LocalMinutes/audio/` | Recordings (default location) |
| `~/LocalMinutes/logs/` | Technical logs of the last 14 days |
| `~/LocalMinutes/pending/` | Notes that wait for your notes folder |
| `~/LocalMinutes/models/` | Speech models and summary models |

### Cloud sync

If your notes folder is in iCloud Drive, Dropbox, OneDrive or Google Drive, your
meeting notes go to that cloud service. The app shows a warning but does not
block it. **Obsidian Sync** also sends the notes to a cloud service. Audio stays
outside the notes folder by default.

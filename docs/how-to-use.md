# How to use LocalMinutes

This guide is for the daily use of the app. To install it, read [Install](../README.md#install).

WARNING: Tell all participants before you record. In many countries this is the law. Read
[PRIVACY.md](../PRIVACY.md).

## In short

1. Join a call. A small card shows at the top of the screen.
2. Click **Record**.
3. Leave the call. The recording stops on its own after about 1 minute.
4. Wait for the notification, and then read the summary in **Meetings**.

## Record a meeting

### A call that the app detects

| App | The card shows |
|---|---|
| Microsoft Teams, Zoom | When the app uses the microphone for 5 seconds |
| WhatsApp | When a call uses the microphone and the speaker for 5 seconds. Voice messages do not count |
| Google Meet or another call in a browser | When the browser uses the microphone for 5 seconds. Select **Record** only when it is a meeting |

- **Record** starts the recording. **Skip** ignores this call.
- If you do not answer, the app records nothing. After 10 seconds, a notification asks again.
- If the card is not visible, click the LocalMinutes icon in the menu bar. Then click
  **Meeting detected. Record it?…**.

CAUTION: For a call in a browser, the app records all the sound of the browser. Close the other
tabs that play sound.

### Start and stop it yourself

Click **Start recording** in the sidebar or in the menu bar. Click **Stop recording** to stop.
Use this if you clicked **Skip** and then want to record. It works with the apps in the table above.

### During the recording

- The menu bar shows a red dot and the time.
- The sidebar shows two level bars: **Others** and **Me**. They move when somebody speaks.
- If **Others** stays empty while other people speak, stop the recording and start it again.

### After the recording

The app makes the transcript, finds the speakers and writes the summary. The sidebar shows the
progress. A meeting of 60 minutes takes about 9 minutes on an M4 Pro. If a new recording starts,
the processing waits. If you close the lid, the processing stops and continues later.

## Give names to the voices

The app knows your voice, because the microphone has its own track. The other voices have no name
at first.

1. Open the meeting. A card tells you how many voices have no name.
2. Click **Give names**.
3. Play the sample of a voice.
4. Type the name, and then click **Save**.

You do this one time for each person. The app then knows the voice in later meetings.

If one person has two entries, open **People**, click **Merge…**, select the same person, and click
**Merge**.

## Read and change a meeting

| Job | What to do |
|---|---|
| Find a meeting | Type in **Filter meetings** above the list |
| Read the summary | Open the **Summary** tab |
| Hear a sentence again | Open the **Transcript** tab, and click the line |
| Go to another time | Drag the bar of the player. The buttons go 10 seconds back or forward |
| Play faster | Click **1×** in the player |
| Find a word in the transcript | Type in **Find in transcript** |
| Change the title | Click **Rename** |
| Send the summary to other people | Click **Copy summary**, and paste it in a chat or an email |
| Open the note file | Click the button with the arrow beside **Copy summary** |
| Make the summary again | Click **Re-process**. Your own text and ticks stay |
| Delete a meeting | Click the red bin. The files go to trash folders, so you can restore them |

CAUTION: A local model can make mistakes. Compare important decisions with the transcript.

## Action items

The summary contains the tasks of the meeting, with an owner and a due date if somebody said them.
The **Action items** page shows the tasks of all meetings.

- Click the check box when a task is done.
- Click **Edit** to change the text, the owner or the due date.
- Click the bin to delete a task. **Undo** puts it back.
- Select a **Person** to see only the tasks of that person.

## Find something in old meetings

### Search

| Choice | Use it when |
|---|---|
| **Words** | You know a word that somebody said |
| **Meaning** | You know the subject, but not the words. This needs the model **Nomic Embed Text** |

Click a result to open the meeting at that line.

### Ask

Type a question, for example "What did we decide about the release?". The answer can take up to
1 minute. It has links to the transcript lines: click them to check the answer. **Save answer**
writes the answer as a note.

## Your notes

Each meeting is a Markdown file in your notes folder, in `Meetings/<year>/<month>`. You can read and
change it in Obsidian or in a text editor.

- Write your own text in **My notes**, or anywhere outside the parts between `lm:begin` and `lm:end`.
- The app never changes your own text.
- In Obsidian, click ▶ at the end of a transcript line to hear it in LocalMinutes.

CAUTION: If the folder is in iCloud Drive, Dropbox, OneDrive or Google Drive, that service gets your
notes.

## Useful settings

Open **Settings**, change a value, and click **Save settings**.

| Setting | Use it to |
|---|---|
| **Ask before recording** | Record Teams and Zoom calls without the card. WhatsApp and browser calls always ask |
| **Detect Zoom calls**, **Detect WhatsApp calls**, **Also detect calls in a web browser** | Select the apps that the app detects |
| **Stop after silence** | Change the time between the end of a call and the end of the recording |
| **Processing speed: Gentle** | Keep the Mac cool and quiet. The processing takes about 4 times longer |
| **Delete audio after** | Delete recordings after a number of days. The notes stay |
| **Appearance** | Select light, dark or the same as macOS |

## Change a model

1. Open **Models**.
2. Click **Download** at a different model, and wait until it is installed.
3. Click **Use this model**.
4. To free disk space, click **Delete** at the old model.

[Models and settings](reference.md#models) compares the models.

## Problems and solutions

| Problem | Solution |
|---|---|
| No card shows when a call starts | Check that LocalMinutes runs (icon in the menu bar). In **Settings → Recording**, check **Detect meetings automatically**. In a full-screen call, use the notification or the menu bar |
| No notifications | In **System Settings → Notifications → LocalMinutes**, allow notifications |
| The other people are silent in the recording | In **System Settings → Privacy & Security → Screen & System Audio Recording**, allow LocalMinutes. Then quit the app and open it again |
| Your own voice is missing | In **System Settings → Privacy & Security → Microphone**, allow LocalMinutes |
| "Summary pending" | Open **Models**, and download a summary model. The app then writes the summary |
| No transcript | Open **Models**, and download a speech model. The app then processes the recording |
| "Your notes folder is not open" | In **System Settings → Privacy & Security → Files and Folders**, allow LocalMinutes. The app tries again every 5 seconds |
| Wrong name for a voice | Open **People**, and click **Rename**, or merge the two entries |
| Search does not find a new note | In **Settings → Search index**, click **Rebuild index** |
| Another problem | Look at the newest file in `~/LocalMinutes/logs`. Open an issue on GitHub, but do not attach real recordings, transcripts or logs with names |

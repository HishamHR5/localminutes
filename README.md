<div align="center">

<img src="docs/assets/logo.svg" width="96" height="96" alt="">

# LocalMinutes

**Meeting notes that stay on your Mac.**

LocalMinutes records your calls, writes down who said what, and gives you a summary with the
decisions and tasks. No bot joins the call. Nothing goes to the cloud.

[Install](#install) &nbsp;•&nbsp; [How it works](#how-it-works) &nbsp;•&nbsp; [User guide](docs/how-to-use.md) &nbsp;•&nbsp; [Models and settings](docs/reference.md) &nbsp;•&nbsp; [Privacy](PRIVACY.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/demo-dark.gif">
  <img src="docs/assets/demo-light.gif" width="820" alt="Animated demo with invented data. A call starts, and a small card asks: Record this call? After the call, the app shows a summary, three tasks with owners and dates, and the transcript. Then a question about past meetings gets an answer with links to the exact lines.">
</picture>

<sub>The demo shows the real app screens with an invented meeting.</sub>

</div>

## What it does

| Feature | What you get |
|---|---|
| 🎙️ **Records your calls** | It sees when a call starts in Microsoft Teams, Zoom, WhatsApp or Google Meet, and asks you first. |
| 🗣️ **Knows who spoke** | It writes a transcript with names. You name a new voice one time, and the app knows it in later meetings. |
| 📝 **Writes the summary** | You get an overview, the decisions, the open questions, and the tasks with owners and dates. |
| 💬 **Answers questions** | Ask "What did we decide about the release?" The answer links to the exact lines. |
| 📂 **Saves normal files** | Each meeting is a Markdown note in your [Obsidian](https://obsidian.md) vault or in a normal folder. The notes are yours. |
| 🔒 **Stays local** | The AI models run on your Mac. The app uses the internet only when you click **Download** to get a model. No account, no telemetry. |

> [!IMPORTANT]
> Tell all participants before you record a call. In many countries this is the law. Read [Privacy and consent](PRIVACY.md).

> [!NOTE]
> This is an early version (0.1.0), tested on one Mac. Zoom and WhatsApp are not yet checked with a real call.

## Install

There is no download yet. You build the app on your Mac with a few commands.

**You need:** a Mac with Apple Silicon (M1 or later), macOS 14.2 or later, and about 11 GB of free
disk space. 16 GB of memory is best. With 8 GB, use a small summary model.

### Step 1: Install the tools

You do this one time. Skip each tool that you have.

1. Install the Command Line Tools of Apple:

   ```bash
   xcode-select --install
   ```

2. Install Rust with the command on [rustup.rs](https://rustup.rs).
3. Install Node.js 24 from [nodejs.org](https://nodejs.org).
4. Install CMake with [Homebrew](https://brew.sh):

   ```bash
   brew install cmake
   ```

5. Open a new Terminal window. Make sure that each of the four tools shows a version:

   ```bash
   rustup --version && node --version && cmake --version && swift --version
   ```

### Step 2: Build the app

1. Get the source, and open its folder:

   ```bash
   git clone https://github.com/HishamHR5/localminutes.git && cd localminutes
   ```

2. Build the app. This takes about 2 minutes on an M4 Pro, plus the downloads:

   ```bash
   scripts/build-app.sh
   ```

3. Copy the app to your Applications folder, and open it:

   ```bash
   ditto target/release/bundle/macos/LocalMinutes.app /Applications/LocalMinutes.app && open /Applications/LocalMinutes.app
   ```

### Step 3: Set it up

1. In the settings window, type your name.
2. Select your Obsidian vault, or click **Create a folder for me**. Then click **Save settings**.
3. Click the LocalMinutes icon in the Dock, and open **Models** in the sidebar.
4. Click **Download** at the recommended models:

   | Model | Used for | Size |
   |---|---|---|
   | Parakeet TDT v3 | Transcripts | 0.8 GB, with the speaker detection |
   | Qwen 3 8B (8 GB Mac: Qwen 3 4B) | Summaries and **Ask** | 5.0 GB (2.5 GB) |
   | Nomic Embed Text | Search by meaning (optional) | 0.3 GB |

5. Make a test: click **Start recording**, speak for 20 seconds, and click **Stop recording**.
6. Click **Allow** each time macOS asks for a permission.

Your first note shows in **Meetings**. 🎉 Now read [How to use LocalMinutes](docs/how-to-use.md).

<details>
<summary><b>Update the app</b></summary>

1. Click the LocalMinutes icon in the menu bar, and then click **Quit LocalMinutes**.
2. In the `localminutes` folder, get the new source and build it:

   ```bash
   git pull && scripts/build-app.sh
   ```

3. Move the old app from Applications to the Trash.
4. Do the last instruction of step 2 again.

Your notes, recordings, settings and models stay. macOS can ask for the permissions again.

</details>

<details>
<summary><b>Remove the app</b></summary>

1. Quit the app, and move it from Applications to the Trash.
2. To remove all data, delete the folder `~/LocalMinutes`.

WARNING: `~/LocalMinutes` contains your recordings, voiceprints and models. You cannot restore them
after you empty the Trash. Your notes are in your notes folder: they stay.

</details>

<details>
<summary><b>Problems during the installation</b></summary>

| Problem | Solution |
|---|---|
| `cmake is necessary` | Install CMake (step 1) |
| `cargo: command not found` or `rustc: command not found` | Open a new Terminal window. If the message shows again, install Rust |
| A model download stops | Connect to the internet, and click **Download** again. It continues where it stopped |
| Another problem | Open an issue. Add the last 20 lines of the Terminal, and remove private data first |

For problems when you use the app, see [the user guide](docs/how-to-use.md#problems-and-solutions).

</details>

## How it works

<picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/how-it-works-tall-dark.svg">
  <source media="(max-width: 600px)" srcset="docs/assets/how-it-works-tall-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/how-it-works-dark.svg">
  <img src="docs/assets/how-it-works-light.svg" width="100%" alt="On your Mac, the sound of the meeting app and your microphone go to Record. Transcribe writes the text and the speakers. Summarize uses a local AI model. The result is Markdown notes. You find them again with Search and Ask in the app window.">
</picture>

1. **Record.** The app saves two sound tracks: one for the other people, one for you.
2. **Transcribe.** A speech model writes the text. A second model finds who spoke, and compares the voices with the people you know.
3. **Summarize.** A language model on your Mac writes the title, the summary and the tasks.
4. **Save.** The app writes Markdown notes. It changes only its own parts of a note, so your edits stay.
5. **Find.** You search your meetings, or ask a question. The answer links to the exact lines.

## Learn more

| Document | Content |
|---|---|
| [How to use LocalMinutes](docs/how-to-use.md) | Record, names, summaries, search, settings, problems |
| [Models and settings](docs/reference.md) | Compare the models, speed, supported apps, where your data is |
| [Privacy and consent](PRIVACY.md) | What the app saves, and what you must do |

**Do you have a problem or an idea?** Open an issue. Do not attach real recordings or transcripts.
For a security problem, follow [SECURITY.md](SECURITY.md).

## License

Copyright (C) 2026 Hisham Rs

LocalMinutes is free software: you can use, change and share it under the terms of the
GNU General Public License, version 3 only. It comes with no warranty. See [LICENSE](LICENSE).

The app contains `llama-server` of llama.cpp and other libraries with their own licenses. See
[the licenses of the engine](apps/desktop/src-tauri/licenses/llama.cpp.txt). The models are not
part of this project. Each model has its own license on its download page.

LocalMinutes has no connection to Microsoft, Zoom, WhatsApp, Google or Obsidian. These names
are trademarks of their owners.

# Security policy

LocalMinutes records meetings and keeps the audio, the transcripts and the notes on your
Mac. A security problem in this app can expose private conversations. Please report
problems privately, as this page tells you.

## Supported versions

LocalMinutes is in an early stage. Only the latest release gets security fixes.

| Version | Supported |
| ------- | --------- |
| 0.1.x (latest release) | :white_check_mark: |
| Older builds and builds from source with local changes | :x: |

## Report a vulnerability

Do not report a vulnerability in a public issue, a discussion or a pull request.

1. Open the **Security** tab of this repository.
2. Click **Report a vulnerability**. This opens a private security advisory. Only you
   and the maintainer can see it.
3. Write the version (menu bar icon > **About**, or `localminutes --version`) and your
   macOS version.
4. Write the steps that show the problem. Add a proof of concept if you have one.
5. Write the effect: what an attacker can read, change or run.

NOTE: Do not attach real meeting recordings or transcripts. Use a short test recording.

## What happens next

| Step | Time |
|---|---|
| We confirm that we received your report | In 7 days or less |
| We tell you if we accept or decline the report, and why | In 14 days or less |
| We send you a status update while we work on a fix | Every 14 days or less |
| We publish a fix and a security advisory | When the fix is ready. We agree the date with you. |

If we accept the report, we credit you in the advisory, unless you do not want this.
If we decline the report, we tell you the reason. You can then disclose it as you choose.

## Scope

These problems are in scope:

| Area | Example |
|---|---|
| The "local only" promise | The app sends data to a host other than `127.0.0.1` / `localhost`. Only a **Download** click on the Models page or the `download-models` command may connect to the internet. |
| Recording without consent | The app records with no notification, no menu bar indicator, or without your answer when **Ask before recording** is on. |
| `localminutes://` links | A link from a web page or another app reads or changes data, or opens a file outside the app's folders. |
| File paths | The app reads, writes or deletes a file outside the vault, the app data folder (`~/LocalMinutes`) or the audio folders. The app writes to the Obsidian `.obsidian/` folder. |
| The app's commands | The UI (webview) can make the backend do more than the UI needs. |
| The model download | A changed or redirected download is accepted. |
| Your edits to notes | The app overwrites text in a note outside the parts that it owns. |

These problems are out of scope:

| Area | Why |
|---|---|
| llama.cpp, macOS and the apps that you record (Teams, Zoom, WhatsApp, browsers) | Report them to their own projects. |
| Text in a meeting that changes the summary (prompt injection) | A known limit. The model cannot run actions or read files. |
| Builds that are not signed or notarized | A known open item. |
| An attacker who already controls your macOS user account | This person can read the vault and the audio files directly. |

# Interview Monk — Real-time AI interview assistant

[**Download Interview Monk 1.0.0 for Windows x64**](https://github.com/anthonyanup-js/interview_monk/releases/download/v1.0.0/Interview-Monk-Windows-x64.exe) · [Release notes and SHA-256 checksum](https://github.com/anthonyanup-js/interview_monk/releases/tag/v1.0.0)

**Interview Monk helps you answer technical and HR questions during live interviews.** It transcribes speech in English and displays suggested answers as your chosen AI model writes them. Each answer draws on your résumé, the job description and the conversation so far.

> **Screen-share protection on Windows**
>
> Keep Interview Monk visible on your desktop while compatible screen-sharing and recording tools leave it out of the picture. The app requests this automatically at startup. [Check what viewers can see](#screen-share-protection) before you share.

[Run on Windows](#run-on-windows) · [First session](#your-first-session) · [During the interview](#during-the-interview) · [Shortcuts](#keyboard-shortcuts) · [Troubleshooting](#troubleshooting) · [Developer guide](#developer-guide)

![Interview Monk answering a stack versus queue question with a Python example and a Copy button](docs/screenshots/chat.png)

**On a live call**, select **Speaker** and click the speaker icon to start listening. When the interviewer asks “Why did you use a cache?”, the transcript appears in chat and the suggested answer starts streaming. If they follow up with “How did you measure the improvement?”, that question waits in the queue until the first answer finishes.

Use Interview Monk where AI assistance is permitted. Get permission before transcribing other people or sharing interview content with a provider.

## What you can do

| If you want to… | Use… |
| --- | --- |
| Keep your interview notes out of a shared screen | [Automatic capture exclusion](#screen-share-protection) on supported Windows systems |
| Follow a live interview call | **Speaker** to transcribe the interviewer through your computer’s default audio output |
| Speak a question instead of typing | **Microphone** to transcribe your voice |
| Keep up with quick follow-ups | The **queue** to reorder or remove waiting transcripts while an answer streams |
| Walk through a coding problem | **Technical** mode, screenshot attachments and copyable code examples |
| Answer a question about your experience | **HR** mode with your résumé and the job description |
| Compare answers | The **model selector** to switch models without starting over |

## Screen-share protection

On **Windows 10 version 2004 or later, including Windows 11**, Interview Monk asks Windows to exclude its window from screen captures. You can still see the app on your own desktop. Check the bottom-left corner of the app for the result.

| Status | What it means |
| --- | --- |
| **Exclusion requested** | Windows accepted the setting. Some sharing tools may still show the window. |
| **Capture protection unavailable** | The setting could not be applied. Assume viewers can see the window. |
| **May appear in screen shares** | On macOS, Interview Monk does not request capture exclusion. |

**Before sharing**, start a private test call and check the shared view from a second device. Use the same sharing tool and mode you plan to use. If you need to keep notes private, share only the specific window you want others to see. Lowering opacity alone does not hide the app from viewers.

## Run on Windows

**For Windows 10 or 11 on an x64 PC, copy just `Interview-Monk-Windows-x64.exe` and double-click it.** Get the prebuilt file from the person sharing the app or check [GitHub Releases](https://github.com/anthonyanup-js/interview_monk/releases). A source-code ZIP does not include the EXE.

- The launcher opens the app without a setup wizard. It includes the Microsoft WebView2 offline installer and runs it automatically if needed. The first launch may take a little longer.
- If you see a request for Rust, Cargo or Node.js, check the filename. **Build Windows Installer.cmd** [creates the EXE](#build-the-one-click-exe) on a developer’s computer. On the receiving PC, open **Interview-Monk-Windows-x64.exe** directly.
- The launcher saves the app under `%LOCALAPPDATA%\Interview Monk\OneClick` and uses a profile folder for your Windows account. Profiles and API keys do not travel with the EXE. Enter your keys on the new PC.

The release is for **64-bit Intel and AMD** computers. Windows on ARM, 32-bit Windows and Windows S mode are not supported. Windows must allow apps to run from your local app folder. This release is unsigned, so Windows may warn about the publisher. Verify the download against the SHA-256 checksum on the release page and follow your organization’s software rules.

### What to have ready

- **Internet access and one answer service.** Choose [Google Gemini](https://aistudio.google.com/apikey) or [OpenRouter](https://openrouter.ai/keys). Sign in to your chosen service, create an API key and copy it. An API key is a private code that lets the app use your account.
- **Optional voice input.** Create a key in the [Deepgram console](https://console.deepgram.com/) if you want to use your microphone or computer audio. For typing and screenshots, skip this key.
- **Your résumé and the job description.** Have both ready as text or files. To check your setup before the call, use the [sample text below](#6-add-your-résumé-and-job-description).

> **Costs and privacy**
>
> Answer and transcription services may charge for use. Check your account limits before starting. Keep keys private and only use audio, documents and screenshots you have permission to share.

## Your first session

The screenshots show the app's actual React interface rendered in Edge using sample data in place of live desktop services. Names, models, answers and timings are examples. Click any screenshot to see it at full size.

### 1. Choose a profile

Enter a username and select **Continue**. Use the same name next time to reuse your saved keys. For a new name, **Create profile** asks you to confirm it. Select **Back** to correct a typo or **Continue** to reserve it for your computer account.

| Welcome | Create profile |
| --- | --- |
| ![Welcome screen with the username Alex](docs/screenshots/welcome.png) | ![Confirmation before reserving a local profile](docs/screenshots/profile.png) |

### 2. Decide whether to use voice

For the quickest start, select **Skip for manual chat**. You can still type questions and attach screenshots. To enable live transcription, paste your Deepgram key, select **Save**, then **Continue**. Listening starts only when you turn it on in chat.

![Deepgram key entry with the option to skip listening](docs/screenshots/deepgram.png)

### 3. Choose who answers

Choose **Google Gemini** to send questions directly to Google. Choose **OpenRouter** to pick from models offered by different providers. Paste the key from that service and select **Save**, then **Continue**. You only need the key for the service you choose.

| Enter a key | Manage a saved key |
| --- | --- |
| ![Answer provider choices and an empty key field](docs/screenshots/provider.png) | ![Saved key hidden with Reveal, Edit and Remove controls](docs/screenshots/saved-key.png) |

**Reveal** shows the saved key. **Edit** replaces it. **Remove** deletes the saved copy from this computer. Avoid revealing keys during screen sharing.

### 4. Pick a model

The model is the AI that writes the answers. Search by name, select a result, then choose **Continue**. If you plan to send screenshots, use the **Vision** filter and choose a model that supports images. **Refresh** checks the provider's list again.

A model can appear in the list even if your account can't use it. OpenRouter requests use the model ID you select. If OpenRouter reports a different model, the app stops that response.

![Model search, vision filter and model details](docs/screenshots/models.png)

### 5. Choose your interview style

- **Technical** covers coding, system design and questions like “Why did you use Redis for this project?”
- **HR** covers experience, teamwork and career goals. An interviewer might ask “Tell me about a time you had to explain a technical trade-off.”

The choice guides the answer style. You can ask other kinds of questions in either mode.

![Technical and HR interview choices](docs/screenshots/interview.png)

### 6. Add your résumé and job description

Use **TXT**, **DOCX** or a **PDF with selectable text**. A quick check for a PDF is to try copying one sentence. If you can't, paste a typed version instead. Remove personal details you don't want included in requests.

Choose a file for each box or paste the text. Check both previews, tick both review boxes and select **Review texts & continue**. The job description is sometimes shortened to **JD** in the app.

![Résumé and job description previews with both review boxes selected](docs/screenshots/documents.png)

<details>
<summary>Use these sample documents to check your setup</summary>

**Résumé**

> Alex Morgan, backend developer. Built a Python API for a delivery team. Added a Redis cache and reduced typical response time from 400 ms to 160 ms.

**Job description**

> Backend engineer. Build Python APIs and improve reliability. Explain performance trade-offs to teammates and own production issues.

To check that the app is using the résumé, ask “How much faster did the API get?” The sample figures show a 60% reduction in response time.

</details>

### 7. Review and start

Open the résumé and job description summaries to check what the app will use. **Context fit** tells you whether the model has room for your material and an answer. If space is tight, shorten the documents or choose a model with more room. Review **Data destinations**, make any corrections with the edit buttons, then select **Start session**.

![Setup summary showing the model, document summaries, data destinations and Start session button](docs/screenshots/ready.png)

## During the interview

### Type, follow up and switch models

- Type at the bottom. Press **Enter** or click the **up arrow** to send. Use **Shift + Enter** for a new line.
- Answers appear as they are written. Use **Copy** above a code block to copy the example. Scroll up to read previous answers and return to the bottom to follow new text.
- The model menu at the top changes the **next** answer within the same provider. The current reply, conversation and queue stay in place.
- **First text** measures how long an answer took to start. **After speech** estimates the time since the last spoken word, including transcription and waiting in the queue.

### Listen and manage follow-ups

Choose **Microphone** for your voice or **Speaker** for the computer's default audio output. Click the icon next to the menu to start. Allow audio access if prompted. Click it again to stop before switching sources.

> **Auto-send includes greetings and statements.** While listening, every finalized transcript goes to your selected model. Speaker audio can include notifications and other apps. Stop listening before private conversations.

![Active speaker listening with two transcripts waiting and the square cancel button](docs/screenshots/queue.png)

If you pause halfway through a sentence, **Listening for more…** means the app is waiting briefly to join the next words. If an unfinished draft remains, use **Edit** or **Dismiss**.

| Action | What happens |
| --- | --- |
| A new transcript arrives while a reply is streaming | The new transcript waits in line. |
| **Answer next** | Moves a waiting transcript to the front without interrupting the current reply. |
| **Remove** | Skips that waiting transcript. |
| **Esc** or the **stop square** | Cancels the current reply. The next queued transcript can start. |
| Type a new question and press **Enter** during a reply | Interrupts the reply and sends your new question. The earlier question stays in context. |

### Ask about a screenshot

Bring the window you want to capture to the front. Click the **camera** or press **Ctrl + Shift + X** on Windows. The app captures the topmost other window. Review the thumbnail and use **Retake** or **Remove** if needed. Edit the suggested question and press **Send** when ready. Capturing the image alone doesn't send it to the answer provider.

![Chat with an attached screenshot, preview, Remove and Retake controls](docs/screenshots/screenshot.png)

### Keep the window out of the way

<img src="docs/screenshots/circle.png" width="64" alt="Compact Interview Monk circle with a Stop button">

Choose **Minimize to circle** to shrink the always-on-top window. Drag the circle to move it and click it to restore the window. While listening, **Stop** on the circle stops audio capture. The tray menu also offers listening controls.

Use **End session** beside the camera when you're finished. Save any answers you need first. Ending the session clears the conversation and documents.

## Keyboard shortcuts

Open **Shortcuts** in the title bar. Select **Change**, then press the new key combination. **Restore defaults** resets the list. Changes last for the current session. A **global** shortcut works while another app has focus. If another app has claimed the keys, use the shortcut inside Interview Monk or choose a different combination.

| Action | Windows | macOS |
| --- | --- | --- |
| Capture a screenshot | Ctrl + Shift + X | Cmd + Shift + X |
| Collapse or restore | Ctrl + Shift + C | Cmd + Shift + C |
| Make the window more transparent | Ctrl + Shift + ↓ | Cmd + Shift + ↓ |
| Make the window less transparent | Ctrl + Shift + ↑ | Cmd + Shift + ↑ |
| Reset opacity | Ctrl + Shift + 0 | Cmd + Shift + 0 |

![Shortcuts panel showing all five actions and registration status](docs/screenshots/shortcuts.png)

## What gets saved or shared?

| Information | Where it goes |
| --- | --- |
| Profile and keys | The profile stays on this computer. Keys are saved in the operating system's credential storage. Anyone using your unlocked account may be able to reveal them. |
| Voice | Deepgram receives English audio from the selected source while listening is active. |
| Chat and documents | The answer provider receives the question, session settings, résumé and job summaries, relevant excerpts and conversation context. OpenRouter can forward requests to the model provider. |
| Screenshots | The selected answer provider receives the attached image when you send it. |

Long chats use recent exchanges and a short local recap of older messages. Restate exact numbers or wording if they matter. Session content is kept in memory and cleared locally when you end the session. Each external service has its own data retention practices.

## Troubleshooting

| Problem | Try this |
| --- | --- |
| I can't see the listening controls | Check that you saved a Deepgram key and didn't choose manual chat. |
| The wrong sound is being transcribed | Stop listening. Check the computer's default microphone or output device, choose the matching source and restart listening. |
| The model isn't available | Refresh the model list. Check that your key belongs to the provider you selected and your account has access and any required credits. Choose another listed model if needed. |
| I can't continue past documents | Check that both boxes contain readable text and both review boxes are ticked. |
| The screenshot won't send | Choose an image-capable model, wait for the preview and include a question. |
| A shortcut doesn't work outside the app | Open **Shortcuts** and look for **Global shortcut active**. Reassign any unavailable combination. |

## Developer guide

Interview Monk uses **Tauri 2**, **Rust**, **React**, **TypeScript** and **Vite**. The [React interface](src/) handles setup, chat and keyboard controls. The [Rust backend](src-tauri/src/) handles audio capture, transcription, requests, credentials and session state. See the [latency measurements](docs/latency.md) for live and offline test coverage.

### Run from source

1. Install Git, Node.js 22.12 or newer with npm, and Rust. On Windows, install Visual Studio Build Tools with **Desktop development with C++** and the Microsoft Edge WebView2 Runtime. On macOS, install Xcode Command Line Tools.
2. Clone the repository and install the versions in the lockfile.

   ```sh
   git clone https://github.com/anthonyanup-js/interview_monk.git
   cd interview_monk
   npm ci
   ```

3. Prepare the shared profile folder once. Run the command for your system from the repository root.

   **Windows PowerShell as administrator**

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\provision-profiles-windows.ps1
   ```

   **macOS Terminal**

   ```sh
   sudo sh ./scripts/provision-profiles-macos.sh
   ```

4. Return to a normal terminal in the repository folder and launch the desktop app. The first Rust build can take several minutes.

   ```sh
   npm run tauri dev
   ```

### Build the one-click EXE

On a Windows x64 development PC with Node.js, Rust and the C++ build tools listed above, double-click **Build Windows Installer.cmd** in the project folder. You can skip the shared profile setup when you only want to build the EXE.

1. The script installs missing project packages and compiles the app. On the first build it downloads the NSIS packaging tools and Microsoft's offline WebView2 installer. Keep the build PC online.
2. Wait for **Ready to share**. The first build can take several minutes. Later builds reuse the downloaded tools.
3. Open the **artifacts** folder and copy **Interview-Monk-Windows-x64.exe** to the other PC. That's the only file you need to share.

If you prefer a terminal, run these commands from the project folder. After the first build, you can skip `npm ci` unless the project dependencies change.

```sh
npm ci
npm run package:oneclick
```

The launcher includes the compiled desktop app, frontend and offline runtime installer. The smaller executable in the Rust build folder does not include the offline runtime installer.

To test startup, close Interview Monk and run the following in PowerShell. The test launches a copy from an empty folder with only Windows directories on its search path. It checks the app and WebView2 processes and leaves the app open. To test the missing-runtime path, run this on a fresh Windows test machine without WebView2. The launcher will install the runtime there.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\test-one-click.ps1
```

### Test a change

```sh
npm run build
node scripts/check-chat.cjs
cargo check --manifest-path src-tauri/Cargo.toml --locked
cargo test --manifest-path src-tauri/Cargo.toml --locked --features portable --lib
```

<details>
<summary>Optional live Windows audio test — uses external services and may cost credits</summary>

The test plays a question and sends speaker and microphone audio to Deepgram. When it recognizes both keywords, it sends a fixed question to Gemini. Use a private test environment. Set `MONK_TEST_PROFILE` to your profile digest and supply `MONK_TEST_GEMINI` through your local environment. Keep secrets out of source control.

```sh
cargo test --manifest-path src-tauri/Cargo.toml --lib live_audio_test -- --ignored --nocapture
```

If echo cancellation blocks the laptop's own playback, read “What is the difference between a stack and a queue?” when the microphone test begins.

</details>

### Contribute

When reporting a bug, include your operating system, the screen you were on, the steps to reproduce it and the expected result. Remove keys, personal documents and private transcripts from logs and screenshots. For a UI change, include a screenshot with sample data and list the checks you ran.

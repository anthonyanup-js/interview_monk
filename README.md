<img src="src-tauri/icons/128x128.png" width="72" alt="Interview Monk app icon">

# Interview Monk

**Real-time AI assistance for technical and HR interviews.** Interview Monk transcribes English speech from your microphone or computer audio and displays suggested answers as they’re written. It uses your résumé, the job description and the conversation so far to answer follow-up questions.

[**Download v1.0.0 for Windows x64**](https://github.com/anthonyanup-js/interview_monk/releases/download/v1.0.0/Interview-Monk-Windows-x64.exe) · [Release notes and checksum](https://github.com/anthonyanup-js/interview_monk/releases/tag/v1.0.0)

| I want to… | Start here |
| --- | --- |
| Use Interview Monk on my PC | [User guide](#user-guide) |
| Build a new Windows EXE from source | [Developer guide](#developer-guide) |

**Screen-share protection** is automatic on supported Windows systems. Some sharing tools may still show the app. [Check the shared view](#screen-share-protection) before your call.

![Interview Monk answering a technical question with a Python example](docs/screenshots/chat.png)

## User guide

### Download and open the app

1. On a **Windows 10 or 11 PC with an Intel or AMD x64 processor**, [download Interview-Monk-Windows-x64.exe](https://github.com/anthonyanup-js/interview_monk/releases/download/v1.0.0/Interview-Monk-Windows-x64.exe).
2. Open **File Explorer → Downloads** and double-click **Interview-Monk-Windows-x64.exe**.
3. Wait for **Welcome**. The first launch may take longer if the app needs to install the included Microsoft WebView2 runtime.

That’s the only file you need. You can copy it to another supported PC and enter your keys there. No terminal, Rust or Node.js is needed to run it.

<details>
<summary>Windows compatibility and download verification</summary>

Windows on ARM, 32-bit Windows and S mode are unsupported. Windows must allow the app to run from `%LOCALAPPDATA%\Interview Monk\OneClick`.

Version 1.0.0 is unsigned, so Windows may warn about the publisher. To check the download, open **Downloads** in File Explorer, type `cmd` in the address bar and press **Enter**. Run this command and compare the result with the [published SHA-256 checksum](https://github.com/anthonyanup-js/interview_monk/releases/tag/v1.0.0).

```bat
certutil -hashfile "Interview-Monk-Windows-x64.exe" SHA256
```

If the values differ, do not open the file. Follow your organization’s software policy.

</details>

### Start your first session

Have an internet connection, your résumé and the job description ready. An **API key** is a private code that lets the app use a service through your account. These services may charge for use.

| What you want to do | Keys you need |
| --- | --- |
| Type questions or attach screenshots | **One** key from [Google Gemini](https://aistudio.google.com/apikey) or [OpenRouter](https://openrouter.ai/keys) |
| Also transcribe live audio | Your answer service key **plus** a [Deepgram key](https://console.deepgram.com/) |

Sign in to the service you choose, create a key and copy it. Then follow these screens in order.

1. **Welcome** — Enter a username and select **Continue**. Confirm a new profile if prompted. Use the same username next time to reuse saved keys.
2. **Deepgram** — Paste your key and select **Save → Continue**. For typing and screenshots only, choose **Skip for manual chat**.
3. **Answer provider** — Select the service that issued your Gemini or OpenRouter key. Paste the key and select **Save → Continue**.
4. **Model** — Choose the AI that will answer your questions. For screenshots, select a model with **Vision** support. Select **Continue**.
5. **Interview type** — Select **Technical** for coding and system design or **HR** for experience and career questions. Either mode accepts other questions.
6. **Résumé and job description** — Paste both texts or upload TXT, DOCX or text-based PDF files. Check both previews, tick both review boxes and select **Review texts & continue**.
7. **Setup summary** — Check the document summaries, model and data destinations. Select **Start session** to open chat.

<details>
<summary>See all seven setup steps with screenshots</summary>

These screenshots show the app interface rendered in Edge with sample data. Your available models and account details may differ.

**1. Welcome and profile confirmation**

| Enter your username | Confirm a new profile |
| --- | --- |
| ![Username entry](docs/screenshots/welcome.png) | ![Create profile confirmation](docs/screenshots/profile.png) |

**2. Live audio or manual chat**

Saving a Deepgram key enables listening. Audio capture starts only when you turn it on in chat.

![Deepgram key and Skip for manual chat option](docs/screenshots/deepgram.png)

**3. Answer provider and saved keys**

Gemini sends requests directly to Google. OpenRouter can forward them to the selected model provider. Use **Edit** to replace a key or **Remove** to delete the local copy. Avoid using **Reveal** while sharing your screen.

| Choose a provider | Manage a saved key |
| --- | --- |
| ![Answer provider selection](docs/screenshots/provider.png) | ![Saved key controls](docs/screenshots/saved-key.png) |

**4. Model selection**

Search by name or use the Vision filter. **Refresh** requests a new model list. Your account still needs access to the model you choose.

![Model search and vision filter](docs/screenshots/models.png)

**5. Interview type**

The choice guides the style of the suggested answers.

![Technical and HR options](docs/screenshots/interview.png)

**6. Document review**

The app shortens “job description” to **JD**. If a PDF preview is empty, try copying a sentence from the original. A scanned document may require you to paste the text manually.

![Résumé and job description previews](docs/screenshots/documents.png)

**7. Final review**

**Context fit** tells you whether the model has room for your documents and an answer. If space is tight, shorten the documents or choose a model with more room.

![Setup summary and Start session button](docs/screenshots/ready.png)

</details>

<details>
<summary>Try the setup with sample documents</summary>

**Résumé**

> Alex Morgan, backend developer. Built a Python API for a delivery team. Added a Redis cache and reduced typical response time from 400 ms to 160 ms.

**Job description**

> Backend engineer. Build Python APIs and improve reliability. Explain performance trade-offs to teammates and own production issues.

Ask “How much did the response time drop?” The sample figures show a reduction of 240 ms, or 60%.

</details>

### During an interview

Use AI assistance where permitted. Get permission before transcribing other people or sharing interview material with a provider.

**To listen to a call**, select **Speaker** at the bottom of chat and click the speaker icon. For your own voice, select **Microphone** and click the microphone icon. Click the icon again to stop before changing sources.

> **Auto-send includes greetings and statements.** Every finalized transcript goes to your selected model. Speaker captures your default audio output, including sounds from other apps.

| Action | What happens |
| --- | --- |
| Type a question and press **Enter** | Sends immediately. If a reply is in progress, it stops. The previous question stays in context. |
| Press **Shift + Enter** | Adds a new line. |
| Another transcript arrives during an answer | It waits in the queue. **Answer next** moves it to the front. **Remove** skips it. |
| Press **Esc** or click the **stop square** | Cancels the current answer and lets the next queued transcript start. |
| Change the model at the top | The next reply uses the new model from the same provider. Your history and queue stay in place. |
| Click the **camera** or press **Ctrl + Shift + X** | Captures the topmost other window. Review the preview and question, then press **Send**. |
| Select **End session** | Stops listening and clears the chat and documents. Copy anything you want to keep first. |

<details>
<summary>See the queue, screenshot preview and compact window</summary>

**Live transcripts and timing**

“Listening for more…” means the app is waiting briefly for the rest of a sentence. If a draft remains unfinished, use **Edit** or **Dismiss**. **First text** measures how long the reply took to start. **After speech** includes transcription and queue time. Use **Copy** above a code block to copy it.

![Live transcription with two questions waiting in the queue](docs/screenshots/queue.png)

**Screenshot review**

Use **Retake** or **Remove** if you captured the wrong window. The screenshot is sent only when you submit it.

![Screenshot preview with Retake and Remove buttons](docs/screenshots/screenshot.png)

**Compact window**

<img src="docs/screenshots/circle.png" width="64" alt="Compact window with Stop button">

Select **Minimize to circle** to shrink the always-on-top window. Drag the circle to move it or click to restore it. You can stop listening from the circle or the system tray.

</details>

### Screen-share protection

On Windows 10 version 2004 and later, including Windows 11, Interview Monk requests that Windows exclude the app from screen captures. Check the message at the bottom left.

| Status | Meaning |
| --- | --- |
| **Exclusion requested** | Windows accepted the request. Check the actual shared view on a second device before relying on it. |
| **Capture protection unavailable** | Assume the app is visible to viewers. |
| **May appear in screen shares** | The macOS build does not request capture exclusion. |

For private notes, share only the intended window. Changing opacity alone does not hide the app from viewers.

### Shortcuts, privacy and troubleshooting

<details>
<summary>Keyboard shortcuts</summary>

Open **Shortcuts → Change** to record a new combination for this session. **Global shortcut active** means the keys also work while another app has focus. Use **Restore defaults** to reset the list.

| Action | Windows | macOS |
| --- | --- | --- |
| Take a screenshot | Ctrl + Shift + X | Cmd + Shift + X |
| Collapse or restore | Ctrl + Shift + C | Cmd + Shift + C |
| Decrease opacity | Ctrl + Shift + ↓ | Cmd + Shift + ↓ |
| Increase opacity | Ctrl + Shift + ↑ | Cmd + Shift + ↑ |
| Reset opacity | Ctrl + Shift + 0 | Cmd + Shift + 0 |

![Shortcut settings and availability](docs/screenshots/shortcuts.png)

</details>

<details>
<summary>What gets saved or shared?</summary>

- **Profile and keys** stay on the computer. The operating system stores saved keys. Anyone using your unlocked account may be able to reveal them.
- **Audio** goes to Deepgram while listening is active.
- **Answer requests** include your question, session settings, résumé and job summaries, relevant excerpts and conversation context. Longer chats use recent exchanges and a short local recap. Repeat any exact details you need from earlier messages.
- **Ending a session** clears local chat and document data. External providers have their own retention policies.

</details>

<details>
<summary>Common problems and fixes</summary>

| Problem | What to check |
| --- | --- |
| Windows asks for Rust or Node.js | Open **Interview-Monk-Windows-x64.exe**. The CMD file is for developers. |
| No listening controls | Check that you saved a Deepgram key and did not skip voice setup. |
| Wrong audio source | Stop listening, check the default Windows input or output device, then select the source and restart. |
| Model unavailable | Check the service, key, credits and model access. Refresh the list or choose another model. OpenRouter replies stop if it reports a different model ID. |
| Cannot continue past documents | Both previews must contain readable text and both review boxes must be checked. |
| Screenshot won’t send | Choose a model with Vision support, wait for the preview and include a question. |
| Shortcut only works inside the app | Another app may have claimed those keys. Use **Shortcuts → Change**. |

</details>

---

## Developer guide

### Build a new Windows EXE

Use these steps on the **build PC**. Anyone who only needs to run Interview Monk can use the [download instructions](#download-and-open-the-app).

#### Step 1. Install the build tools once

Use a Windows x64 PC with internet access. Install the following tools before opening Command Prompt.

| Tool | What to install |
| --- | --- |
| [Git for Windows](https://git-scm.com/download/win) | Required to download the source using `git clone`. |
| [Node.js](https://nodejs.org/en/download) | Node.js 22.12 or newer, including npm. |
| [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) | Select **Desktop development with C++**, including the MSVC x64 compiler and Windows SDK. |
| [Rust](https://rustup.rs/) | Install the stable Windows x64 MSVC toolchain. Cargo comes with Rust. |

#### Step 2. Open Command Prompt as administrator

1. Open **Start** and type **cmd**.
2. Right-click **Command Prompt** and select **Run as administrator**.
3. Select **Yes** at the Windows prompt. Check that the title says **Administrator: Command Prompt**.
4. Run the following commands one line at a time. Press **Enter** after each line.

```bat
git --version
node --version
npm --version
rustc --version
cargo --version
```

Each command should print a version. If Windows says a command is unrecognized, install the missing tool and reopen CMD before continuing.

This walkthrough uses Administrator CMD. The one-click build itself can run in a normal CMD window when the project folder is writable. Administrator access is required for the separate [shared-profile setup](#run-from-source) used in development.

#### Step 3. Open the project folder in CMD

Choose **one** of the following paths. Run the commands in the same CMD window from Step 2.

**If you already have the project**, open its folder in File Explorer. Find the folder containing `package.json`, `src-tauri` and `Build Windows Installer.cmd`. Click the address bar and copy the full path. Replace the example path below with yours, keeping the quotation marks.

```bat
cd /d "D:\projects\Interview_Monk"
```

**If you need a fresh copy**, run these commands instead. They create the project folder under your Windows user folder.

```bat
cd /d "%USERPROFILE%"
git clone https://github.com/anthonyanup-js/interview_monk.git
cd /d "%USERPROFILE%\interview_monk"
```

**Check your location** before building.

```bat
cd
dir /b package.json "Build Windows Installer.cmd"
```

The first command prints your current folder. The second should list both files. If you see **File Not Found** or you are still in `C:\Windows\System32`, go back to the start of Step 3.

#### Step 4. Build the EXE

Stay in the project folder. Run this command exactly as shown, including the quotes.

```bat
"Build Windows Installer.cmd"
```

The script installs missing project packages and runs `npm run package:oneclick`. On the first build, it also downloads the NSIS packaging tools and Microsoft’s offline WebView2 installer. Leave CMD open until you see **Ready to share**. Press any key when prompted.

<details>
<summary>Alternative for developers who prefer npm commands</summary>

From the same project folder, use these commands instead of the CMD script. Run `npm ci` on a fresh checkout or after the dependency lockfile changes.

```bat
npm ci
npm run package:oneclick
```

The npm command prints **Copy only this file to the other PC** followed by the path to the EXE.

</details>

#### Step 5. Find and share the file

In the same CMD window, run this command to open the output folder.

```bat
explorer "artifacts"
```

Share only **`Interview-Monk-Windows-x64.exe`**. For the example project path, the complete filename is `D:\projects\Interview_Monk\artifacts\Interview-Monk-Windows-x64.exe`.

The EXE includes the app, interface and offline WebView2 installer. The smaller file in `src-tauri\target\release` lacks the bundled runtime installer. If the build failed, an older EXE may still be in `artifacts`. Check the success message and file timestamp before sharing.

#### Step 6. Test the new EXE

Close Interview Monk and the administrator window. Open the project folder in File Explorer, type `cmd` in the address bar and press **Enter**. In this **normal CMD window**, run the following command.

```bat
powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\test-one-click.ps1"
```

Look for **PASS** and the **Welcome** screen. The test starts the EXE from an empty folder with only Windows directories on the search path. It checks the app version, extracted file and WebView2 process. Testing automatic runtime installation requires a PC without WebView2.

### Run from source

This section is for developers changing the app. You can skip it when building the one-click EXE.

<details>
<summary>Windows development setup</summary>

1. Install the build tools above and the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).
2. Open **Administrator CMD** and navigate to the project folder as shown in Step 3. Run the shared-profile setup once.

   ```bat
   powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\provision-profiles-windows.ps1"
   ```

3. Close Administrator CMD. Open the project folder in File Explorer, type `cmd` in the address bar and press **Enter**. Run these commands in the normal CMD window.

   ```bat
   npm ci
   npm run tauri dev
   ```

Keep CMD open while developing. Press **Ctrl + C** to stop the development server.

</details>

<details>
<summary>macOS development setup</summary>

Install Git, Node.js 22.12 or newer, Rust and Xcode Command Line Tools. Open Terminal and run each line in order. The profile setup command asks for your administrator password.

```sh
git clone https://github.com/anthonyanup-js/interview_monk.git
cd interview_monk
npm ci
sudo sh ./scripts/provision-profiles-macos.sh
npm run tauri dev
```

</details>

### Tests and contributions

The [interface](src/) uses React, TypeScript and Vite. The [desktop backend](src-tauri/src/) uses Tauri 2 and Rust. See the [latency measurements](docs/latency.md) for performance testing.

From the project folder, run these checks in a normal terminal after installing the project packages.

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

When reporting a bug, include your operating system, the screen you were on, the steps to reproduce it and the expected result. Remove keys, personal documents and private transcripts from logs and screenshots. For a UI change, include a screenshot with sample data and list the checks you ran.

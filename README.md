# Interview Monk

Interview Monk is a desktop assistant for practicing interviews. Type a question or let it transcribe audio, and it streams an answer from the AI model you choose. You can add your résumé and the job description to help tailor answers.

## What you can do

- Practice technical, coding, and HR questions.
- Type messages or listen through your microphone or computer speakers.
- See live transcripts in chat. Each finalized transcript is sent automatically.
- Read answers as they appear.
- Keep speaking while an answer streams. Finished transcripts wait their turn in chat.
- Attach a screenshot of the topmost other window for a question.

## Before you start

You need an OpenRouter or Google Gemini API key for answers. For live transcription, you also need a Deepgram API key. You can skip Deepgram if you only want to type.

The AI and transcription services may charge for use. Keep your keys private.

## Create a Windows installer (.exe)

To make a single installer that you can share with someone using Windows, run this from the project folder on a Windows computer with the developer tools listed below installed.

```sh
npm run package:windows
```

You can also double-click **Build Windows Installer.cmd**. It installs the project packages if needed and starts the build.

After a successful build, look in:

```text
src-tauri/target/release/bundle/nsis/
```

Share the file ending in **-setup.exe**. The recipient opens it, approves the Windows administrator prompt, and follows the installer. It includes the WebView2 runtime installer and prepares the shared profile folder automatically. The recipient does not need to install Node.js, Rust, or the project packages.

The installed app still needs an internet connection and your own API keys for AI answers and transcription. The installer is for the Windows architecture you build it on.

## Run from source

These steps are for running the project from its source folder.

1. Install Node.js 22.12 or newer and Rust. On Windows, also install Visual Studio's C++ desktop build tools and Microsoft Edge WebView2 Runtime. On macOS, install the Xcode Command Line Tools.
2. Open a terminal in the project folder.
3. Install the project packages.

   ```sh
   npm install
   ```

4. Set up the shared profile folder once. This needs administrator permission. Use the command for your computer.

   **Windows** — open PowerShell as administrator.

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\provision-profiles-windows.ps1
   ```

   **macOS** — open Terminal.

   ```sh
   sudo sh ./scripts/provision-profiles-macos.sh
   ```

5. Return to a normal, non-administrator terminal in the project folder and start the app.

   ```sh
   npm run tauri dev
   ```

The first launch can take a while as Rust downloads and builds dependencies. The app opens in a desktop window.

## Set up a session

1. Enter a username on the Welcome screen.
2. Save your Deepgram key for listening, or choose **Skip for manual chat** to type only.
3. Choose **OpenRouter** or **Google Gemini** for answers and save that provider's key.
4. Choose the model you want to use. For OpenRouter, the app requests that model ID and stops a response if OpenRouter reports a different model.
5. Choose **Technical** or **HR**.
6. Paste your résumé and job description, or choose a TXT, text-based PDF, or DOCX file for each. Review both previews and confirm them.
7. Review the setup summary and select **Start session**.

## Use the chat

- **Change models** with the dropdown at the top of chat. Choose another model from the same provider. The current reply continues, and the next request uses your new choice. Your conversation and queue stay in place.
- **Type a question** in the message box and select the **up arrow** or press Enter. Use Shift+Enter for a new line.
- **Listen to audio** by choosing **Microphone** or **Speaker**, then selecting the microphone or speaker icon beside it. Allow microphone or system audio access if your computer asks. Speaker captures the default system output, which may include sounds from other apps.
- **Watch the transcript** appear in chat. Every finished transcript, including greetings and statements, goes to your selected model. If an answer is in progress, transcripts wait in the order you spoke them.
- **Pause briefly if needed.** If a phrase sounds unfinished, such as “the difference between…”, the app briefly waits for the next words and joins them. Complete turns go straight to the queue.
- **Manage the queue** with **Answer next** to move a waiting question to the front, or **Remove** to skip it. Neither interrupts the current answer.
- **Select the stop square** in the send button or press **Esc** to stop the current reply and move to the next queued transcript.
- **Press Enter with a new question** while an answer is streaming to stop the previous response and start the new one. The earlier question remains available as context.
- **Read the timing** below a completed reply. *First text* measures how long the answer took to start. *After speech* estimates the wait since the last spoken word, including transcription and time in the queue.
- **Copy code** using the Copy button above a code block. Scroll up to read earlier answers and scroll back to the bottom to follow new text.
- **Select the camera button** inside the message box to capture the topmost other window. Review the preview before sending it with your message.
- Select the microphone or speaker icon again to stop audio capture. Select **End session** beside the camera button to finish.

## Longer conversations

The app keeps your résumé and job summaries in interview context and sends recent exchanges plus a short recap. If you need an exact detail from much earlier, include it in your follow-up. OpenRouter keeps your chosen model and requests faster routing. Simple questions use shorter instructions. Coding, screenshots and more complex requests keep the detailed instructions.

See the [latency tests](docs/latency.md) for what was measured with live services and what was tested offline.

## Privacy

Starting a session opens a connection to the selected answer provider without sending a prompt. Listening sends audio to Deepgram while active. Answer requests send the current message and relevant session context, including résumé and job description summaries, to your selected answer provider. A screenshot is sent when you submit it. Only capture audio or screens you have permission to use.

Keys are saved in the operating system's credential storage. Session documents and chat content are held in memory and cleared when the session ends. Anyone using your unlocked OS account may be able to reveal saved keys.

## Troubleshooting

- **Username storage error** — run the profile setup command above as administrator, then reopen the app normally.
- **No audio** — check that the correct default microphone or speaker is selected in your computer's sound settings and that the app has permission. System audio capture on macOS requires macOS 14.2 or later.
- **Listening is disabled** — a Deepgram key is required, and manual-chat sessions do not listen.
- **Gemini 2.5 Flash** was deprecated by Google. Choose a listed model such as Gemini 3.1 Flash-Lite instead. The app does not automatically switch models.
- **No answer** — check the selected provider, model, key, internet connection, and any error shown in chat.
- **PDF text looks blank** — scanned PDFs may need you to paste the text instead.

## For developers

```sh
npm run build
node scripts/check-chat.cjs
cargo check --manifest-path src-tauri/Cargo.toml --locked
```

The interface is in `src/`. The desktop app and audio handling are in `src-tauri/`.


The optional Windows hardware test plays a sample question and transmits speaker and microphone audio to Deepgram. It sends a fixed sample question to Gemini when it recognizes both keywords. This uses API credits. Normal tests skip it. To run it, set `MONK_TEST_PROFILE` to your own profile digest and provide `MONK_TEST_GEMINI` through your local environment. Run `cargo test --manifest-path src-tauri/Cargo.toml --lib live_audio_test -- --ignored --nocapture`. If your computer suppresses speaker echoes, say “What is the difference between a stack and a queue?” when the microphone test begins.

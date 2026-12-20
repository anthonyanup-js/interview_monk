# Interview Monk

Low-latency desktop interview assistant built with Tauri 2, Rust, React, and strict TypeScript.

Phases 1–5 are implemented: the desktop shell, local username profiles with OS credential storage, OpenRouter/Gemini provider and model selection, interview setup with reviewed résumé/JD evidence and context-fit checks, and manual streaming chat with coding answers, linked problems, grounded sources and **I said…** notes. Later-phase capabilities (audio/listening, speech detection, screenshots, latency/token usage display) are not present and their controls are hidden. Setup ends on a setup summary with **Start manual chat**.

## Setup and run

Start the app from the project root with:

```bash
npm run tauri dev
```

Requirements:

- Node.js and npm; run `npm install` first if `node_modules` is missing.
- Rust 1.92 or newer (Tauri 2.13 crate metadata requires 1.92; the installed toolchain is 1.100.1).
- Windows: MSVC build tools (Visual Studio 2022) and the WebView2 Runtime.
- The first Rust build fetches the new crates and updates `Cargo.lock`. The Vite dev server uses fixed port `1420`.

### Provision machine-wide profile reservations (required once on this computer)

The app saves no plaintext files, but it reserves usernames machine-wide through empty marker files in a shared directory owned by the installer/administrator. Run the app unelevated. Do not create the shared directory as a normal user; the app never falls back to a per-user reservation directory and reports storage errors separately from absence.

Windows (elevated PowerShell):

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\provision-profiles-windows.ps1
```

This creates `%ProgramData%\com.ej-anthony_anup.interview_monk\profiles` with:
- Administrators and SYSTEM: full control on the app directory and profiles directory.
- Users: traverse/read on the app directory; traverse/read/list plus create-file/add-directory rights on `profiles`; inherited read/execute on marker files. Users have no delete, delete-child, write-owner, or write-DAC rights on the shared directories, so another account cannot delete or replace a marker. The app only creates empty files atomically with `create_new`; ownership is checked with the current process token SID.

macOS (Terminal):

```sh
sudo sh ./scripts/provision-profiles-macos.sh
```

This creates `/Library/Application Support/com.ej-anthony_anup.interview_monk/profiles` owned by `root:wheel` with mode `1777` (sticky shared directory). The parent is root-owned `0755`. Ownership is checked with the effective UID (`geteuid`). Symlinks/reparse points in the marker path or shared directory are rejected.

If the directory is missing or not provisioned, username checks report a storage/provisioning error and do not treat the name as available. If another OS account owns the marker, the UI shows exactly `Username unavailable`.

## Project structure

### Rust backend (`src-tauri/src`)

| File | Implementation |
| --- | --- |
| `main.rs` | Launches `interview_monk_lib::run()`. |
| `lib.rs` | Builds the Tauri app; registers the single-instance plugin first and the global-shortcut plugin second; creates the main window from config; installs navigation and new-window guards and the startup reload guard; disables WebView2 default context menus; requests capture protection; manages state with app identifier; registers default shortcuts; sets up the tray with fallback; shows and focuses the window; cleans up the active session/setup state on `CloseRequested` before exiting; registers all commands. |
| `state.rs` | Shared `AppState`: app identifier, product name, platform, capture-protection result, alpha mutex, shortcut registry mutex, window-mode mutex, setup mutex, and session store mutex. |
| `alpha.rs` | Applies decrease/increase/reset alpha actions, clamps to `0..=1`, rounds to two decimals, and emits `alpha-changed`. |
| `capture.rs` | Platform-specific capture-protection request and status message. |
| `shortcuts.rs` | Default shortcut actions and bindings, parsing and validation, global registration, per-press held tracking, conflict reporting, alpha dispatch, collapse dispatch, remapping, suspend/resume during capture, reset to defaults, and status DTOs. |
| `window_mode.rs` | Collapse/restore state machine, saved window geometry, 64×64 circle sizing and top-left positioning, unminimize on collapse/restore, forced always-on-top, maximize restoration, and `window-mode-changed` event. |
| `tray.rs` | Tray/menu-bar icon, Show and Quit menu items, left-click Show, session/setup cleanup before tray Quit, and the `show_main_window` helper used by single-instance and tray actions. |
| `profile.rs` | Username validation/normalization (trim, NFKC, full Unicode case fold, NFKC again, control-character and size rejection), namespaced SHA-256 profile digest, shared reservation directory resolution, atomic exclusive marker creation, link/reparse-point rejection, and Windows token-SID/macOS UID ownership checks. Distinguishes not reserved, owned by current account, owned by another account, not provisioned, invalid entry and storage failure. |
| `vault.rs` | OS credential storage abstraction for Deepgram, OpenRouter and Gemini: Windows Credential Manager and macOS Keychain implementations, local/nonsyncing entries, existence check, read/write/delete, missing-vs-failure distinction, and zeroizing secret wrappers. |
| `catalog.rs` | Async model discovery for OpenRouter and Gemini with a 10-second total deadline, pagination, response normalization/filtering, vision classification, error classification, and RAM catalog cache/active-request validation keyed by setup generation, credential revision and operation ID. |
| `documents.rs` | Local in-memory TXT/PDF/DOCX extraction: 10 MB input bound, 5-second worker deadline, DOCX ZIP entry/expanded-size/XML bounds, PDF page bound and encryption check, quick-xml text extraction ignoring macros/relationships/remote resources, scanned/encrypted/corrupt/empty/poorly-extracted error classification, and original byte release after extraction. |
| `interview.rs` | Interview type and context scope state, reviewed résumé/JD validation and token estimates, deterministic local résumé index with exact source spans (paragraphs, headings, employers, projects, roles, dates, technologies, responsibilities, results), project details/passages and local project/evidence matching, project selection, and context-fit calculation (ceil(bytes/3), model max output or 4,096 fallback, max(512, 10% context) safety margin). |
| `setup.rs` | In-memory setup state: active profile, key flags, manual-chat flag, provider/model selection, per-service credential revisions, catalog cache, active catalog requests, interview review state, username/profile checks, profile activation, key-change commit/invalidation, provider/model selection, interview settings/reviewed documents/project commits, cancellation, and full setup cleanup on End Session/quit. |
| `answer.rs` | Provider streaming adapters for OpenRouter Chat Completions SSE and Gemini `streamGenerateContent?alt=sse`; exact visible text extraction (including Gemini thought filtering), SSE byte/UTF-8/multiline parsing, HTTP and in-stream error classification, Retry-After/retryDelay parsing, auth/availability distinctions, 5-second first-text and 8-second inactivity deadlines with monotonic clocks, abort cancellation, output-size safety stop, in-stream/HTTP error mapping, and first-text/first-code-line/total timing capture. |
| `context.rs` | The exact Phase 5 trusted answer instructions system prompt, stable prefix caching (validated settings, reviewed résumé/JD data fields), changing source-labelled context, project/corrections/notes/problem serialization with source-ID dedup, rolling extractive recap capped at 400 estimated tokens, last-four completed pairs, linked passages, selected code snippets, Problem only isolation, local token estimates, context-budget trimming (recap first, then suggestion shortening at complete block boundaries, then oldest pairs) and unknown-limit/too-large errors. |
| `session.rs` | In-memory session coordinator and only conversation-state writer: Start/End Session lifecycle, fresh session IDs, revision/context-revision/operation IDs, question/topic/problem records, `Q#`/`T#`/`A#`/`R#` IDs, validated `reply_to_ids`, local problem-field parsing/updating (constraints, examples, signature, input limits, partial solution, language, corrections, last completed draft), language/response/override/prefer-low-latency/Gemini-thinking/model settings, `Use this code` snippet validation, **I said…** notes and **I used this answer** confirmations, context-changed invalidation, project selection/technology choice/corrections/undo, grounding conflict and database clarification checks, Problem only personal-question hold and reviewed scope widening, per-provider cached HTTP clients/keys, streaming task orchestration over Tauri channels, attempt finalization/retry-rate-limit enforcement, session memory accounting/limits, and cleanup releasing keys/documents/answers/recaps/transports. |
| `commands.rs` | Tauri command wrappers and DTOs for setup, credentials, provider/model discovery, document extraction, interview setup/reviewed documents/project selection, session lifecycle/chat/notes/projects/corrections/settings/model/scope commands with Tauri channel streaming, window/shortcut/alpha actions, reveal-secret serialization with zeroized storage, and quit cleanup. |
| `commands.rs` / existing modules | Phase 1 commands: app info, alpha, shortcuts, collapse state, quit. |

### Frontend (`src`)

| File | Implementation |
| --- | --- |
| `main.tsx` | Installs keyboard guards before rendering and mounts React in Strict Mode. |
| `App.tsx` | Loads initial backend state and any in-memory active session snapshot for recovery, listens to backend events, manages alpha CSS variable, window controls, shortcut recording/remapping, collapse circle rendering, circle click/drag behavior, focus handling, footer status, and switches between SetupFlow and SessionWorkspace. The setup/session view stays mounted while collapsed/expanded; collapsing masks temporary key values. |
| `components/SetupFlow.tsx` | Welcome → username check → confirm new profile → Deepgram key → answer provider/key → models → interview setup → documents → ready with **Start manual chat**. Handles Back/Continue navigation, recognized-profile resume, Skip for manual chat, data-flow notices, provider switching confirmation notice, operation-generation checks for async results, ready-screen edit actions, context-fit gating of Start, and starting a manual session. |
| `components/SessionWorkspace.tsx` | Manual chat workspace: compact provider/model/interview-type/status/End Session header; collapsible context & settings panel (project selector, corrections and Undo, OpenRouter latency preference, documented Gemini reasoning control, memory usage, data destinations); single reading column with Question and Suggested answer labels; per-question **I said…** editor (Save/Edit/Remove, one-line notes, confirmed-suggestion links), completed-suggestion **I used this answer**, **Show last suggestion** for local notices, comments; streamed attempt cards with status badges, context-changed/regenerate, Retry/Edit/Choose another model with rate-limit countdown, source-label details that open exact local passages; pinned composer with coding language/response controls, Reply to problem previews, linked-code chip, override chip; Enter/Shift+Enter/Esc/Abort and IME handling, plain-text-only paste, no uploads/drop images; auto-scroll only near bottom plus Jump to latest; grounding conflict/project/technology/database clarification panels; Problem only personal hold with Stay in Problem only or Switch to Interview context with both-document re-review; scope widening review dialog and model chooser dialog. |
| `components/AnswerMarkdown.tsx` | Safe incremental Markdown rendering without HTML injection or active links/images; fenced code blocks rendered incrementally in monospace with preserved indentation, horizontal scroll, local Copy per block, **Use this code** only on completed/closed blocks; headings/lists/quotes/inline code/emphasis; node and block render caps independent of retained text; memoized for completed attempts. |
| `components/SessionModelDialog.tsx` | In-session model chooser using the existing catalog discovery command, stale-response validation, search/refresh, and `set_session_model` selection bound to the session's setup generation/credential revision. |
| `components/Welcome.tsx` | Welcome screen with Username form, Continue button, validation error slot, and local-profile/OS-login disclosure. |
| `components/CredentialField.tsx` | Masked key field with saved-key indicator, Reveal/Hide/Edit/Save/Remove, blank-preserves-saved behavior, 15-second reveal timer, required warning, blur/navigation/window-blur/visibility/collapse remasking, temporary-value clearing, and busy state reporting. |
| `components/ModelsStep.tsx` | Loads the catalog from Rust with operation IDs, discards stale responses, shows loading/error states, Refresh/Edit key/Choose another model actions, search, vision filter, text-output models, vision badges, context/output/option metadata, and model selection. |
| `components/InterviewStep.tsx` | Interview type selection (Coding, Technical, HR/Behavioral, Custom), fixed English language placeholder, Interview context/Problem only scope selection with disclosure and scope-change notices, and data-flow explanation. |
| `components/DocumentsStep.tsx` | Separate résumé and job description cards, paste or local TXT/PDF/DOCX extraction, editable previews, per-field review confirmation, per-field file errors without touching the other field, and review-and-continue gating. |
| `components/DocumentCard.tsx` | Editable document preview textarea, masked file picker, extraction/source status, error display, and reviewed checkbox. |
| `components/Titlebar.tsx` | Compact custom titlebar UI: product name, Shortcuts button, minimize-to-circle, maximize/restore, and Quit. |
| `components/ShortcutsPanel.tsx` | In-session shortcut remapping dialog with current bindings, statuses, recording prompt, feedback, and Restore defaults. |
| `lib/keyboard.ts` | Reload-shortcut detection/blocking, non-editable context-menu guard, modifier-key detection, and keyboard-event-to-accelerator conversion. |
| `types.ts` | Strict TypeScript types matching Rust DTOs and events, including setup snapshots, credential services, model metadata, catalog errors/responses, session snapshots, questions/attempts/notes/sources, grounding prompts/conflicts, memory usage, channel events, and review documents. |
| `styles.css` | Theme tokens, single alpha-driven surface backgrounds, layout, focus-visible styles, setup/credential/provider/model/ready styles, session header/context/reading column/attempt/code/composer/grounding/modal styles, shortcuts panel, resize handles, and collapsed circle styling. |

### Rust dependencies (`src-tauri/Cargo.toml`)

- `tauri = { version = "2", features = ["tray-icon"] }`
- `tauri-plugin-global-shortcut = "2.4"`
- `tauri-plugin-single-instance = "2.5"`
- `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`
- `tokio = { version = "1", features = ["macros", "sync", "time"] }`
- `reqwest = { version = "0.13", default-features = false, features = ["json", "native-tls", "http2", "charset", "system-proxy"] }`
- `sha2 = "0.10"`, `zeroize = "1"`
- `icu_normalizer = "2.4"`, `icu_casemap = "2.4"`
- `regex = "1"`, `quick-xml = "0.42"`, `zip = { version = "9.10", default-features = false, features = ["deflate-flate2-zlib-rs"] }`, `pdf-extract = "0.12"`
- Windows only: `webview2-com = "0.39"`, `windows = "0.62"` with `Win32_Foundation`, `Win32_Security`, `Win32_Security_Authorization`, `Win32_Security_Credentials`, `Win32_Storage_FileSystem`, `Win32_System_Com`, `Win32_System_Threading`, `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging`, and `windows-version = "0.1"`.
- macOS only: `security-framework = "3.7"`, `security-framework-sys = "2.17"`, `libc = "0.2"`.

Frontend uses `@tauri-apps/api` v2, React 19, React DOM 19, Vite 8, and TypeScript 6. The template opener plugin was removed.

## Configuration

### `src-tauri/tauri.conf.json`

- `productName`: configurable product name. Rust reads it for the native window title, titlebar text, document title, tray tooltip, and collapsed-circle initials.
- Product name is currently `Interview Monk`; identifier is `com.ej-anthony_anup.interview_monk` and is used as the app-ID namespace for reservations and vault entries.
- Main window config (`label: "main"`, `create: false`): 760×620 logical pixels, minimum 520×420, resizable, always-on-top enabled by default, centered, initially hidden until capture protection is applied, transparent, undecorated, no shadow, skipped from the Windows taskbar, incognito/non-persistent webview, WebView2 browser accelerator keys disabled, zoom hotkeys disabled, devtools disabled, link preview disabled, general autofill disabled.
- Production CSP: `default-src 'self'`; `script-src 'self'`; `style-src 'self' 'unsafe-inline'`; `img-src 'self' data:`; `font-src 'self'`; `connect-src ipc: http://ipc.localhost`; `object-src 'none'`; `base-uri 'none'`; `frame-src 'none'`; `form-action 'none'`. No remote origins are allowed in the webview; model discovery is performed by Rust.
- Development CSP adds inline scripts/styles and local Vite HTTP/WebSocket origins on port 1420.

### `src-tauri/capabilities/default.json`

Narrow grant for the `main` window only (no HTTP, filesystem, or shell permission is exposed to the webview):

- `core:event:allow-listen`, `core:event:allow-unlisten`
- `core:window:allow-is-maximized`
- `core:window:allow-outer-position`, `core:window:allow-set-position`
- `core:window:allow-start-dragging`, `core:window:allow-start-resize-dragging`
- `core:window:allow-toggle-maximize`

### `src/styles.css`

- Matte black `#101011`, charcoal `#1B1B1D`, dividers `#333336`, primary text `#F1F1F1`, secondary text `#ACACB0`.
- System sans fonts; monospace token for code/shortcut readouts and key inputs; 14–15px conversation text; 1.5 line height; 4–6px radii; compact 36px header.
- Single `--surface-alpha` variable defaults to `0.96` and drives `--bg-titlebar`, `--bg-panel`, `--bg-panel-raised`, `--bg-transcript`, `--bg-answer`, `--bg-code`, and `--bg-composer`.
- No CSS `opacity`, gradients, glow, box shadows, or opaque parent layers; text, icons, focus outlines, caret, and labels stay opaque.
- Webview root and window background are transparent.

## Window behavior

- Frameless transparent window with custom drag region on the titlebar; double-click toggles maximize/restore.
- Eight invisible resize handles call `startResizeDragging` for edges and corners; hidden while maximized.
- Titlebar controls: Shortcuts panel toggle, minimize-to-circle (same collapse behavior as `Ctrl/Cmd+Shift+C`), maximize/restore with switching icon/label, and Quit. There is no always-on-top disable toggle; the window stays pinned on top.
- Closing the window or choosing Quit exits the app through the same Tauri exit path (`app.exit(0)`).
- Window events update maximized state; focus events resync product, shortcuts, alpha, and window mode from Rust.
- Single-instance plugin is registered first. A second launch calls `show_main_window`: unminimize, show, and focus the existing window without changing its in-memory setup state.
- Tray/menu-bar route: Show and Quit items, left-click Show, tooltip from product name, default app icon. If tray creation fails, Windows restores the taskbar entry, macOS switches back to Regular activation policy, and the app remains restorable. On macOS, Accessory activation policy hides the Dock icon.

## Always-on-top and collapse mode

- Always-on-top is permanent: enabled in window config, enforced at startup, collapse and restore, and there is no UI option to disable it.
- `Ctrl/Cmd+Shift+C` (default, remappable) toggles collapsed mode from anywhere; in-app fallback works when the global binding conflicts. The titlebar Minimize button also collapses to the same circle instead of native minimize.
- Collapsing unminimizes and shows the window first, saves current physical inner size and outer position, whether the window was maximized, unmaximizes if needed, sets minimum size to 64×64, resizes the window to 64×64, moves it 12 logical pixels from the top-left of the current monitor, and keeps always-on-top enabled.
- Restoring sets minimum size back to 520×420, restores the saved size and position, unminimizes and shows the window, re-maximizes if it was maximized, keeps always-on-top enabled, and emits `window-mode-changed`.
- Collapsed UI is a 64×64 circular button showing up to two product-name initials. Clicking it or pressing the shortcut restores the window. It can be dragged anywhere by pointer drag using physical window position updates (with device-pixel-ratio scaling). The circle is keyboard focusable and restores with Enter/Space.
- Focus returns to the circle when collapsed and to the active setup control (Username on the first step) when restored.
- While collapsed, the expanded shell stays mounted but hidden so setup state and saved-key indicators survive; temporary key values and revealed keys are masked on collapse.

## Local profiles and credentials (Phase 2)

### Username normalization and reservation

- Usernames are trimmed, checked for control characters, measured before and after normalization (64-character and 256-byte normalized cap; 1024-byte raw cap), normalized with NFKC, full Unicode case folding and NFKC again using ICU4X, then hashed with SHA-256 over `interview_monk:profile:v1\0` plus normalized UTF-8 bytes. The original trimmed spelling is displayed for the current run; only the 64-hex-character namespaced digest is used as the marker filename.
- A username selects a profile on this computer. Anyone using the same unlocked OS login can reveal that profile's saved keys.
- New profiles reserve the name with an atomic exclusive empty marker in the installer-provisioned shared directory (`%ProgramData%\<appId>\profiles` on Windows via `SHGetKnownFolderPath(FOLDERID_ProgramData)`, `/Library/Application Support/<appId>/profiles` on macOS). The UI checks availability first, shows a confirmation step only for an unreserved name, and reserves only on Continue; if another account reserves it first, activation returns `Username unavailable`.
- Existing markers opened by the owner reopen the profile and show saved-key indicators. Markers owned by another account return `Username unavailable`. Missing provisioning, malformed/reparse/symlink entries, and OS errors are reported as storage/entry errors, distinct from absence. There is no per-user fallback. The app must run unelevated.

### OS credential vault

- Stored entries are distinct per app ID, profile digest and service (`deepgram`, `openrouter`, `gemini`):
  - Windows Credential Manager: generic credential target `{appId}/profile/{profileKey}/service/{service}`, username `{appId}`, `CRED_PERSIST_LOCAL_MACHINE` (local, non-roaming).
  - macOS Keychain: generic password service `{appId}.service.{service}`, account `{profileKey}`, `kSecAttrSynchronizable = false` (local, non-syncing), default login keychain.
- No plaintext fallback, extra password, or syncing store is used. Existence checks, reads, saves and deletes distinguish item-not-found from vault failures. A vault failure leaves existing entries untouched and returns an error instead of clearing or replacing anything.
- The UI receives only saved/not-saved indicators until the user explicitly presses Reveal. Saved keys are masked; Reveal fetches the secret from Rust into that field, warns that revealed keys may be shared, and remasks after 15 seconds, on field blur, navigation, window blur/visibility hidden, or collapse. Edit clears the field and focuses it; blank unchanged fields preserve the saved key; Save writes only a nonblank key; Remove deletes after a successful vault operation. Temporary UI values are cleared on mask paths. Rust holds secrets in `Zeroizing` wrappers where ownership allows, including the reveal return wrapper; JavaScript engine strings cannot be guaranteed to be zeroized in memory.
- A successful key change bumps only that service's credential revision, updates its saved flag, invalidates only that provider's cached catalog and pending discovery, and clears a selected model for the affected provider. Deepgram changes do not invalidate provider catalogs or selections. Saving a Deepgram key clears the manual-chat flag; removing a key leaves chat usable.
- Live Tauri operations capture setup generation/profile key and reject stale completions in Rust; the UI also compares setup generation before applying results.

### Setup flow

- Steps: Welcome/Username → Create profile confirmation (new names only) → Deepgram key → Answer provider/key → Models → Setup ready. Back/Continue are provided per step; the confirm step appears only after the Rust check says the name is unreserved.
- Recognized profiles resume with masked saved keys. Deepgram offers **Skip for manual chat**; a missing Deepgram key affects only listening and dependent controls (later phases), not provider/model setup, and a key can be added later without losing chat. The ready screen keeps Edit Deepgram key, Edit answer key, and Change model available.
- No database, localStorage, sessionStorage, settings file, session file, or recovery file is created. Only username reservation markers and OS-vault credentials persist; everything else is in memory for the process run and resets on relaunch.

## Providers and model discovery (Phase 3)

- Choose OpenRouter or direct Google Gemini. The provider step shows a data-flow notice before changing providers; changing from an already selected provider shows a notice that future requests go to the new provider and data already received by the old provider is not retracted. Provider or key failures never switch providers automatically and no trial prompt is ever sent.
- OpenRouter: `GET https://openrouter.ai/api/v1/models` with `Authorization: Bearer <key>`. Reads `id`, `name`, `context_length`, `top_provider.context_length`, `top_provider.max_completion_tokens`, `architecture.input_modalities`, `architecture.output_modalities` (falling back to the legacy `architecture.modality` string), and `supported_parameters`. Follows `links.next` pagination only on HTTPS `openrouter.ai` (no userinfo, default HTTPS port) with cycle detection. Keeps text-output models, excludes output modality `decisions`, classifies vision as supported when input modalities include `image`, unsupported when nonempty without `image`, and unknown when missing. Automatic HTTP redirects are disabled.
- Gemini: `GET https://generativelanguage.googleapis.com/v1beta/models` with `x-goog-api-key` header (never in query strings), `pageSize=1000` and `pageToken` pagination with repeated-token detection. Normalizes the `models/` prefix once, keeps models whose `supportedGenerationMethods` includes `generateContent`, never offers Decision models as answer models, reads display name, token limits and reported generation options, and checks vision separately as `unknown` because `models.list` does not expose input/output modalities.
- Both providers share a 10-second total catalog deadline (per-request timeout uses remaining time), no access logging, and distinct error messages for bad credentials, missing access, rate limiting, timeout, network, provider unavailable, rejected request, invalid response, missing key, vault read failure, and no profile. The UI offers Refresh, Edit key and Choose another model on failure.
- Catalog results live only in RAM per provider and credential revision/setup generation. UI and Rust discard stale results after navigation, key changes, profile changes, new selection or cancellation; each request carries an operation ID that the backend validates and cancellation targets only its own operation. The foreground UI rejects stale responses and checks provider, operation ID, setup generation and credential revision. Search filters by model name/ID; vision filter offers All/Supported/Not supported/Unknown; text-only models remain selectable. The model step states that discovery does not guarantee access to a model.

## Interview setup and résumé evidence (Phase 4)

- After model selection, the flow adds Interview setup → Résumé and job description → Setup summary (no separate résumé-evidence screen; the complete reviewed résumé and JD are pinned in RAM as permanent context for the session). Interview type options are Coding, Technical, HR/Behavioral, and Custom. Language is shown as the fixed English placeholder in Phase 4; the language choice arrives with listening setup in Phase 6.
- Context scope defaults to Interview context. Problem only is recommended for Coding self-contained exercises and explains that both documents, their indexes, personal facts, and notes are omitted from answer requests while staying in RAM; it also states that another speaker or the user could still include personal details, personal questions are held with an explicit switch/practice choice, changes cancel queued sends and require review before wider disclosure, spoken text never changes scope, and detection has its own history policy. Widening from Problem only back to Interview context requires reviewing both texts again before continuing.
- Résumé and job description are collected separately with paste or local TXT/PDF/DOCX file selection. Files are read into memory in the webview and sent as raw IPC bytes; Rust validates extension and size (10 MB input cap), extracts locally in a worker with a 5-second deadline, and drops original bytes. TXT accepts UTF-8/UTF-16 with BOM checks; PDF rejects encrypted files, more than 50 pages, scan-like output, corrupt content, or poor extraction, and bounds output to 1 MB; DOCX bounds entries (512), total expanded size (32 MB), document.xml (16 MB), and extracted text (1 MB), ignores macros, external relationships, remote resources, and non-document parts, and parses only `w:t` text in `word/document.xml`.
- Extraction failures name the affected file type (`TXT`, `PDF`, or `DOCX`), preserve the existing preview and the other field, and offer paste or replacement. Separate editable previews require an explicit reviewed checkbox per field; editing a field or replacing it clears that field's review flag. Reviewing both sends exact texts to Rust, pins them in RAM for the session, builds the résumé index, and clears on profile activation.
- The local in-memory résumé index is still built from the reviewed text with exact byte source spans per paragraph and extracted fields (employer, project, role, dates, technologies, responsibilities, results) using local headings and matching. It runs in RAM only and does not add an intermediate review screen or another model call.
- Context fit estimates tokens as `ceil(UTF-8 bytes / 3)`, reserves the model's reported max output tokens (fallback 4,096), and a safety margin of `max(512, 10% of context)`. For Interview context, if the reviewed résumé + JD cannot fit or the model context limit is unknown, the Setup summary shows the warning with Edit shorter copy and Change model actions; both documents stay complete in RAM and the end of a résumé is never dropped silently. Problem only marks fit not applicable while keeping both documents in RAM.
- Setup summary shows profile, Deepgram status, provider, model, interview type, language, context scope, pinned résumé/JD counts and estimates, context-fit status, and data destinations. Phase 5 adds **Start manual chat**, disabled while an Interview-context context-fit warning needs action or no provider/model is selected; listening/audio controls remain absent.

## Streaming chat and grounded answers (Phase 5)

- **Start manual chat** creates a fresh in-memory session ID and copies profile/scope/provider/model/documents into the Rust session coordinator. The current setup generation and credential revision are carried with the session; profile activation is rejected while a session is active. **End Session** invalidates the session first, cancels any active stream, drops cached transports/keys, documents, answers, notes, recaps, drafts and references, clears setup state, and returns to a blank Welcome; reservations and saved OS-vault credentials remain. Window close and Quit run the same cleanup before exiting. Startup can recover the current in-memory session snapshot after a UI-channel reconnect.
- **Workspace:** compact header shows provider, model, interview type, status and End Session. A collapsible Context & settings panel shows profile/scope/language, project selection and technology focus, session-only project corrections with preserved original passage and Undo, OpenRouter **Prefer low latency** (explains `provider.sort: latency`, routing price/endpoint changes, and no speed guarantee), Gemini reasoning selector only for exact documented model IDs in `gemini_supports_lower_thinking` (default provider settings; low-level quality/speed trade-off; stable for comparisons), memory usage, and data destinations. The reading column uses small **Question** / **Suggested answer** labels; composer is pinned; auto-scroll occurs only when already near the bottom, otherwise **Jump to latest** appears.
- **Composer behavior:** Enter sends, Shift+Enter inserts a newline, IME composition is respected, Esc or **Abort** cancels when no editor/dialog owns Esc. Only plain-text paste is accepted; there is no attachment button, file picker, file drop, or pasted-image path. Coding/Technical sessions add session-memory language selector (Auto, common languages, typed custom language data), response selector (Auto, Hint, Approach, Both solutions, Code only), and **Reply to** problem previews. A non-Auto override is shown on the draft, applies only to that manual submission, sets the automation-held flag, and clears on send/Abort; clearing the override never auto-releases held automatic work.
- **History, topics and problems:** chronological records carry stable record/session/sequence/source/text/revision/state/linked-question metadata. Questions get session-unique `Q#` IDs, topic IDs `T#`, ordered unique `reply_to_ids` validated against earlier valid questions (self-links, duplicates, missing IDs and cycles rejected), and one or more attempts `A#`; operations carry session ID, operation ID and revision, and stale UI base revisions are rejected. Each topic has one versioned in-memory problem record linked by record ID: original task, explicit constraints, selected language, signature, examples, input limits, partial solution, last relevant completed draft and confirmed corrections; unknown fields stay empty and exact source text is kept. Local parsing handles labelled fields and fenced code, explicit edits change only the affected field, newer user-supplied code supersedes previous code, new topics clear inherited assumptions/stale code, and local phrases such as back to the first problem restore the earlier topic's constraints/language. Ambiguous new-vs-follow-up messages prompt Reply to. Generated code is always labelled an AI suggestion and is never executed.
- **Code blocks and Use this code:** incremental fenced blocks use monospace rendering with preserved indentation, horizontal scroll, per-block local Copy, partial labels while unclosed, and **Use this code** only on completed/closed provider code blocks. Selecting it links an exact snippet reference to the draft locally (shown as a chip and authorized for that snippet only); the backend revalidates the source attempt/block and rejects missing/ambiguous revisions. Pasting a new fenced code revision supersedes older code. Markdown rendering never injects HTML, active links or remote images; node/block render caps apply independently of retained text, and completed answers are memoized so the conversation is not reparsed per token.
- **I said… and I used this answer:** every accepted question (including stopped ones) has an **I said…** one-line editor with Save/Edit/Remove and a note that saving is local, sends no request, and may be included in future eligible requests. **I used this answer** appears only on completed provider suggestions after a deliberate click and stores a separate linked note with confirmed-suggestion metadata. A note saved/edited/removed or confirmed invalidates cached recap/context; when a note or confirmation arrives during a stream, the affected active suggestion is marked **Context changed**, excluded from future context, and offers explicit **Regenerate** without silently restarting. If a confirmed suggestion wording is identical to a linked note, context serialization includes the wording once with explicit confirmation metadata.
- **Grounding and clarifications:** local project details/passages come from the résumé index spans. Selected-project facts, corrections (original source preserved/undoable), confirmed notes, and selected code are included as source-labelled context; attempts expose compact source labels (for example `Résumé · Order service`, `I said · Q17`, `Correction · Order service`, `Selected code · A2 block 1`) whose details open the exact local passage. Personal database questions resolve locally: documented project facts outrank unconfirmed AI drafts; two projects or multiple documented databases prompt a project/technology choice; a note overrides an unconfirmed suggestion; a résumé-vs-note discrepancy shows both sources and pauses dispatch with **Different project**, **Correct project fact**, or **Help me clarify** (acknowledged clarification includes both sources and a clarification draft). A previous suggestion mentioning a database alone triggers “Which database did you use?” with an **I said…** note before attribution. “What did you just tell us?” with no confirmed note produces a local notice (no provider request) with **I said…** and **Show last suggestion**. In **Problem only**, personal-looking questions are held with **Stay in Problem only** (send that message without personal documents) or **Switch to Interview context…**, which requires re-reviewing both texts in a modal before widening; scope changes invalidate future context but keep drafts.
- **Context and budgets:** the exact trusted instructions block from `prompt/Phase-05.md` is embedded once as the runtime system instruction and sent identically on both providers (never the development docs, examples or token estimates); provider-native roles are used (OpenRouter system + user message with text content parts; Gemini `systemInstruction` + user `contents` parts). Stable prefix parts hold validated session settings and, in Interview context, labelled reviewed résumé/JD data fields; changing parts hold validated response/language settings, selected project/corrections/notes/problem state, rolling extractive recap (max 400 estimated tokens), last four completed question/suggestion pairs, explicitly linked passages, selected code snippets, and current task once. Source IDs deduplicate reused passages with within-request pointers; generated material is never promoted to fact; recap excludes cancelled/failed/incomplete/context-changed output. Problem only sends only trusted instructions, settings, active/linked problem records and current task. Local token estimates use `ceil(UTF-8 bytes / 3)`; input budget reserves model max output (4,096 fallback) and `max(512, 10% context)` safety margin. Trimming drops older recap first, then shortens suggestions at complete block boundaries (never clipping code functions/constraints/signatures/examples), then drops oldest pairs; unknown context limits or still-too-large prompts block dispatch with a shorten-input/choose-larger-model error and do not commit the question. Session memory warns at 4 MB, hard-stops at 6 MB (input cap 32 KB, answer cap 256 KB, note/correction cap 1,000 bytes) without spilling to disk and shows End Session.
- **Streaming providers and recovery:** one cached `reqwest` client/connection pool per provider and credential revision, with separate authorization and keys in `Zeroizing` memory released on End Session. OpenRouter uses `POST https://openrouter.ai/api/v1/chat/completions` with `stream: true`, Bearer auth, and optional `provider: { sort: "latency" }`; Gemini uses `POST /v1beta/models/{id}:streamGenerateContent?alt=sse` with `x-goog-api-key` header and optional documented `generationConfig.thinkingConfig.thinkingLevel: "low"`. Node auth never appears in query strings. SSE parsing handles split bytes/UTF-8, CRLF, comments, multiline data fields, event boundaries, usage-only/empty frames, terminal markers, visible deltas (Gemini `thought` parts skipped), HTTP errors before stream, and in-stream errors after HTTP 200 without logging/showing raw provider bodies. First visible delta is sent immediately over a Tauri `Channel` and applied synchronously; later deltas batch on requestAnimationFrame. Deadlines are 5 seconds to first visible text and 8 seconds of inactivity after text begins on a monotonic clock; comments/metadata/empty frames never reset them. Timeout/abort stop transport, invalidate the active attempt, and preserve partial text; timeout/cut-off/blocked/empty/error outcomes are never completed history. Attempt states: Starting, Streaming, Completed, Stopped, Failed, Incomplete. Error codes separate missing key/vault, bad credentials/missing access/payment, rate limit (Retry-After/retryDelay countdown enforced in backend and UI), model unavailable, timeout/network, provider unavailable, rejected/invalid response, blocked/output limit/empty/interrupted/memory limit/stopped. Terminal failures offer explicit Retry/Edit/Choose another model without silent retry, provider switching, or screenshot replay; Retry keeps the same `Q#` and allocates a new `A#`. Abort message explains cancellation may arrive after provider processing began. Attempt timing records request start session offset, first visible text, first code line and total duration in RAM for later phase aggregation without delaying the response.

## Capture protection

- Windows: checks OS build with `windows-version`; requires Windows 10 version 2004 or later (build 19041+). Older builds skip `SetWindowDisplayAffinity` to avoid blank rectangles and report “Capture protection unavailable”.
- Supported Windows builds request `WDA_EXCLUDEFROMCAPTURE` before showing the window, then verify with `GetWindowDisplayAffinity`. Success shows “Exclusion requested”; failure shows “Capture protection unavailable” with detail.
- macOS: shows “May appear in screen shares” with “Share only the intended other window.” The legacy sharing flag/`contentProtected` path is not used, and recording software, permissions, and privacy indicators are never touched.
- Other platforms report “Capture protection unavailable”.
- No guarantee is made for all capture paths.

## Reload and context-menu blocking

- WebView2 accelerator keys disabled in window config (`browserAcceleratorKeys: false` → `ICoreWebView2Settings3::AreBrowserAcceleratorKeysEnabled`).
- Windows setup calls `ICoreWebView2Settings::SetAreDefaultContextMenusEnabled(false)` through `with_webview`.
- Rust initialization script installs a capture-phase `keydown` guard before page scripts load, blocking `F5` with any modifiers and `Ctrl/Cmd+R` including Shift variants, plus a capture-phase `contextmenu` guard that blocks menus on non-editable targets.
- `src/lib/keyboard.ts` installs the same capture-phase guards at startup for the main webview; inputs are covered because listeners are on `window` in capture phase.
- macOS default app menu contains no Reload item; no custom reload menu exists.
- Reload combinations are also rejected as remapped shortcuts. Other applications are unaffected.

## Navigation, privacy, and security

- Navigation allowed only for `tauri` scheme, `tauri.localhost`, and (in dev) `localhost`/`127.0.0.1` on port 1420; all new-window requests are denied.
- Restrictive production CSP and dev CSP; no remote fonts, scripts, images, or opener plugin. No webview HTTP permission; provider catalog requests originate in Rust with redirects disabled.
- Webview configured incognito/non-persistent where supported; devtools disabled; autofill and link previews disabled.
- No database, localStorage, sessionStorage, IndexedDB, settings files, session/transcript files, analytics, or cloud sync.
- Secrets, provider clients and catalog requests stay in Rust; raw provider error bodies are not logged or displayed. UI errors use local generic messages. API keys are never placed in query strings, prompts, or model-visible metadata.
- Reserved marker filenames contain only the namespaced SHA-256 digest; marker files are empty (nonsecret). Link/reparse-point entries are rejected; owner checks use OS identity (Windows token SID, macOS effective UID).
- Linux/other targets compile a vault/profile stub that reports unavailable; Phase 2/3 target Windows and macOS.

## Commands and events

Tauri commands (all custom app commands, available to the main window):

- Phase 1: `get_app_info` → product name, platform, alpha, capture protection, shortcut list, window mode (`collapsed`, `alwaysOnTop`, `maximized`); `adjust_alpha(action)`; `rebind_shortcut(action, accelerator)`; `suspend_shortcuts()` / `resume_shortcuts()`; `reset_shortcuts()`; `toggle_window_collapsed()` / `set_window_collapsed(collapsed)`; `quit_app()`.
- Phase 2: `check_username(username)` → `{ status: invalid|available|recognized|unavailable|storage_error, displayName, profileKey, message }`; `activate_profile(username, createNew)` → `SetupSnapshot`; `set_manual_chat(manualChat)` → `SetupSnapshot`; `save_credential(service, secret)` → `SetupSnapshot`; `remove_credential(service)` → `SetupSnapshot`; `reveal_credential(service)` → revealed key string (only on explicit UI action).
- Phase 3: `select_provider(provider)` → `SetupSnapshot`; `discover_models(provider, refresh, operationId)` → `CatalogResponse`; `cancel_catalog_discovery(provider, operationId)`; `select_model(provider, modelId)` → `SetupSnapshot`.
- Phase 4: `extract_document` (raw byte body with `x-document-extension` header) → `DocumentExtraction` or structured `DocumentExtractionError`; `set_interview_settings(interviewType, contextScope)` → `SetupSnapshot`; `review_documents(resumeText, jobDescriptionText)` → `SetupSnapshot`; `select_project(projectId)` remains available in backend setup state; Phase 5 session project selection uses `select_session_project`.
- Phase 5: `start_session()` → `SessionSnapshot`; `end_session(sessionId)`; `get_session_snapshot()` → `SessionSnapshot | null`; `get_session_review_documents(sessionId)` → `{ resumeText, jobDescriptionText }`; `send_question(sessionId, text, replyTarget?, linkedCode?, baseRevision, allowPersonalInProblemOnly, channel)` → `SendQuestionOutcome`; `abort_answer(sessionId, attemptId)`; `retry_answer(sessionId, questionId, baseRevision, channel)`; `begin_note_edit(sessionId)`; `save_i_said(sessionId, questionId, text, baseRevision)` / `remove_i_said(...)` / `confirm_used_answer(sessionId, questionId, attemptId, baseRevision)` → `SessionSnapshot`; `select_session_project(sessionId, projectId, baseRevision)`; `set_project_technology_choice(sessionId, projectId, technology, baseRevision)`; `add_project_correction(sessionId, projectId, text, baseRevision)` / `undo_project_correction(sessionId, correctionId, baseRevision)`; `acknowledge_grounding_conflict(sessionId, baseRevision, fingerprint?)`; `set_response_override(sessionId, mode, baseRevision)`; `set_session_language(sessionId, language, baseRevision)`; `set_prefer_low_latency(sessionId, enabled, baseRevision)`; `set_gemini_thinking(sessionId, setting, baseRevision)`; `set_session_model(sessionId, modelId, baseRevision)`; `widen_session_scope(sessionId, resumeReviewed, jobDescriptionReviewed, baseRevision)` → `SessionSnapshot`.
- Command arguments use Tauri's camelCase JS keys; the Rust handlers use snake_case parameter names. Provider values are `openrouter` and `gemini`; credential services are `deepgram`, `openrouter` and `gemini`; response modes are `auto`, `hint`, `approach`, `both_solutions`, `code_only`; Gemini reasoning settings are `provider_default`, `low`.

Tauri channel events sent from Rust during Phase 5 chat commands (`channel`):

- `{ type: "accepted", snapshot }` — committed question/attempt starting (or local notice completed) snapshot, sent before the provider task is spawned.
- `{ type: "delta", sessionId, questionId, attemptId, operationId, seq, delta }` — visible text delta(s) with an attempt-local sequence number so stale/duplicate deltas after a snapshot are ignored; first delta is sent/applied immediately, later deltas batch per animation frame.
- `{ type: "done", sessionId, snapshot }` — terminal attempt update and authoritative final snapshot (Completed/Stopped/Failed/Incomplete, timing, context-changed/completion updates).

Tauri events emitted from Rust (non-chat):

- `alpha-changed` with `{ alpha }`.
- `shortcuts-changed` with the full shortcut list.
- `window-mode-changed` with `{ collapsed, alwaysOnTop, maximized }`.

## Transparency note

The project resolves Tauri 2.13.0 in `Cargo.lock`. Tauri configuration documentation states that `macOSPrivateApi` is a no-op in Tauri 2.12.1 and later because the transparency APIs are always enabled; the flag is therefore not set. Transparency relies on `transparent: true`, `decorations: false`, `shadow: false`, transparent CSS roots, and alpha CSS backgrounds. If a platform cannot composite transparency, the `0.96` alpha surface backgrounds retain readable text and layout.

## Verification status

Code and documentation were reviewed only; the app was not built, run, or manually tested during implementation. The following remain unverified until manual testing:

- Rust dependency resolution and compilation of all modules/commands on Windows and macOS (including the Windows Credential Manager/ACL/Owner SID paths and macOS Keychain/sticky-directory paths).
- Provisioning scripts on a clean Windows/macOS machine and cross-account behavior: a different OS account must see `Username unavailable`; a missing directory must show a storage/provisioning error; owners must reopen their profile.
- Credential Manager/Keychain save, overwrite, remove, existence, reveal, and failure behavior; local/nonsyncing attributes; blank-field preservation; 15-second/blur/navigation/collapse remasking.
- OpenRouter and Gemini live catalog requests with real keys (never run during development), pagination, filtering of Decision/non-text models, error classification, 10-second timeout, stale response/cancellation races, and UI search/vision filtering.
- Phase 4 manual verification: new Rust dependencies (`zip`, `pdf-extract`, `quick-xml`, `regex`) resolve and compile; raw IPC byte extraction works under WebView2/WKWebView; TXT/PDF/DOCX extraction, scanned/encrypted/corrupt/empty/poor bounds, timeouts, DOCX ZIP bomb/entry limits, and file-type error naming; separate previews preserve the other field and edits; review gating and pinned RAM texts; résumé index spans; context-fit summary offer behavior; scope widening re-review; summary contents and data destinations.
- Phase 5 manual verification: new Rust dependencies (`serde_json`, `tokio` with macros/sync/time features) resolve and compile with Tauri's Tokio runtime; `Channel<AnswerChannelEvent>` delivery/order under WebView2/WKWebView; Start manual chat, project-fit gating, End Session/quit/close cleanup and blank Welcome; OpenRouter and Gemini live streaming with real keys (never run during development), SSE split-byte/UTF-8/multiline/comment/usage-only/terminal parsing, in-stream errors after HTTP 200, Gemini thought filtering and finish reasons, 5s/8s deadlines, abort cancellation and late-frame rejection, rate-limit delay parsing/countdown, explicit Retry/Edit/Choose another model, and rate-limit/authorization/availability error separation; exact trusted prompt and provider request shapes (OpenRouter message content parts, Gemini systemInstruction/contents/generationConfig), reference/dedup serialization, context trimming and token-budget errors, 400-token recap and last-four pairs, Problem only isolation, OpenRouter latency routing and documented Gemini `thinkingLevel` behavior; workspace layout/scroll/jump-to-latest, IME/paste/no-upload rules, code block copy/Use this code and partial rendering, I said/I used this answer/context-changed/regenerate flows, grounding source labels/passages, project/technology choice, database clarification, conflict actions and Undo, Problem only personal hold and scope-widening re-review modal, session memory warning/limit behavior, and in-memory cleanup of keys/documents/answers. Visibility-hidden pause is best-effort through the webview `visibilitychange` event (cancels active answers, shows an opaque paused overlay requiring explicit Resume, preserves drafts/editors/interrupted answers in RAM, never replays or restarts); actual OS lock/sleep event delivery on Windows and macOS remains unverified.
- CSP/WebView2/Tauri IPC behavior under `npm run tauri dev` and packaged builds, including macOS Keychain prompts and shared-directory ACL inheritance on Windows.
- Minimize-to-circle, `Ctrl/Cmd+Shift+C` restore from minimized/collapsed state, always-on-top permanence, and absence of the removed always-on-top toggle.

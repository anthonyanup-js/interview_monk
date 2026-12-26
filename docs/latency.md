# Interview Monk latency check

The live tests used Gemini 3.1 Flash Lite. Timings compare settings from commit `054ea65` (old), the working tree before the fix (current), and the new short instructions (compact). These are controlled component tests. They do not time application launch, a populated session, queue wait or UI rendering. No recordings, keys or personal documents are included.

## Time to first visible text

Medians in milliseconds from the start of a streaming request. The samples used a fixed CURRENT_TASK and no session documents. [Request measurements](latency-samples.csv) retain failures but exclude them from medians.

| Prompt | Reasoning | Stack and queue | Database index |
|---|---|---:|---:|
| Old | Default | 724 | 1049 |
| Current | Low | 1080 | 1243 |
| Current | Default | 867.5 | — |
| Compact | Low | 1077 | — |
| Compact | Default | 720 | 843 |

- “What is the difference between a stack and a queue?” ran six rounds with five variants, alternating order using a shared Rust client and the native streaming function. One current/low request and one compact/default request were rate-limited. The remaining 28 replies included LIFO for stacks and FIFO for queues.
- “What is a database index?” ran three rounds with three variants in rotating order using a separate Python HTTPS client and the same streaming API. All nine answers described a structure that helps locate data efficiently. Compare variants within each question because the clients differed.
- On the first question, forcing low reasoning took longer with both prompt lengths. Shortening the prompt alone barely changed the low-reasoning median. The optimized path leaves thinking at the provider default unless explicitly selected. It keeps the full prompt for other models, complex tasks, screenshots and code-only requests.
- These samples check basic concepts only. They do not establish equal accuracy across all interviews or guarantee a latency improvement on a particular request.

## Speech finalization

For each input, two Deepgram Flux English connections received identical live PCM chunks in parallel. The old configuration used eager threshold 0.50 and timeout 2200 ms. The current one omitted eager events and used timeout 1400 ms. Both used end-of-turn threshold 0.70. The optimized release retains the current speech settings.

The same stack and queue question was played three times through the speaker and spoken three times into the microphone. Each sample estimates milliseconds between the last word and receipt of the final transcript, using the audio chunk delivery clock and Deepgram word timing.

| Source | Old samples | Current samples | Old median | Current median |
|---|---|---|---:|---:|
| Speaker | 825, 880, 815 | 825, 828, 825 | 825 | 825 |
| Microphone | 672, 1397, 1277 | 1084, 1409, 1334 | 1277 | 1334 |

Both configurations preserved both key terms on all six turns. Ignoring case and outer punctuation, all three speaker and one of three microphone transcripts matched the scripted wording exactly for each configuration. The sample cannot distinguish speaking differences from recognition errors. Speech and model tests were separate to avoid sending microphone content to Gemini and to keep the model input identical.


## OpenRouter and long chats (offline)

The OpenRouter checks build a request for `deepseek/deepseek-chat` without sending it. They verify the selected ID, latency sorting, streaming, instructions, absence of a fallback list, and preservation of session summaries, the latest answer and an older explicitly linked answer. Separate simulated stream tests verify ordered content, reject mismatched model IDs and reject unidentified content. There were no OpenRouter API calls. These measurements cannot establish provider response times or answer quality.

### Synthetic conversation results

Each prior turn used a short question and an answer of about 2.5 KB. The benchmark retained a fixed résumé and job summary and linked the latest answer. The size is the UTF-8 byte count of the joined user context, excluding system instructions, JSON and network overhead. Timing covers only the local context builder in a debug build, using the median of 100 calls per length with the recap already cached.

| Previous turns | Before, bytes | After, bytes | After, median build time |
|---:|---:|---:|---:|
| 1 | 3,711 | 3,302 | 0.026 ms |
| 10 | 11,304 | 10,178 | 0.142 ms |
| 100 | 11,044 | 9,906 | 0.142 ms |
| 500 | — | 10,200 | 0.155 ms |

The original test stopped before logging a 500-turn result because the recap could vary by more than 150 bytes when a whole excerpt fit. The regression test allows a 400-byte variation relative to 10 turns. The simple question path also reduced the base system instructions from 6,528 to 1,365 bytes. Both paths retain the selected model identity instruction.

The history window holds up to four recent exchanges plus a short recap. The test also linked the first answer from a 500-turn chat and verified its full text. Unlinked older details can still fall out of the recap. Long user messages, confirmed notes, problem constraints, large linked answers and attachments can increase the payload. Results for these synthetic turns do not guarantee a fixed request size.

Run `cargo test --manifest-path src-tauri/Cargo.toml --locked --lib history_tests -- --nocapture` to repeat the local checks.


### Incremental recap update

The next user question reuses the existing recap. A valid completion or context invalidation updates it. Excerpts are keyed by question and attempt IDs. If the oldest excerpt was clipped to fit the budget, it is reused only when the remaining budget is unchanged.

The 50-turn test compared the incremental recap with a full rebuild at each turn and checked replacement after a retry. Five sequential offline runs gave these medians of per-run medians in the debug build. Host load can change the absolute times.

| Operation | Median |
|---|---:|
| Update after adding one completed answer, turns 11–50 | 0.035 ms |
| Rebuild the same recap without cached excerpts | 0.073 ms |
| Refresh with unchanged history, 500 turns | 0.007 ms |
| Build next context with 500 previous turns | 0.195 ms |

No recap operation calls an external service. Measurements exclude full session serialization, audio recognition, network latency, model generation and UI rendering. The cached text matches the extractive algorithm, which can still omit details.

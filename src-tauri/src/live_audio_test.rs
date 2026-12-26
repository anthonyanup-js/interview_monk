//! Opt-in hardware test. Plays speech, streams the chosen device to Deepgram,
//! then sends only a fixed question to Gemini after matching both keywords.
use crate::answer::{self, AnswerPlan, AnswerTransport, StreamStatus};
use crate::audio::{self, CaptureEvent};
use crate::catalog::{AnswerProvider, ModelInfo, VisionCapability};
use crate::deepgram::{self, ParsedServerMessage, TurnEvent};
use crate::interview::TranscriptionLanguageConfig;
use crate::vault::{self, CredentialService};
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires Windows audio, a Deepgram profile and Gemini credentials"]
async fn live_transcription_and_streaming() {
    let profile = std::env::var("MONK_TEST_PROFILE").unwrap();
    let key = vault::read_secret("com.ej-anthony_anup.interview_monk", &profile, CredentialService::Deepgram)
        .unwrap().expect("Configure Deepgram in the app");
    let provider = AnswerProvider::Gemini;
    let transport = Arc::new(AnswerTransport {
        provider, credential_revision: 1,
        client: answer::build_client().unwrap(),
        api_key: Zeroizing::new(std::env::var("MONK_TEST_GEMINI").unwrap()),
    });
    let mut successes = 0;
    for source in ["speaker", "microphone"] {
        let mut socket = deepgram::connect(&TranscriptionLanguageConfig::english().deepgram_url(), &key)
            .await.expect("Deepgram connection failed");
        let mut capture = audio::start_capture(audio::resolve_source(source).unwrap()).unwrap();
        println!("Testing {source}");
        let mut speech = std::process::Command::new("powershell.exe")
            .env_remove("MONK_TEST_GEMINI")
            .args(["-NoProfile", "-Command", "Add-Type -AssemblyName System.Speech; $v=New-Object System.Speech.Synthesis.SpeechSynthesizer; $v.Rate=-2; $v.Speak('What is the difference between a stack and a queue?')"])
            .spawn().unwrap();
        let start = Instant::now();
        let matched = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                tokio::select! {
                    event = capture.events.recv() => match event {
                        Some(CaptureEvent::Chunk { pcm, .. }) => socket.send(Message::Binary(pcm.into())).await.unwrap(),
                        Some(CaptureEvent::Gap) => continue,
                        _ => return false,
                    },
                    frame = socket.next() => match frame {
                        Some(Ok(Message::Text(text))) => {
                            if let ParsedServerMessage::TurnInfo(turn) = deepgram::parse_server_message(&text) {
                                let q = turn.transcript.to_lowercase();
                                if turn.event == TurnEvent::EndOfTurn && q.contains("stack") && q.contains("queue") {
                                    println!("{source} final at {} ms, last word {:?} seconds", start.elapsed().as_millis(), turn.last_word_end_sec);
                                    return true;
                                }
                            }
                        }
                        Some(Ok(_)) => continue,
                        _ => return false,
                    }
                }
            }
        }).await.unwrap_or(false);
        capture.control.stop_and_join();
        drop(socket);
        let _ = speech.wait();
        if !matched {
            println!("{source} no matching final");
            continue;
        }
        let plan = AnswerPlan {
            provider,
            model: ModelInfo {
                provider, id: "gemini-3.1-flash-lite".into(), name: "Flash Lite".into(),
                context_length: None, max_output_tokens: None, input_modalities: vec![],
                output_modalities: vec![], supported_options: vec![], vision: VisionCapability::Unknown,
            },
            system_instruction: crate::context::SHORT_ANSWER_INSTRUCTIONS.into(),
            parts: vec!["CURRENT_TASK\nWhat is the difference between a stack and a queue?".into()],
            prefer_low_latency: true, lower_gemini_thinking: false, max_answer_bytes: 32000,
            image: None, code_only: false, timeline: None,
        };
        let (cancel, rx) = tokio::sync::watch::channel(false);
        let result = answer::stream_answer(plan, transport.clone(), rx, |_| {
            if source == "speaker" { let _ = cancel.send(true); }
            true
        }).await;
        println!("{source} {:?} {:?} first text {:?} ms", result.status, result.error_code, result.first_visible_text_ms);
        let expected = if source == "speaker" { StreamStatus::Stopped } else { StreamStatus::Completed };
        if result.status == expected && result.first_visible_text_ms.is_some() { successes += 1; }
    }
    assert_eq!(successes, 2);
}

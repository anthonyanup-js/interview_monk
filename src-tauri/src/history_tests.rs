use super::*;

fn sample_session() -> Session {
    let provider = AnswerProvider::OpenRouter;
    let model = ModelInfo {
        provider, id: "deepseek/deepseek-chat".into(), name: "DeepSeek".into(),
        context_length: Some(65536), max_output_tokens: Some(4096),
        input_modalities: vec![], output_modalities: vec![], supported_options: vec![],
        vision: VisionCapability::Unknown,
    };
    let mut session = Session {
        id: 1, setup_generation: 1, profile_key: String::new(), profile_display_name: String::new(),
        provider, model, credential_revision: 1, interview_type: InterviewType::Technical,
        context_scope: ContextScope::InterviewContext,
        transcription_language: TranscriptionLanguageConfig::english(),
        detector: DetectorSettings::default(), gemini_key_configured: false, gemini_credential_revision: 0,
        spoken_language: "English".into(), glossary: Glossary::build("", "", None),
        listening: ListeningState::new(false, true, false, DetectorSettings::default()),
        resume_text: None, jd_text: None, resume_summary: Some("Built Atlas in Rust".into()),
        jd_summary: Some("Role requires PostgreSQL".into()), resume_index: None,
        selected_project_id: None,
        project_tech_choices: HashMap::new(),
        corrections: Vec::new(),
        active_topic_id: None,
        topics: HashMap::new(),
        topic_order: Vec::new(),
        questions: Vec::new(),
        records: Vec::new(),
        code_language_preference: None,
        response_override: ResponseMode::Auto,
        prefer_low_latency: true,
        gemini_thinking: GeminiThinkingSetting::ProviderDefault,
        active_answer: None,
        revision: 0,
        context_revision: 0,
        manual_context_epoch: 0,
        claimed_submissions: HashSet::new(),
        next_question_seq: 0,
        next_attempt_seq: 0,
        next_topic_seq: 0,
        next_record_seq: 0,
        next_operation_id: 0,
        next_correction_seq: 0,
        started_at: Instant::now(),
        cache: ContextCache::default(),
        transports: HashMap::new(),
        grounding_conflict_ack: None,
        transcript_queue_paused: false,
        automation_held: false,
        metrics: MetricsState::default(),
        screenshot: None,
        screenshot_revision: 0,
        screenshot_capture_open: false,
        screenshot_capture_cancel: None,
    };
    context::rebuild_stable_cache(&mut session);
    session
}

fn turn(n: u64) -> QuestionRecord {
    let attempt = AnswerAttempt {
        id: format!("A{n}"), sequence: n, status: AttemptStatus::Completed,
        text: format!("Plan {n}. {}\n\nExact answer {n}", "Cache the results for the next lookup. ".repeat(65)),
        delta_seq: 0, error_code: None, message: None, retry_after_secs: None,
        retry_available_at_ms: None, context_changed: false, origin: AttemptOrigin::Provider,
        response_mode: ResponseMode::Auto, language_preference: None,
        provider: Some(AnswerProvider::OpenRouter), model_id: None, model_name: None,
        prefer_low_latency: true, gemini_thinking: GeminiThinkingSetting::ProviderDefault,
        sources: Vec::new(), timing: AttemptTiming::default(), usage: None, automatic: false,
        context_revision: 0, operation_id: n,
    };
    QuestionRecord {
        id: format!("Q{n}"), sequence: n, record_id: format!("R{n}"), topic_id: "T1".into(),
        reply_to_ids: vec![], text: format!("What is cache policy {n}?"), language_preference: None,
        response_mode: ResponseMode::Auto, linked_snippet: None, note: None, attempts: vec![attempt],
        local_notice: None, withdrawn: false, screenshot: None, missed_by_user: false,
    }
}

fn build(session: &Session, links: &[String]) -> BuiltContext {
    let q = DispatchQuestion {
        question_id: "Q9999", record_id: "R9999", topic_id: "T1", text: "What is a cache hit?",
        response_mode: ResponseMode::Auto, language_preference: None,
        reply_to_ids: links, linked_snippet: None, problem_override: None,
    };
    context::build_dispatch_context(session, &q, 0, false).unwrap_or_else(|_| panic!("context overflow"))
}

#[test]
fn history_scaling() {
    let mut s = sample_session();
    let mut ten_turn_size = None;
    for size in [1, 10, 100, 500] {
        s.questions = (1..=size).map(turn).collect();
        context::refresh_cache(&mut s);
        let links = [format!("Q{size}")];
        let result = build(&s, &links);
        let prompt = result.parts.join("\n\n");
        assert!(prompt.contains("Built Atlas in Rust") && prompt.contains("Role requires PostgreSQL"));
        assert_eq!(prompt.matches(&format!("Exact answer {size}")).count(), 1);
        if size >= 10 {
            // The recap can gain or lose its last excerpt at the token boundary.
            let bound = *ten_turn_size.get_or_insert(prompt.len());
            assert!(prompt.len() <= bound + 400, "history grew beyond recap slack");
        }
        let mut times = Vec::new();
        let mut recap_times = Vec::new();
        for _ in 0..100 {
            let start = Instant::now();
            context::refresh_cache(&mut s);
            recap_times.push(start.elapsed().as_micros());
            let start = Instant::now();
            std::hint::black_box(build(&s, &links));
            times.push(start.elapsed().as_micros());
        }
        times.sort_unstable();
        recap_times.sort_unstable();
        println!("history={size} bytes={} median_us={} recap_median_us={} recap_p95_us={}",
            prompt.len(), times[50], recap_times[50], recap_times[94]);
    }
    let reply = build(&s, &["Q1".into()]).parts.join("\n");
    assert!(reply.contains(&s.questions[0].attempts[0].text));
    assert!(reply.contains("Exact answer 500"));
}

#[test]
fn openrouter_body_keeps_context_and_pins_the_model() {
    let mut session = sample_session();
    session.questions = (1..=100).map(turn).collect();
    context::refresh_cache(&mut session);
    let parts = build(&session, &["Q1".into()]).parts;
    let instructions = answer_instructions(&session.model, &parts, false, false);
    assert_eq!(instructions, context::SHORT_ANSWER_INSTRUCTIONS);
    assert_eq!(answer_instructions(&session.model, &parts, true, false), TRUSTED_ANSWER_INSTRUCTIONS);
    assert_eq!(answer_instructions(&session.model, &parts, false, true), TRUSTED_ANSWER_INSTRUCTIONS);
    assert_eq!(answer_instructions(&session.model, &["CURRENT_TASK\nImplement an LRU cache".into()], false, false), TRUSTED_ANSWER_INSTRUCTIONS);

    let transport = AnswerTransport {
        provider: session.provider, credential_revision: 1,
        client: answer::build_client().unwrap(), api_key: Zeroizing::new("offline-test".into()),
    };
    let plan = AnswerPlan {
        provider: session.provider, model: session.model.clone(), system_instruction: instructions.into(),
        parts, prefer_low_latency: session.prefer_low_latency, lower_gemini_thinking: false,
        max_answer_bytes: MAX_ANSWER_BYTES, image: None, code_only: false, timeline: None,
    };
    // Build only. No provider credentials or network needed.
    let request = answer::openrouter_request(&plan, &transport).build().unwrap();
    let body: serde_json::Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body["provider"]["sort"], "latency");
    assert_eq!(body["model"], session.model.id);
    assert_eq!(body["stream"], true);
    assert!(body.get("models").is_none() && body.get("reasoning").is_none());
    assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(instructions));
    let user = body["messages"][1]["content"].as_str().unwrap();
    for expected in ["Built Atlas in Rust", "Role requires PostgreSQL", "Exact answer 100", "What is a cache hit?"] {
        assert_eq!(user.matches(expected).count(), 1);
    }
    assert!(user.contains(&session.questions[0].attempts[0].text));
    assert!(!user.contains("Exact answer 40"));
}

#[test]
fn incremental_recap_matches_cold_rebuild_and_drops_replaced_answers() {
    let mut s = sample_session();
    let mut updates = Vec::new();
    let mut rebuilds = Vec::new();
    for n in 1..=50 {
        s.questions.push(turn(n));
        let start = Instant::now();
        context::refresh_cache(&mut s);
        if n > 10 { updates.push(start.elapsed().as_micros()); }
        let incremental = s.cache.recap_text.clone();
        s.cache.recap_entries.clear();
        let start = Instant::now();
        context::refresh_cache(&mut s);
        if n > 10 { rebuilds.push(start.elapsed().as_micros()); }
        assert_eq!(s.cache.recap_text, incremental);
        assert!(s.cache.recap_tokens <= 400);
    }
    updates.sort_unstable();
    rebuilds.sort_unstable();
    println!("new_answer_recap_median_us={} cold_rebuild_median_us={}", updates[20], rebuilds[20]);
    assert!(s.cache.recap_text.contains("Plan 46."));
    let mut retry = s.questions[45].attempts[0].clone();
    retry.id = "retry".into();
    retry.text = "Replacement text".into();
    s.questions[45].attempts.push(retry);
    context::refresh_cache(&mut s);
    assert!(!s.cache.recap_text.contains("Plan 46."));
    assert!(s.cache.recap_text.contains("Replacement text"));
    let linked = build(&s, &["Q46".into()]).parts.join("\n");
    assert_eq!(linked.matches("Replacement text").count(), 1);
}

use std::ops::Range;
use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

use crate::catalog::ModelInfo;
use crate::detection::DetectorSettings;

pub const MAX_REVIEWED_TEXT_BYTES: usize = 1024 * 1024;
pub const DEFAULT_SPOKEN_LANGUAGE: &str = "English";
const DEFAULT_RESPONSE_ALLOWANCE: u64 = 4096;
const MIN_SAFETY_MARGIN: u64 = 512;

pub const SUPPORTED_MULTILINGUAL_HINTS: &[(&str, &str)] = &[
    ("af", "Afrikaans"),
    ("ar", "Arabic"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("zh-HK", "Chinese (Cantonese, Traditional)"),
    ("zh-CN", "Chinese (Mandarin, Simplified)"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("nl-BE", "Flemish"),
    ("fr", "French"),
    ("gl", "Galician"),
    ("de", "German"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("kn", "Kannada"),
    ("ko", "Korean"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mk", "Macedonian"),
    ("ms", "Malay"),
    ("mr", "Marathi"),
    ("no", "Norwegian"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sr", "Serbian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("tl", "Tagalog"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
    ("xh", "Xhosa"),
    ("zu", "Zulu"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionModel {
    #[default]
    English,
    Multilingual,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionLanguageConfig {
    pub model: TranscriptionModel,
    #[serde(default)]
    pub hints: Vec<String>,
}

impl TranscriptionLanguageConfig {
    pub fn english() -> Self {
        Self::default()
    }

    pub fn display_label(&self) -> String {
        match self.model {
            TranscriptionModel::English => DEFAULT_SPOKEN_LANGUAGE.to_string(),
            TranscriptionModel::Multilingual => {
                if self.hints.is_empty() {
                    "Multilingual (auto-detect)".to_string()
                } else {
                    let names: Vec<String> = self
                        .hints
                        .iter()
                        .map(|code| {
                            SUPPORTED_MULTILINGUAL_HINTS
                                .iter()
                                .find(|(supported, _)| supported.eq_ignore_ascii_case(code.as_str()))
                                .map(|(_, name)| (*name).to_string())
                                .unwrap_or_else(|| code.clone())
                        })
                        .collect();
                    format!("Multilingual ({})", names.join(", "))
                }
            }
        }
    }

    pub fn normalize(&self) -> Result<Self, String> {
        Ok(Self::english())
    }

    pub fn deepgram_url(&self) -> String {
        let normalized = self.normalize().unwrap_or_default();
        let base = "wss://api.deepgram.com/v2/listen?model=";
        let tail = "&encoding=linear16&sample_rate=16000&eot_threshold=0.70&eager_eot_threshold=0.50&eot_timeout_ms=2200";
        match normalized.model {
            TranscriptionModel::English => format!("{base}flux-general-en{tail}"),
            TranscriptionModel::Multilingual => {
                let mut url = format!("{base}flux-general-multi{tail}");
                for hint in &normalized.hints {
                    url.push_str("&language_hint=");
                    url.push_str(hint);
                }
                url
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterviewType {
    Coding,
    Technical,
    HrBehavioral,
    Custom,
}

impl Default for InterviewType {
    fn default() -> Self {
        Self::Technical
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextScope {
    InterviewContext,
    ProblemOnly,
}

impl Default for ContextScope {
    fn default() -> Self {
        Self::InterviewContext
    }
}

#[derive(Clone, Debug)]
pub struct ReviewedDocument {
    #[allow(dead_code)]
    pub text: String,
    pub summary_text: String,
    pub char_count: usize,
    pub byte_count: usize,
    pub token_estimate: u64,
}

impl ReviewedDocument {
    fn summary(&self) -> ReviewedDocumentSummary {
        ReviewedDocumentSummary {
            summary_text: self.summary_text.clone(),
            char_count: self.char_count,
            byte_count: self.byte_count,
            token_estimate: self.token_estimate,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewedDocumentSummary {
    pub summary_text: String,
    pub char_count: usize,
    pub byte_count: usize,
    pub token_estimate: u64,
}

#[derive(Clone, Debug)]
pub struct ReviewedResume {
    pub document: ReviewedDocument,
    pub index: ResumeIndex,
}

#[derive(Clone, Debug)]
pub struct PreparedReviewedDocuments {
    pub resume: ReviewedDocument,
    pub job_description: ReviewedDocument,
    pub resume_index: ResumeIndex,
}

#[derive(Clone, Debug)]
pub struct InterviewState {
    pub interview_type: InterviewType,
    pub context_scope: ContextScope,
    pub transcription_language: TranscriptionLanguageConfig,
    pub detector: DetectorSettings,
    pub resume: Option<ReviewedResume>,
    pub job_description: Option<ReviewedDocument>,
    pub selected_project_id: Option<String>,
}

impl Default for InterviewState {
    fn default() -> Self {
        Self {
            interview_type: InterviewType::default(),
            context_scope: ContextScope::default(),
            transcription_language: TranscriptionLanguageConfig::english(),
            detector: DetectorSettings::default(),
            resume: None,
            job_description: None,
            selected_project_id: None,
        }
    }
}

impl InterviewState {
    pub fn set_settings(
        &mut self,
        interview_type: InterviewType,
        context_scope: ContextScope,
        transcription_language: TranscriptionLanguageConfig,
        detector: DetectorSettings,
    ) -> Result<(), String> {
        let normalized = transcription_language.normalize()?;
        let detector = detector.normalize()?;
        self.interview_type = interview_type;
        self.context_scope = context_scope;
        self.transcription_language = normalized;
        self.detector = detector;
        Ok(())
    }

    pub fn apply_prepared(&mut self, prepared: PreparedReviewedDocuments) {
        let previous_selection = self.selected_project_id.clone().and_then(|id| {
            self.resume
                .as_ref()
                .and_then(|resume| resume.index.projects.iter().find(|project| project.id == id))
                .map(|project| (project.id.clone(), project.name.clone()))
        });

        let next_selection = previous_selection.and_then(|(id, name)| {
            prepared
                .resume_index
                .projects
                .iter()
                .find(|project| {
                    project.id == id && project.name.eq_ignore_ascii_case(name.as_str())
                })
                .map(|project| project.id.clone())
        });

        self.resume = Some(ReviewedResume {
            document: prepared.resume,
            index: prepared.resume_index,
        });
        self.job_description = Some(prepared.job_description);
        self.selected_project_id = next_selection;
    }

    pub fn select_project(&mut self, project_id: Option<&str>) -> Result<(), String> {
        match project_id {
            None => {
                self.selected_project_id = None;
                Ok(())
            }
            Some(id) => {
                let index = self
                    .resume
                    .as_ref()
                    .map(|resume| &resume.index)
                    .ok_or_else(|| "Review the résumé and job description first.".to_string())?;
                let project = index
                    .projects
                    .iter()
                    .find(|project| project.id == id)
                    .ok_or_else(|| {
                        "That project is not in the reviewed résumé index.".to_string()
                    })?;
                self.selected_project_id = Some(project.id.clone());
                Ok(())
            }
        }
    }
}

// Extract source lines locally so the summary retains the author's wording.
fn document_summary(text: &str, limit: usize, is_resume: bool) -> String {
    if text.len() <= limit {
        return text.trim().to_string();
    }
    let mut candidates: Vec<(usize, usize, String)> = Vec::new();
    let chunks = text.lines().flat_map(|line| {
        let mut chunks = Vec::new();
        let mut rest = line.trim();
        while rest.len() > 700 {
            let mut end = 700;
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            if let Some(space) = rest[..end].rfind(char::is_whitespace) {
                if space > end / 2 {
                    end = space;
                }
            }
            chunks.push(rest[..end].trim().to_string());
            rest = rest[end..].trim_start();
        }
        if !rest.is_empty() {
            chunks.push(rest.to_string());
        }
        chunks
    });
    for (index, excerpt) in chunks.take(4096).enumerate() {
        let lower = excerpt.to_lowercase();
        let signals: &[&str] = if is_resume {
            &["experience", "project", "engineer", "develop", "led ", "built ", "increased", "reduced", "education", "skills"]
        } else {
            &["responsibilit", "require", "experience", "qualification", "preferred", "skills", "role", "build", "design"]
        };
        let mut score = signals.iter().filter(|signal| lower.contains(**signal)).count() * 3;
        if is_resume && TECH_TERMS_CI.iter().any(|term| lower.contains(*term)) {
            score += 3;
        }
        if lower.chars().any(|character| character.is_ascii_digit()) {
            score += 2;
        }
        if index < 3 {
            score += 12;
        }
        candidates.push((index, score, excerpt));
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut selected = Vec::new();
    let mut used = 0usize;
    let mut seen = std::collections::HashSet::new();
    for (index, _, excerpt) in candidates {
        if used + excerpt.len() + 1 <= limit && seen.insert(excerpt.clone()) {
            used += excerpt.len() + 1;
            selected.push((index, excerpt));
        }
    }
    selected.sort_by_key(|entry| entry.0);
    selected.into_iter().map(|entry| entry.1).collect::<Vec<_>>().join("\n")
}

pub fn validate_reviewed_text(
    text: &str,
    label: &str,
) -> Result<ReviewedDocument, String> {
    if text.trim().is_empty() {
        return Err(format!(
            "Enter and review the {label} text before continuing."
        ));
    }
    if text.len() > MAX_REVIEWED_TEXT_BYTES {
        return Err(format!(
            "The reviewed {label} is larger than 1 MB. Edit a shorter copy before continuing."
        ));
    }
    let byte_count = text.len();
    Ok(ReviewedDocument {
        text: text.to_string(),
        summary_text: document_summary(text, if label == "résumé" { 6000 } else { 3500 }, label == "résumé"),
        char_count: text.chars().count(),
        byte_count,
        token_estimate: ((byte_count as u64) + 2) / 3,
    })
}

pub fn prepare_reviewed_documents(
    resume_text: &str,
    job_description_text: &str,
) -> Result<PreparedReviewedDocuments, String> {
    let resume = validate_reviewed_text(resume_text, "résumé")?;
    let job_description = validate_reviewed_text(job_description_text, "job description")?;
    let resume_index = ResumeIndex::build(resume_text);
    Ok(PreparedReviewedDocuments {
        resume,
        job_description,
        resume_index,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextFitStatus {
    Fits,
    TooLarge,
    Unknown,
    NotApplicable,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextFitSummary {
    pub status: ContextFitStatus,
    pub resume_tokens: u64,
    pub jd_tokens: u64,
    pub combined_tokens: u64,
    pub context_length: Option<u64>,
    pub response_allowance: u64,
    pub response_allowance_fallback: bool,
    pub safety_margin: u64,
    pub available_tokens: Option<u64>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub dates: Option<String>,
    pub technologies: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDetail {
    pub id: String,
    pub name: String,
    pub dates: Option<String>,
    pub technologies: Vec<String>,
    pub passage: String,
}

#[derive(Clone, Debug)]
pub struct ResumePassage {
    pub passage: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeIndexSummary {
    pub paragraph_count: usize,
    pub employer_count: usize,
    pub project_count: usize,
    pub role_count: usize,
    pub dates_count: usize,
    pub technology_count: usize,
    pub responsibility_count: usize,
    pub result_count: usize,
    pub projects: Vec<ProjectSummary>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterviewSnapshot {
    pub interview_type: InterviewType,
    pub language: String,
    pub transcription: TranscriptionLanguageConfig,
    pub detection: DetectorSettings,
    pub context_scope: ContextScope,
    pub resume: Option<ReviewedDocumentSummary>,
    pub job_description: Option<ReviewedDocumentSummary>,
    pub resume_index: Option<ResumeIndexSummary>,
    pub selected_project: Option<ProjectSummary>,
    pub fit: ContextFitSummary,
}

pub fn snapshot(state: &InterviewState, model: Option<&ModelInfo>) -> InterviewSnapshot {
    let resume = state.resume.as_ref().map(|resume| resume.document.summary());
    let job_description = state
        .job_description
        .as_ref()
        .map(|document| document.summary());
    let resume_index = state
        .resume
        .as_ref()
        .map(|resume| summarize_index(&resume.index));
    let selected_project = match state.selected_project_id.as_deref() {
        Some(id) => state
            .resume
            .as_ref()
            .and_then(|resume| resume.index.projects.iter().find(|project| project.id == id))
            .map(project_summary),
        None => None,
    };
    let fit = build_fit(state, model);
    InterviewSnapshot {
        interview_type: state.interview_type,
        language: state.transcription_language.display_label(),
        transcription: state.transcription_language.clone(),
        detection: state.detector.clone(),
        context_scope: state.context_scope,
        resume,
        job_description,
        resume_index,
        selected_project,
        fit,
    }
}

fn summarize_index(index: &ResumeIndex) -> ResumeIndexSummary {
    let mut employer_count = 0;
    let mut project_count = 0;
    let mut role_count = 0;
    let mut dates_count = 0;
    let mut technology_count = 0;
    let mut responsibility_count = 0;
    let mut result_count = 0;
    for paragraph in &index.paragraphs {
        if paragraph.employer.is_some() {
            employer_count += 1;
        }
        if paragraph.project.is_some() {
            project_count += 1;
        }
        if paragraph.role.is_some() {
            role_count += 1;
        }
        if paragraph.dates.is_some() {
            dates_count += 1;
        }
        technology_count += paragraph.technologies.len();
        responsibility_count += paragraph.responsibilities.len();
        result_count += paragraph.results.len();
    }
    ResumeIndexSummary {
        paragraph_count: index.paragraphs.len(),
        employer_count,
        project_count,
        role_count,
        dates_count,
        technology_count,
        responsibility_count,
        result_count,
        projects: index.projects.iter().map(project_summary).collect(),
    }
}

fn project_technologies(project: &ResumeProject) -> Vec<String> {
    let mut technologies = Vec::new();
    for technology in &project.technologies {
        if !technologies
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(technology.value.as_str()))
        {
            technologies.push(technology.value.clone());
        }
    }
    technologies
}

fn project_summary(project: &ResumeProject) -> ProjectSummary {
    ProjectSummary {
        id: project.id.clone(),
        name: project.name.clone(),
        dates: project.dates.as_ref().map(|dates| dates.value.clone()),
        technologies: project_technologies(project),
    }
}

impl ResumeIndex {
    pub fn project_detail(&self, project_id: &str, source_text: &str) -> Option<ProjectDetail> {
        let project = self
            .projects
            .iter()
            .find(|project| project.id == project_id)?;
        let passage = self
            .paragraphs
            .iter()
            .find(|paragraph| paragraph.id == project.paragraph_id)
            .and_then(|paragraph| source_text.get(paragraph.span.start..paragraph.span.end))
            .unwrap_or_default()
            .to_string();
        Some(ProjectDetail {
            id: project.id.clone(),
            name: project.name.clone(),
            dates: project.dates.as_ref().map(|dates| dates.value.clone()),
            technologies: project_technologies(project),
            passage,
        })
    }

    pub fn all_project_details(&self, source_text: &str) -> Vec<ProjectDetail> {
        self.projects
            .iter()
            .filter_map(|project| self.project_detail(&project.id, source_text))
            .collect()
    }

    pub fn find_mentioned_projects(&self, text: &str) -> Vec<String> {
        let lower_text = text.to_lowercase();
        let mut matches: Vec<(usize, String)> = Vec::new();
        for project in &self.projects {
            let name = project.name.trim();
            if name.len() < 2 {
                continue;
            }
            let lower_name = name.to_lowercase();
            let matched = lower_text.match_indices(lower_name.as_str()).any(|(start, found)| {
                let end = start + found.len();
                let before_ok = lower_text[..start]
                    .chars()
                    .next_back()
                    .map(|character| !character.is_alphanumeric())
                    .unwrap_or(true);
                let after_ok = lower_text[end..]
                    .chars()
                    .next()
                    .map(|character| !character.is_alphanumeric())
                    .unwrap_or(true);
                before_ok && after_ok
            });
            if matched {
                matches.push((name.len(), project.id.clone()));
            }
        }
        matches.sort_by(|left, right| right.0.cmp(&left.0));
        let mut ids = Vec::new();
        for (_, id) in matches {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }

    pub fn best_resume_passage(&self, source_text: &str, query: &str) -> Option<ResumePassage> {
        let lower_query = query.to_lowercase();
        let mut tokens: Vec<String> = lower_query
            .split(|character: char| !character.is_alphanumeric())
            .filter(|token| token.len() >= 4)
            .map(|token| token.to_string())
            .collect();
        for term in TECH_TERMS_CI {
            if lower_query.contains(term) && !tokens.iter().any(|token| token == term) {
                tokens.push((*term).to_string());
            }
        }
        let stop_words = [
            "your", "about", "which", "what", "this", "that", "have", "with", "from", "tell",
            "does", "used", "using", "project", "work", "experience", "were", "would", "could",
        ];
        tokens.retain(|token| !stop_words.contains(&token.as_str()));

        let mut best: Option<(usize, usize, ResumePassage)> = None;
        for paragraph in &self.paragraphs {
            if paragraph.section.is_none() && paragraph.employer.is_none() && paragraph.project.is_none() && paragraph.role.is_none() && paragraph.responsibilities.is_empty() {
                continue;
            }
            let Some(slice) = source_text.get(paragraph.span.start..paragraph.span.end) else {
                continue;
            };
            if slice.trim().is_empty() {
                continue;
            }
            let lower_slice = slice.to_lowercase();
            let mut score = 0usize;
            for token in &tokens {
                if lower_slice.contains(token.as_str()) {
                    score += 1;
                }
            }
            let project = self
                .projects
                .iter()
                .find(|project| project.paragraph_id == paragraph.id);
            let passage = ResumePassage {
                passage: slice.to_string(),
                project_id: project.map(|entry| entry.id.clone()),
                project_name: project.map(|entry| entry.name.clone()),
            };
            let replace = match &best {
                None => true,
                Some((best_score, best_order, _)) => {
                    score > *best_score
                        || (score == *best_score && paragraph.id < *best_order)
                }
            };
            if replace {
                best = Some((score, paragraph.id, passage));
            }
        }
        if let Some((score, _, passage)) = best {
            if score > 0 {
                return Some(passage);
            }
        }
        self.paragraphs.iter().find_map(|paragraph| {
            let slice = source_text.get(paragraph.span.start..paragraph.span.end)?;
            if slice.trim().is_empty() || paragraph.employer.is_none() && paragraph.project.is_none() && paragraph.role.is_none() && paragraph.responsibilities.is_empty() && paragraph.technologies.is_empty() {
                return None;
            }
            let project = self
                .projects
                .iter()
                .find(|project| project.paragraph_id == paragraph.id);
            Some(ResumePassage {
                passage: slice.to_string(),
                project_id: project.map(|entry| entry.id.clone()),
                project_name: project.map(|entry| entry.name.clone()),
            })
        })
    }
}

fn build_fit(state: &InterviewState, model: Option<&ModelInfo>) -> ContextFitSummary {
    let resume_tokens = state
        .resume
        .as_ref()
        .map(|resume| ((resume.document.summary_text.len() as u64) + 2) / 3)
        .unwrap_or(0);
    let jd_tokens = state
        .job_description
        .as_ref()
        .map(|document| ((document.summary_text.len() as u64) + 2) / 3)
        .unwrap_or(0);
    let combined_tokens = resume_tokens.saturating_add(jd_tokens);
    let model_response_allowance = model
        .and_then(|model| model.max_output_tokens)
        .filter(|value| *value > 0);
    let response_allowance_fallback = model_response_allowance.is_none();
    let response_allowance = model_response_allowance.unwrap_or(DEFAULT_RESPONSE_ALLOWANCE);
    let context_length = model
        .and_then(|model| model.context_length)
        .filter(|value| *value > 0);
    let safety_margin = context_length
        .map(|context| (context / 10).max(MIN_SAFETY_MARGIN))
        .unwrap_or(MIN_SAFETY_MARGIN);
    let available_tokens = context_length.map(|context| {
        context
            .saturating_sub(response_allowance)
            .saturating_sub(safety_margin)
    });
    let both_reviewed = state.resume.is_some() && state.job_description.is_some();

    let (status, message) = if !both_reviewed {
        (
            ContextFitStatus::Unknown,
            "Review both the résumé and job description to check context fit.".to_string(),
        )
    } else if state.context_scope == ContextScope::ProblemOnly {
        (
            ContextFitStatus::NotApplicable,
            "Problem only omits the reviewed résumé, job description, their indexes, personal facts, and notes from answer requests. The reviewed texts stay in RAM for this session."
                .to_string(),
        )
    } else if model.is_none() {
        (
            ContextFitStatus::Unknown,
            "Choose a model before checking context fit.".to_string(),
        )
    } else if context_length.is_none() {
        (
            ContextFitStatus::Unknown,
            format!(
                "The selected model does not report a context limit, so the reviewed texts cannot be verified to fit. They are estimated at {combined_tokens} tokens. Edit a shorter copy or choose another model."
            ),
        )
    } else {
        let available = available_tokens.unwrap_or(0);
        if combined_tokens > available {
            (
                ContextFitStatus::TooLarge,
                format!(
                    "The reviewed résumé and job description are estimated at {combined_tokens} tokens, but this model leaves {available} tokens for them after a {response_allowance}-token response allowance and a {safety_margin}-token safety margin. Edit a shorter copy or choose another model."
                ),
            )
        } else {
            (
                ContextFitStatus::Fits,
                format!(
                    "Estimated résumé and job description summaries: {combined_tokens} tokens. This model leaves {available} tokens after the {response_allowance}-token response allowance and {safety_margin}-token safety margin."
                ),
            )
        }
    };

    ContextFitSummary {
        status,
        resume_tokens,
        jd_tokens,
        combined_tokens,
        context_length,
        response_allowance,
        response_allowance_fallback,
        safety_margin,
        available_tokens,
        message,
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Clone, Debug)]
struct FieldSpan {
    value: String,
    #[allow(dead_code)]
    span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SectionKind {
    Summary,
    Experience,
    Projects,
    Skills,
    Education,
    Other,
}

#[derive(Clone, Debug)]
struct Line {
    text: String,
    start: usize,
    end: usize,
}

#[derive(Clone, Debug)]
struct OpenParagraph {
    start: usize,
    end: usize,
    section: Option<SectionKind>,
    is_heading: bool,
    lines: Vec<Line>,
    has_date_range: bool,
}

#[derive(Clone, Debug)]
pub struct ResumeIndex {
    paragraphs: Vec<ResumeParagraph>,
    projects: Vec<ResumeProject>,
}

#[derive(Clone, Debug)]
struct ResumeParagraph {
    #[allow(dead_code)]
    id: usize,
    #[allow(dead_code)]
    span: Span,
    #[allow(dead_code)]
    section: Option<SectionKind>,
    employer: Option<FieldSpan>,
    project: Option<FieldSpan>,
    role: Option<FieldSpan>,
    dates: Option<FieldSpan>,
    technologies: Vec<FieldSpan>,
    responsibilities: Vec<FieldSpan>,
    results: Vec<FieldSpan>,
}

#[derive(Clone, Debug)]
struct ResumeProject {
    id: String,
    name: String,
    #[allow(dead_code)]
    name_span: Span,
    dates: Option<FieldSpan>,
    technologies: Vec<FieldSpan>,
    #[allow(dead_code)]
    paragraph_id: usize,
}

const TECH_TERMS_CI: &[&str] = &[
    "spring boot",
    "node.js",
    "next.js",
    "postgresql",
    "javascript",
    "typescript",
    "kubernetes",
    "tensorflow",
    "mongodb",
    "terraform",
    "graphql",
    "pytorch",
    "angular",
    "python",
    "kotlin",
    "docker",
    "django",
    "spring",
    "flask",
    "redis",
    "mysql",
    "azure",
    "linux",
    "react",
    "swift",
    "scala",
    "html",
    "css",
    "aws",
    "gcp",
    "ruby",
    "java",
    "rust",
    "rest",
    "vue",
    "sql",
    "git",
    "php",
    ".net",
];

const TECH_TERMS_CS: &[&str] = &["C++", "C#", "C", "Go"];

const ACTION_VERBS: &[&str] = &[
    "led",
    "built",
    "developed",
    "designed",
    "implemented",
    "created",
    "managed",
    "owned",
    "delivered",
    "collaborated",
    "improved",
    "reduced",
    "increased",
    "automated",
    "migrated",
    "architected",
    "mentored",
    "analyzed",
    "tested",
    "deployed",
    "maintained",
    "integrated",
    "optimized",
    "launched",
    "spearheaded",
    "coordinated",
    "supported",
    "wrote",
    "engineered",
    "streamlined",
    "refactored",
    "configured",
    "established",
    "drove",
    "partnered",
    "presented",
    "researched",
    "trained",
    "supervised",
    "facilitated",
    "resolved",
    "investigated",
    "instrumented",
    "monitored",
];

const MONTH_PATTERN: &str = r"(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)";

impl ResumeIndex {
    fn build(text: &str) -> Self {
        let raw_paragraphs = build_paragraphs(text);
        let mut paragraphs = Vec::with_capacity(raw_paragraphs.len());
        let mut projects: Vec<ResumeProject> = Vec::new();

        for (paragraph_id, raw) in raw_paragraphs.iter().enumerate() {
            let mut paragraph = ResumeParagraph {
                id: paragraph_id,
                span: Span {
                    start: raw.start,
                    end: raw.end,
                },
                section: raw.section,
                employer: None,
                project: None,
                role: None,
                dates: None,
                technologies: Vec::new(),
                responsibilities: Vec::new(),
                results: Vec::new(),
            };
            if !raw.is_heading && raw.end > raw.start && raw.end <= text.len() {
                let content = &text[raw.start..raw.end];
                let base = raw.start;
                paragraph.dates = find_on_non_bullet_lines(content, 4, find_date_range)
                    .or_else(|| find_date_range(content))
                    .and_then(|range| field_from_range(content, base, range));
                paragraph.role = find_on_non_bullet_lines(content, 4, |line| {
                    role_regex().find(line).map(|matched| matched.range())
                })
                .and_then(|range| field_from_range(content, base, range));
                paragraph.employer = find_employer(
                    content,
                    base,
                    raw,
                    paragraph.role.as_ref(),
                    paragraph.dates.as_ref(),
                );
                paragraph.project = find_project(content, base, raw);
                paragraph.technologies = find_technologies(content, base, raw);
                extract_responsibilities_and_results(content, base, raw, &mut paragraph);

                if let Some(project_field) = &paragraph.project {
                    let name = project_field.value.clone();
                    if !projects
                        .iter()
                        .any(|existing| existing.name.eq_ignore_ascii_case(name.as_str()))
                    {
                        let id = format!("project-{}", projects.len() + 1);
                        projects.push(ResumeProject {
                            id,
                            name,
                            name_span: project_field.span,
                            dates: paragraph.dates.clone(),
                            technologies: paragraph.technologies.clone(),
                            paragraph_id,
                        });
                    }
                }
            }
            paragraphs.push(paragraph);
        }

        ResumeIndex {
            paragraphs,
            projects,
        }
    }
}

fn split_lines(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for raw_line in text.split_inclusive('\n') {
        let without_newline = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let without_cr = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        let trimmed = without_cr.trim();
        if trimmed.is_empty() {
            lines.push(Line {
                text: String::new(),
                start: offset,
                end: offset,
            });
        } else {
            let leading = trimmed.as_ptr() as usize - without_cr.as_ptr() as usize;
            let start = offset + leading;
            let end = start + trimmed.len();
            lines.push(Line {
                text: trimmed.to_string(),
                start,
                end,
            });
        }
        offset += raw_line.len();
    }
    lines
}

fn heading_kind(line: &str) -> Option<SectionKind> {
    let cleaned = line
        .trim()
        .trim_start_matches('#')
        .trim()
        .trim_end_matches(':')
        .trim();
    let normalized = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    match normalized.as_str() {
        "summary" | "professional summary" | "profile" | "objective" | "career summary"
        | "about" | "about me" => Some(SectionKind::Summary),
        "experience" | "work experience" | "professional experience" | "employment"
        | "work history" | "relevant experience" => Some(SectionKind::Experience),
        "projects" | "personal projects" | "selected projects" | "technical projects"
        | "key projects" | "side projects" => Some(SectionKind::Projects),
        "skills" | "technical skills" | "technologies" | "tech stack" | "core skills"
        | "tools" | "skills & technologies" | "skills and technologies" => {
            Some(SectionKind::Skills)
        }
        "education" | "academic background" => Some(SectionKind::Education),
        "certifications" | "certificates" | "awards" | "publications"
        | "volunteer experience" | "leadership" | "extracurricular activities" => {
            Some(SectionKind::Other)
        }
        _ => None,
    }
}

fn build_paragraphs(text: &str) -> Vec<OpenParagraph> {
    let lines = split_lines(text);
    let mut paragraphs: Vec<OpenParagraph> = Vec::new();
    let mut current: Option<OpenParagraph> = None;
    let mut current_section: Option<SectionKind> = None;

    fn flush(current: &mut Option<OpenParagraph>, paragraphs: &mut Vec<OpenParagraph>) {
        if let Some(paragraph) = current.take() {
            paragraphs.push(paragraph);
        }
    }

    for line in lines {
        if line.text.is_empty() {
            flush(&mut current, &mut paragraphs);
            continue;
        }
        if let Some(kind) = heading_kind(&line.text) {
            flush(&mut current, &mut paragraphs);
            current_section = Some(kind);
            paragraphs.push(OpenParagraph {
                start: line.start,
                end: line.end,
                section: Some(kind),
                is_heading: true,
                lines: vec![line],
                has_date_range: false,
            });
            continue;
        }

        let line_has_date = find_date_range(&line.text).is_some();
        let line_is_bullet = starts_with_bullet(&line.text);
        let open_has_bullets = current
            .as_ref()
            .map(|open| open.lines.iter().any(|entry| starts_with_bullet(&entry.text)))
            .unwrap_or(false);
        let split_before = current
            .as_ref()
            .map(|open| {
                (current_section == Some(SectionKind::Projects)
                    && !line_is_bullet
                    && open_has_bullets)
                    || (line_has_date
                        && !line_is_bullet
                        && open.section == Some(SectionKind::Experience)
                        && (open.has_date_range
                            || (open.lines.len() >= 2 && role_regex().is_match(&line.text))))
            })
            .unwrap_or(false);
        if split_before {
            flush(&mut current, &mut paragraphs);
        }

        let same_section = current
            .as_ref()
            .map(|open| open.section == current_section)
            .unwrap_or(false);
        if same_section {
            if let Some(open) = current.as_mut() {
                open.end = line.end;
                if line_has_date {
                    open.has_date_range = true;
                }
                open.lines.push(line);
            }
        } else {
            flush(&mut current, &mut paragraphs);
            current = Some(OpenParagraph {
                start: line.start,
                end: line.end,
                section: current_section,
                is_heading: false,
                lines: vec![line],
                has_date_range: line_has_date,
            });
        }
    }
    flush(&mut current, &mut paragraphs);
    paragraphs
}

fn starts_with_bullet(text: &str) -> bool {
    text.trim()
        .chars()
        .next()
        .map(is_bullet_char)
        .unwrap_or(false)
}

fn is_bullet_char(character: char) -> bool {
    matches!(
        character,
        '•' | '◦' | '▪' | '▫' | '·' | '-' | '*' | '–' | '—'
    )
}

fn strip_bullet_marker(text: &str) -> (&str, usize) {
    let trimmed = text.trim_start();
    let Some(first) = trimmed.chars().next() else {
        return (trimmed, 0);
    };
    if is_bullet_char(first) {
        let rest = &trimmed[first.len_utf8()..];
        let rest_trimmed = rest.trim_start();
        let offset = rest_trimmed.as_ptr() as usize - text.as_ptr() as usize;
        (rest_trimmed, offset)
    } else {
        let offset = trimmed.as_ptr() as usize - text.as_ptr() as usize;
        (trimmed, offset)
    }
}

fn date_regexes() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let month_range = format!(
            r"(?i)\b{}\.?\s+(?:19|20)\d{{2}}\s*(?:[-–—]|to)\s*(?:{}\.?\s+(?:19|20)\d{{2}}|present|current|now)\b",
            MONTH_PATTERN, MONTH_PATTERN
        );
        let numeric_range = r"(?i)\b(?:0?[1-9]|1[0-2])/(?:19|20)\d{2}\s*(?:[-–—]|to)\s*(?:(?:0?[1-9]|1[0-2])/(?:19|20)\d{2}|present|current|now)\b".to_string();
        let year_range = r"(?i)\b(?:19|20)\d{2}\s*(?:[-–—]|to)\s*(?:(?:19|20)\d{2}|present|current|now)\b".to_string();
        let month_single = format!(r"(?i)\b{}\.?\s+(?:19|20)\d{{2}}\b", MONTH_PATTERN);
        vec![
            Regex::new(&month_range).expect("month range regex"),
            Regex::new(&numeric_range).expect("numeric range regex"),
            Regex::new(&year_range).expect("year range regex"),
            Regex::new(&month_single).expect("single month regex"),
        ]
    })
}

fn find_date_range(text: &str) -> Option<Range<usize>> {
    for regex in date_regexes() {
        if let Some(matched) = regex.find(text) {
            return Some(matched.range());
        }
    }
    None
}

fn role_regex() -> &'static Regex {
    static ROLE: OnceLock<Regex> = OnceLock::new();
    ROLE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:(?:senior|staff|principal|lead|junior|associate|head|chief|vp|vice)\s+)?(?:(?:software|backend|back-end|frontend|front-end|full[- ]stack|data|machine learning|ml|ai|devops|cloud|security|product|project|qa|quality|test|marketing|sales)\s+)?(?:engineer|developer|manager|intern|analyst|scientist|designer|architect|consultant|specialist|lead|director|administrator|programmer|researcher|coordinator|associate|founder|owner|officer|tester|teacher|tutor)\b")
            .expect("role regex")
    })
}

fn employer_label_regex() -> &'static Regex {
    static LABEL: OnceLock<Regex> = OnceLock::new();
    LABEL.get_or_init(|| {
        Regex::new(r"(?i)\b(?:employer|company|organization)\s*:\s*([^\n|;]{1,80})")
            .expect("employer label regex")
    })
}

fn at_employer_regex() -> &'static Regex {
    static AT: OnceLock<Regex> = OnceLock::new();
    AT.get_or_init(|| {
        Regex::new(r"(?i:\b(?:engineer|developer|manager|intern|analyst|scientist|designer|architect|consultant|specialist|lead|director|administrator|programmer|researcher|coordinator|associate|founder|owner|officer|tester)\s+at\s+)([A-Z][^\n|,;–—]{1,60})")
            .expect("employer at regex")
    })
}

fn project_label_regex() -> &'static Regex {
    static LABEL: OnceLock<Regex> = OnceLock::new();
    LABEL.get_or_init(|| {
        Regex::new(r"(?i)\bproject\s*:\s*([^\n]{1,80})").expect("project label regex")
    })
}

fn results_regex() -> &'static Regex {
    static RESULTS: OnceLock<Regex> = OnceLock::new();
    RESULTS.get_or_init(|| {
        Regex::new(r"(?i)(?:\b\d+(?:\.\d+)?\s*(?:%|x|ms|s|k|m|b|hrs?|hours?|days?|weeks?|months?|users?|customers?|requests?|dollars?)|\$\s*\d+|\b(?:reduced|increased|improved|saved|grew|decreased|cut|boosted|accelerated|achieved|optimized|raised|lowered|eliminated|generated)\b)")
            .expect("results regex")
    })
}

fn find_on_non_bullet_lines<F>(content: &str, max_lines: usize, predicate: F) -> Option<Range<usize>>
where
    F: Fn(&str) -> Option<Range<usize>>,
{
    let mut offset = 0usize;
    for (index, segment) in content.split_inclusive('\n').enumerate() {
        if index >= max_lines {
            break;
        }
        let line = segment.strip_suffix('\n').unwrap_or(segment);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim();
        if !trimmed.is_empty() && !starts_with_bullet(trimmed) {
            if let Some(range) = predicate(trimmed) {
                let leading = trimmed.as_ptr() as usize - line.as_ptr() as usize;
                return Some(
                    (offset + leading + range.start)..(offset + leading + range.end),
                );
            }
        }
        offset += segment.len();
    }
    None
}

fn trim_range(content: &str, range: Range<usize>) -> Option<Range<usize>> {
    if range.start > range.end || range.end > content.len() {
        return None;
    }
    let slice = content.get(range.clone())?;
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return None;
    }
    let offset = trimmed.as_ptr() as usize - slice.as_ptr() as usize;
    let start = range.start + offset;
    let end = start + trimmed.len();
    Some(start..end)
}

fn field_from_range(content: &str, base: usize, range: Range<usize>) -> Option<FieldSpan> {
    let trimmed = trim_range(content, range)?;
    let value = content.get(trimmed.clone())?.to_string();
    Some(FieldSpan {
        value,
        span: Span {
            start: base + trimmed.start,
            end: base + trimmed.end,
        },
    })
}

fn find_capture_field(content: &str, base: usize, regex: &Regex) -> Option<FieldSpan> {
    let captures: Captures<'_> = regex.captures(content)?;
    let capture = captures.get(1)?;
    field_from_range(content, base, capture.range())
}

fn find_employer(
    content: &str,
    base: usize,
    raw: &OpenParagraph,
    role: Option<&FieldSpan>,
    dates: Option<&FieldSpan>,
) -> Option<FieldSpan> {
    if let Some(field) = find_capture_field(content, base, employer_label_regex()) {
        return Some(field);
    }
    if let Some(field) = find_capture_field(content, base, at_employer_regex()) {
        return Some(field);
    }
    if raw.section != Some(SectionKind::Experience) {
        return None;
    }

    let first_line_end = content.find('\n').unwrap_or(content.len());
    let first_line = &content[..first_line_end];
    if !starts_with_bullet(first_line.trim()) {
        let segments = split_separator_segments(first_line);
        if segments.len() >= 2 {
            let mut role_segment = false;
            let mut candidates: Vec<Range<usize>> = Vec::new();
            for segment in segments {
                let Some(trimmed) = trim_range(first_line, segment) else {
                    continue;
                };
                let Some(slice) = first_line.get(trimmed.clone()) else {
                    continue;
                };
                if role_regex().is_match(slice) {
                    role_segment = true;
                } else if find_date_range(slice).is_some() {
                    // Date segment is not an employer candidate.
                } else if slice.chars().filter(|character| character.is_alphabetic()).count() >= 2
                    && slice.len() <= 80
                {
                    candidates.push(trimmed);
                }
            }
            if role_segment && candidates.len() == 1 {
                return field_from_range(content, base, candidates[0].clone());
            }
        }
    }

    if role.is_some() && dates.is_some() {
        let trimmed_first = first_line.trim();
        if !trimmed_first.is_empty()
            && trimmed_first.len() <= 60
            && !starts_with_bullet(trimmed_first)
            && !role_regex().is_match(trimmed_first)
            && find_date_range(trimmed_first).is_none()
            && trimmed_first
                .chars()
                .filter(|character| character.is_alphabetic())
                .count()
                >= 2
        {
            if let Some(range) = trim_range(first_line, 0..first_line.len()) {
                return field_from_range(content, base, range);
            }
        }
    }
    None
}

fn find_project(content: &str, base: usize, raw: &OpenParagraph) -> Option<FieldSpan> {
    if let Some(field) = find_capture_field(content, base, project_label_regex()) {
        return Some(field);
    }
    if raw.section != Some(SectionKind::Projects) {
        return None;
    }
    let first_line_end = content.find('\n').unwrap_or(content.len());
    let first_line = &content[..first_line_end];
    let trimmed_line = first_line.trim();
    if trimmed_line.is_empty() || starts_with_bullet(trimmed_line) {
        return None;
    }
    let segments = split_separator_segments(first_line);
    let first_segment = segments.first().cloned().unwrap_or(0..first_line.len());
    let trimmed_range = trim_range(first_line, first_segment)?;
    let slice = first_line.get(trimmed_range.clone())?;
    if slice.len() > 100
        || slice
            .chars()
            .filter(|character| character.is_alphabetic())
            .count()
            < 2
    {
        return None;
    }
    if let Some(date_range) = find_date_range(slice) {
        if date_range.start == 0 && date_range.end == slice.len() {
            return None;
        }
    }
    field_from_range(content, base, trimmed_range)
}

fn split_separator_segments(line: &str) -> Vec<Range<usize>> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    for (index, character) in line.char_indices() {
        let is_separator = character == '|'
            || character == '—'
            || character == '–'
            || (character == '-'
                && line[..index].ends_with(' ')
                && line[index + 1..].starts_with(' '));
        if is_separator {
            segments.push(start..index);
            start = index + character.len_utf8();
        }
    }
    segments.push(start..line.len());
    segments
}

fn tech_label_colon(line: &str) -> Option<usize> {
    if starts_with_bullet(line) {
        return None;
    }
    let colon = line.find(':')?;
    let label = line[..colon].trim().to_ascii_lowercase();
    let matches_label = matches!(
        label.as_str(),
        "technologies"
            | "tech stack"
            | "tools"
            | "skills"
            | "technical skills"
            | "core skills"
            | "languages"
            | "frameworks"
            | "libraries"
            | "technologies used"
    );
    if matches_label {
        Some(colon)
    } else {
        None
    }
}

fn find_term_with_boundary(
    content: &str,
    lower_content: &str,
    term: &str,
    case_sensitive: bool,
) -> Option<Range<usize>> {
    let haystack = if case_sensitive {
        content
    } else {
        lower_content
    };
    let needle = if case_sensitive {
        term.to_string()
    } else {
        term.to_ascii_lowercase()
    };
    for (start, matched) in haystack.match_indices(needle.as_str()) {
        let end = start + matched.len();
        if boundary_ok(content, start, end) {
            return Some(start..end);
        }
    }
    None
}

fn boundary_ok(content: &str, start: usize, end: usize) -> bool {
    fn token_char(character: char) -> bool {
        character.is_alphanumeric() || matches!(character, '#' | '+' | '.')
    }
    let before = content[..start].chars().next_back();
    let after = content[end..].chars().next();
    before.map(|character| !token_char(character)).unwrap_or(true)
        && after.map(|character| !token_char(character)).unwrap_or(true)
}

fn ranges_overlap(first: &Range<usize>, second: &Range<usize>) -> bool {
    first.start < second.end && second.start < first.end
}

fn find_technologies(content: &str, base: usize, raw: &OpenParagraph) -> Vec<FieldSpan> {
    let mut spans: Vec<FieldSpan> = Vec::new();
    for line in &raw.lines {
        if line.start < base || line.end < line.start || line.end > base + content.len() {
            continue;
        }
        let line_local_start = line.start - base;
        let line_local_end = line.end - base;
        let Some(line_slice) = content.get(line_local_start..line_local_end) else {
            continue;
        };
        if let Some(colon) = tech_label_colon(line_slice) {
            let rest_local_start = line_local_start + colon + 1;
            let Some(rest) = content.get(rest_local_start..line_local_end) else {
                continue;
            };
            let mut token_start = 0usize;
            for (index, character) in rest
                .char_indices()
                .chain(std::iter::once((rest.len(), ',')))
            {
                let is_separator = matches!(character, ',' | ';' | '|' | '•' | '·');
                if is_separator || index == rest.len() {
                    let token = &rest[token_start..index];
                    if let Some(range) = trim_range(token, 0..token.len()) {
                        let local_range = (rest_local_start + token_start + range.start)
                            ..(rest_local_start + token_start + range.end);
                        if local_range.len() <= 80 {
                            if let Some(field) = field_from_range(content, base, local_range) {
                                if !spans.iter().any(|existing| {
                                    existing.span.start == field.span.start
                                        && existing.span.end == field.span.end
                                }) {
                                    spans.push(field);
                                }
                            }
                        }
                    }
                    token_start = index + character.len_utf8();
                }
            }
        } else {
            let lower_line = line_slice.to_ascii_lowercase();
            let mut local_matches: Vec<Range<usize>> = Vec::new();
            for term in TECH_TERMS_CI {
                if let Some(range) =
                    find_term_with_boundary(line_slice, &lower_line, term, false)
                {
                    if !local_matches
                        .iter()
                        .any(|existing| ranges_overlap(existing, &range))
                    {
                        local_matches.push(range);
                    }
                }
            }
            for term in TECH_TERMS_CS {
                if let Some(range) =
                    find_term_with_boundary(line_slice, &lower_line, term, true)
                {
                    if !local_matches
                        .iter()
                        .any(|existing| ranges_overlap(existing, &range))
                    {
                        local_matches.push(range);
                    }
                }
            }
            for range in local_matches {
                let local_range =
                    (line_local_start + range.start)..(line_local_start + range.end);
                if let Some(field) = field_from_range(content, base, local_range) {
                    if !spans.iter().any(|existing| {
                        existing.span.start == field.span.start
                            && existing.span.end == field.span.end
                    }) {
                        spans.push(field);
                    }
                }
            }
        }
        if spans.len() >= 64 {
            break;
        }
    }
    spans
}

fn extract_responsibilities_and_results(
    content: &str,
    base: usize,
    raw: &OpenParagraph,
    paragraph: &mut ResumeParagraph,
) {
    let allowed = matches!(
        raw.section,
        Some(SectionKind::Experience) | Some(SectionKind::Projects)
    ) || paragraph.employer.is_some()
        || paragraph.role.is_some()
        || paragraph.project.is_some();
    if !allowed {
        return;
    }
    for line in &raw.lines {
        if line.start < base || line.end < line.start || line.end > base + content.len() {
            continue;
        }
        let line_local_start = line.start - base;
        let line_local_end = line.end - base;
        let Some(line_slice) = content.get(line_local_start..line_local_end) else {
            continue;
        };
        let (content_slice, offset_in_line) = strip_bullet_marker(line_slice);
        if content_slice.is_empty() {
            continue;
        }
        let is_bullet = starts_with_bullet(line_slice);
        let first_word = content_slice
            .split(|character: char| {
                character.is_whitespace() || matches!(character, ':' | '-' | '—' | '–')
            })
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let action_verb = ACTION_VERBS.contains(&first_word.as_str());
        let lower_content = content_slice.to_ascii_lowercase();
        let label_line = [
            "responsibilities",
            "responsibility",
            "achievements",
            "achievement",
            "impact",
            "results",
            "result",
        ]
        .iter()
        .any(|label| lower_content.starts_with(label));
        if !(is_bullet || action_verb || label_line) {
            continue;
        }
        let start_local = line_local_start + offset_in_line;
        let end_local = start_local + content_slice.len();
        if let Some(field) = field_from_range(content, base, start_local..end_local) {
            if paragraph.responsibilities.len() < 64 {
                paragraph.responsibilities.push(field.clone());
            }
            if paragraph.results.len() < 64 && results_regex().is_match(&field.value) {
                paragraph.results.push(field);
            }
        }
    }
}

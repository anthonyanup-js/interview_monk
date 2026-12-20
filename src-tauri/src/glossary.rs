use std::collections::{BTreeMap, HashSet};

use regex::Regex;
use serde::Serialize;

use crate::interview::ResumeIndex;

const MAX_GLOSSARY_TERMS: usize = 320;
const MAX_SUGGESTIONS: usize = 16;

#[derive(Clone, Debug)]
pub struct Glossary {
    terms: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlossarySuggestion {
    pub id: String,
    pub start: usize,
    pub end: usize,
    pub heard: String,
    pub alternatives: Vec<String>,
    pub reason: String,
}

#[derive(Clone, Debug)]
struct Span {
    start_byte: usize,
    end_byte: usize,
    start_utf16: usize,
    end_utf16: usize,
    text: String,
}

const KNOWN_TERMS: &[&str] = &[
    "PostgreSQL",
    "MySQL",
    "MariaDB",
    "MongoDB",
    "Redis",
    "SQLite",
    "SQL Server",
    "Oracle Database",
    "DynamoDB",
    "Cassandra",
    "Elasticsearch",
    "CockroachDB",
    "Firestore",
    "NoSQL",
    "SQL",
    "GraphQL",
    "REST",
    "gRPC",
    "Kubernetes",
    "Docker",
    "Terraform",
    "JavaScript",
    "TypeScript",
    "Python 3",
    "Python",
    "Java",
    "Kotlin",
    "Swift",
    "Rust",
    "Go",
    "C++",
    "C#",
    "Ruby",
    "PHP",
    "Scala",
    "React",
    "Angular",
    "Vue",
    "Node.js",
    "Next.js",
    "Spring Boot",
    "Spring",
    "Django",
    "Flask",
    "AWS",
    "GCP",
    "Azure",
    "Linux",
    "TensorFlow",
    "PyTorch",
    "Kafka",
    "RabbitMQ",
    "OAuth",
    "JWT",
    "HTTP",
    "HTTPS",
    "WebSocket",
    "WebAssembly",
    "gRPC-Web",
    "OpenAPI",
    "Swagger",
    "Prisma",
    "Hibernate",
    "Maven",
    "Gradle",
    "npm",
    "pnpm",
    "Yarn",
    "Git",
    "GitHub",
    "GitLab",
];

impl Glossary {
    pub fn build(resume_text: &str, jd_text: &str, resume_index: Option<&ResumeIndex>) -> Self {
        let mut terms: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut add = |term: &str| {
            let trimmed = term.trim();
            if trimmed.chars().count() < 2 || trimmed.chars().count() > 64 {
                return;
            }
            if trimmed.chars().any(|character| character.is_control()) {
                return;
            }
            let key = trimmed.to_lowercase();
            if seen.insert(key) {
                terms.push(trimmed.to_string());
            }
        };
        for term in KNOWN_TERMS {
            add(term);
        }
        let combined = format!("{resume_text}\n{jd_text}");
        if let Some(index) = resume_index {
            for project in index.all_project_details(resume_text) {
                add(project.name.as_str());
                for technology in &project.technologies {
                    add(technology.as_str());
                }
            }
        }
        if let Ok(acronym_regex) = Regex::new(r"\b[A-Z][A-Z0-9]{1,5}\b") {
            let ignored = [
                "THE", "AND", "FOR", "WITH", "FROM", "THIS", "THAT", "YOU", "ARE", "WAS",
                "WERE", "NOT", "BUT", "ALL", "ANY", "CAN", "HAS", "HAVE", "OUR", "YOUR", "ITS",
                "WHO", "WHY", "HOW", "WHAT", "WHEN", "WHERE", "WORK", "TEAM", "ROLE", "JOB",
                "RESUME", "SUMMARY", "SKILLS", "EDUCATION", "EXPERIENCE", "PROJECTS",
            ];
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for found in acronym_regex.find_iter(&combined) {
                let value = found.as_str();
                if ignored.contains(&value) {
                    continue;
                }
                *counts.entry(value.to_string()).or_insert(0) += 1;
            }
            for (value, count) in counts {
                if count >= 2 || value.len() >= 3 {
                    add(value.as_str());
                }
            }
        }
        if let Ok(capitalized_regex) = Regex::new(r"\b[A-Z][A-Za-z0-9.+#-]{2,}(?:\s+[A-Z][A-Za-z0-9.+#-]{2,}){0,2}\b") {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for found in capitalized_regex.find_iter(&combined) {
                *counts.entry(found.as_str().to_string()).or_insert(0) += 1;
            }
            let mut entries: Vec<(String, usize)> = counts.into_iter().collect();
            entries.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            for (value, count) in entries.into_iter().take(90) {
                if count >= 2 {
                    add(value.as_str());
                }
            }
        }
        if terms.len() > MAX_GLOSSARY_TERMS {
            terms.truncate(MAX_GLOSSARY_TERMS);
        }
        terms.sort_by(|left, right| {
            right
                .chars()
                .count()
                .cmp(&left.chars().count())
                .then_with(|| left.cmp(right))
        });
        Self { terms }
    }

    pub fn suggestion_bytes(&self) -> usize {
        self.terms.iter().map(|term| term.len()).sum()
    }
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '+' | '#' | '.')
}

fn token_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut current_start: Option<(usize, usize)> = None;
    let mut utf16_pos = 0usize;
    let mut current_utf16_start = 0usize;
    for (byte_index, character) in text.char_indices() {
        if is_word_char(character) {
            if current_start.is_none() {
                current_start = Some((byte_index, utf16_pos));
                current_utf16_start = utf16_pos;
            }
        } else if let Some((start_byte, _)) = current_start.take() {
            let end_byte = byte_index;
            let slice = &text[start_byte..end_byte];
            let trimmed = slice.trim_end_matches('.');
            if !trimmed.is_empty() {
                let end_utf16 = current_utf16_start
                    + trimmed.encode_utf16().count();
                spans.push(Span {
                    start_byte,
                    end_byte: start_byte + trimmed.len(),
                    start_utf16: current_utf16_start,
                    end_utf16,
                    text: trimmed.to_string(),
                });
            }
        }
        utf16_pos += character.len_utf16();
    }
    if let Some((start_byte, _)) = current_start {
        let slice = &text[start_byte..];
        let trimmed = slice.trim_end_matches('.');
        if !trimmed.is_empty() {
            let end_utf16 = current_utf16_start + trimmed.encode_utf16().count();
            spans.push(Span {
                start_byte,
                end_byte: start_byte + trimmed.len(),
                start_utf16: current_utf16_start,
                end_utf16,
                text: trimmed.to_string(),
            });
        }
    }
    spans
}

fn edit_distance_at_most_one(first: &str, second: &str) -> bool {
    let first: Vec<char> = first.chars().flat_map(|value| value.to_lowercase()).collect();
    let second: Vec<char> = second.chars().flat_map(|value| value.to_lowercase()).collect();
    if first == second {
        return false;
    }
    let length_difference = first.len().abs_diff(second.len());
    if length_difference > 1 {
        return false;
    }
    if first.len() == second.len() {
        let mut differences = 0usize;
        for (left, right) in first.iter().zip(second.iter()) {
            if left != right {
                differences += 1;
                if differences > 1 {
                    return false;
                }
            }
        }
        differences == 1
    } else {
        let (shorter, longer) = if first.len() < second.len() {
            (first.as_slice(), second.as_slice())
        } else {
            (second.as_slice(), first.as_slice())
        };
        let mut first_index = 0usize;
        let mut second_index = 0usize;
        let mut skipped = false;
        while first_index < shorter.len() && second_index < longer.len() {
            if shorter[first_index] == longer[second_index] {
                first_index += 1;
                second_index += 1;
            } else if skipped {
                return false;
            } else {
                skipped = true;
                second_index += 1;
            }
        }
        true
    }
}

fn is_numeric_like(token: &str) -> bool {
    token
        .chars()
        .all(|character| character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | '^' | 'e' | 'E'))
}

fn find_phrase_matches(text: &str, phrase: &str) -> Vec<(usize, usize)> {
    let lower = text.to_lowercase();
    let pattern = phrase.to_lowercase();
    let mut results = Vec::new();
    let mut search_from = 0usize;
    while let Some(relative) = lower[search_from..].find(pattern.as_str()) {
        let start = search_from + relative;
        let end = start + pattern.len();
        let before_ok = lower[..start]
            .chars()
            .next_back()
            .map(|character| !character.is_alphanumeric())
            .unwrap_or(true);
        let after_ok = lower[end..]
            .chars()
            .next()
            .map(|character| !character.is_alphanumeric())
            .unwrap_or(true);
        if before_ok && after_ok {
            let start_utf16 = lower[..start].encode_utf16().count();
            let end_utf16 = start_utf16 + lower[start..end].encode_utf16().count();
            results.push((start_utf16, end_utf16));
        }
        search_from = end.max(start + 1);
    }
    results
}

const CONFUSING_PHRASES: &[(&str, &[&str])] = &[
    ("less than or equal", &["less than or equal", "less than"]),
    ("greater than or equal", &["greater than or equal", "greater than"]),
    ("no more than", &["no more than", "exactly"]),
    ("strictly less", &["strictly less", "less than or equal"]),
    ("strictly greater", &["strictly greater", "greater than or equal"]),
    ("less than", &["less than", "less than or equal"]),
    ("greater than", &["greater than", "greater than or equal"]),
    ("at most", &["at most", "exactly"]),
    ("at least", &["at least", "exactly"]),
    ("exactly", &["exactly", "at most"]),
    ("zero-based", &["zero-based", "one-based"]),
    ("zero based", &["zero-based", "one-based"]),
    ("one-based", &["one-based", "zero-based"]),
    ("one based", &["one-based", "zero-based"]),
    ("inclusive", &["inclusive", "exclusive"]),
    ("exclusive", &["exclusive", "inclusive"]),
    ("ascending", &["ascending", "descending"]),
    ("descending", &["descending", "ascending"]),
];

pub fn suggestions_for(text: &str, glossary: &Glossary) -> Vec<GlossarySuggestion> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut suggestions: Vec<GlossarySuggestion> = Vec::new();
    let mut used_ranges: Vec<(usize, usize)> = Vec::new();

    let mut utf16_map: Vec<(usize, usize)> = Vec::new();
    {
        let mut utf16_pos = 0usize;
        for (byte_index, character) in text.char_indices() {
            utf16_map.push((byte_index, utf16_pos));
            utf16_pos += character.len_utf16();
        }
        utf16_map.push((text.len(), utf16_pos));
    }
    let utf16_to_byte = |target: usize| -> usize {
        utf16_map
            .iter()
            .find(|(_, utf16)| *utf16 >= target)
            .map(|(byte, _)| *byte)
            .unwrap_or(text.len())
    };

    for (phrase, alternatives) in CONFUSING_PHRASES {
        for (start_utf16, end_utf16) in find_phrase_matches(text, phrase) {
            if used_ranges
                .iter()
                .any(|(start, end)| start_utf16 < *end && *start < end_utf16)
            {
                continue;
            }
            let start_byte = utf16_to_byte(start_utf16);
            let end_byte = utf16_to_byte(end_utf16);
            let heard = text.get(start_byte..end_byte).unwrap_or(*phrase).to_string();
            used_ranges.push((start_utf16, end_utf16));
            suggestions.push(GlossarySuggestion {
                id: format!("g{start_utf16}-{end_utf16}"),
                start: start_utf16,
                end: end_utf16,
                heard,
                alternatives: alternatives.iter().map(|value| (*value).to_string()).collect(),
                reason: "Check this bound, ordering, or index phrase.".to_string(),
            });
        }
    }

    let spans = token_spans(text);
    for span in spans {
        if used_ranges
            .iter()
            .any(|(start, end)| span.start_utf16 < *end && *start < span.end_utf16)
        {
            continue;
        }
        if is_numeric_like(&span.text) {
            continue;
        }
        let lower = span.text.to_lowercase();
        let normalized: String = lower
            .trim_matches(|character: char| !character.is_alphanumeric() && !matches!(character, '+' | '#'))
            .to_string();
        if normalized.len() < 3 {
            continue;
        }
        if normalized == "sql" || normalized == "nosql" {
            suggestions.push(GlossarySuggestion {
                id: format!("g{}-{}", span.start_utf16, span.end_utf16),
                start: span.start_utf16,
                end: span.end_utf16,
                heard: span.text.clone(),
                alternatives: vec!["SQL".to_string(), "NoSQL".to_string()],
                reason: "SQL and NoSQL are different; choose the exact term that was said.".to_string(),
            });
            used_ranges.push((span.start_utf16, span.end_utf16));
            continue;
        }
        let mut exact_match = false;
        let mut fuzzy_alternative: Option<String> = None;
        for term in &glossary.terms {
            let term_lower = term.to_lowercase();
            if term_lower == normalized {
                exact_match = true;
                break;
            }
        }
        if exact_match {
            continue;
        }
        if normalized.chars().all(|character| character.is_ascii_alphabetic() || matches!(character, '+' | '#'))
            && normalized.len() >= 4
        {
            for term in &glossary.terms {
                if term.contains(' ') {
                    continue;
                }
                let term_lower = term.to_lowercase();
                if term_lower.len() < 4
                    || !term_lower
                        .chars()
                        .all(|character| character.is_alphabetic() || matches!(character, '+' | '#'))
                {
                    continue;
                }
                if edit_distance_at_most_one(normalized.as_str(), term_lower.as_str()) {
                    fuzzy_alternative = Some(term.clone());
                    break;
                }
            }
        }
        if let Some(alternative) = fuzzy_alternative {
            suggestions.push(GlossarySuggestion {
                id: format!("g{}-{}", span.start_utf16, span.end_utf16),
                start: span.start_utf16,
                end: span.end_utf16,
                heard: span.text.clone(),
                alternatives: vec![alternative],
                reason: "Similar to a term in the reviewed documents. Keep the exact wording you heard if it differs.".to_string(),
            });
            used_ranges.push((span.start_utf16, span.end_utf16));
        }
    }

    suggestions.sort_by_key(|suggestion| (suggestion.start, suggestion.end));
    suggestions.truncate(MAX_SUGGESTIONS);
    suggestions
}

pub fn apply_suggestion(
    text: &str,
    suggestion_id: &str,
    replacement: &str,
    glossary: &Glossary,
) -> Result<String, String> {
    let suggestions = suggestions_for(text, glossary);
    let suggestion = suggestions
        .into_iter()
        .find(|entry| entry.id == suggestion_id)
        .ok_or_else(|| "That wording suggestion is no longer current. Review the draft again.".to_string())?;
    if !suggestion
        .alternatives
        .iter()
        .any(|alternative| alternative == replacement)
    {
        return Err("Choose one of the suggested alternatives for this wording.".to_string());
    }
    let range = utf16_range_to_byte_range(text, suggestion.start, suggestion.end)
        .ok_or_else(|| "That wording span could not be located in the draft.".to_string())?;
    let mut next = String::with_capacity(text.len() + replacement.len());
    next.push_str(&text[..range.0]);
    next.push_str(replacement);
    next.push_str(&text[range.1..]);
    Ok(next)
}

fn utf16_range_to_byte_range(text: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    if start > end {
        return None;
    }
    let mut start_byte = None;
    let mut end_byte = None;
    let mut utf16_pos = 0usize;
    for (byte_index, character) in text.char_indices() {
        if utf16_pos == start && start_byte.is_none() {
            start_byte = Some(byte_index);
        }
        if utf16_pos == end && end_byte.is_none() {
            end_byte = Some(byte_index);
        }
        utf16_pos += character.len_utf16();
    }
    if utf16_pos == start && start_byte.is_none() {
        start_byte = Some(text.len());
    }
    if utf16_pos == end && end_byte.is_none() {
        end_byte = Some(text.len());
    }
    Some((start_byte?, end_byte?))
}

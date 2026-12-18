use std::fmt;
use std::io::{self, Cursor, ErrorKind, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

use quick_xml::events::Event;
use quick_xml::Reader;
use pdf_extract::{Document, MediaBox, OutputDev, OutputError, Transform};
use serde::Serialize;
use zip::ZipArchive;

use crate::interview::MAX_REVIEWED_TEXT_BYTES;

pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;

const MAX_DOCX_ENTRIES: usize = 512;
const MAX_DOCX_TOTAL_EXPANDED: u64 = 32 * 1024 * 1024;
const MAX_DOCX_DOCUMENT_XML: usize = 16 * 1024 * 1024;
const MAX_PDF_PAGES: usize = 50;
const EXTRACTION_TIME_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DocumentFileKind {
    Txt,
    Pdf,
    Docx,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentExtraction {
    pub file_type: String,
    pub page_count: Option<u32>,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionErrorKind {
    Unsupported,
    TooLarge,
    TooManyPages,
    Timeout,
    Encrypted,
    Scanned,
    Corrupt,
    Empty,
    PoorlyExtracted,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentExtractionError {
    pub file_type: String,
    pub kind: ExtractionErrorKind,
    pub message: String,
}

impl DocumentExtractionError {
    fn new(file_type: &str, kind: ExtractionErrorKind, message: String) -> Self {
        Self {
            file_type: file_type.to_string(),
            kind,
            message,
        }
    }
}

impl fmt::Display for DocumentExtractionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DocumentExtractionError {}

pub fn invalid_request_error() -> DocumentExtractionError {
    DocumentExtractionError::new(
        "File",
        ExtractionErrorKind::Unsupported,
        "Choose a TXT, PDF, or DOCX file. Paste the text or choose a replacement file."
            .to_string(),
    )
}

pub fn too_large_error(extension: &str) -> DocumentExtractionError {
    let label = file_type_label(extension);
    DocumentExtractionError::new(
        &label,
        ExtractionErrorKind::TooLarge,
        format!(
            "The {label} file is larger than 10 MB. Paste the text or choose a replacement file."
        ),
    )
}

pub fn internal_extraction_error(extension: &str) -> DocumentExtractionError {
    let label = file_type_label(extension);
    DocumentExtractionError::new(
        &label,
        ExtractionErrorKind::Corrupt,
        format!(
            "The {label} file could not be processed. Paste the text or choose a replacement file."
        ),
    )
}

fn file_type_label(extension: &str) -> String {
    match extension.to_ascii_lowercase().as_str() {
        "txt" => "TXT".to_string(),
        "pdf" => "PDF".to_string(),
        "docx" => "DOCX".to_string(),
        other if !other.is_empty() => other.to_ascii_uppercase(),
        _ => "File".to_string(),
    }
}

fn file_kind(extension: &str) -> Option<DocumentFileKind> {
    match extension.to_ascii_lowercase().as_str() {
        "txt" => Some(DocumentFileKind::Txt),
        "pdf" => Some(DocumentFileKind::Pdf),
        "docx" => Some(DocumentFileKind::Docx),
        _ => None,
    }
}

struct ExtractedRaw {
    text: String,
    page_count: Option<u32>,
}

pub fn extract_document(
    extension: &str,
    bytes: Vec<u8>,
) -> Result<DocumentExtraction, DocumentExtractionError> {
    let file_type = file_type_label(extension);
    if bytes.len() > MAX_FILE_BYTES {
        return Err(too_large_error(extension));
    }
    let kind = match file_kind(extension) {
        Some(kind) => kind,
        None => {
            return Err(DocumentExtractionError::new(
                &file_type,
                ExtractionErrorKind::Unsupported,
                format!(
                    "{file_type} files are not supported. Choose a TXT, PDF, or DOCX file."
                ),
            ))
        }
    };
    if bytes.is_empty() {
        return Err(DocumentExtractionError::new(
            &file_type,
            ExtractionErrorKind::Empty,
            format!("The {file_type} file is empty. Paste the text or choose a replacement file."),
        ));
    }

    let (sender, receiver) = std::sync::mpsc::channel();
    let worker_label = file_type.clone();
    std::thread::spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| extract_kind(kind, &bytes)))
            .unwrap_or_else(|_| {
                Err(DocumentExtractionError::new(
                    &worker_label,
                    ExtractionErrorKind::Corrupt,
                    format!(
                        "The {worker_label} file could not be processed. Paste the text or choose a replacement file."
                    ),
                ))
            });
        let _ = sender.send(outcome);
        // `bytes` is dropped when this worker exits; original file bytes are not retained.
    });

    match receiver.recv_timeout(EXTRACTION_TIME_LIMIT + Duration::from_millis(250)) {
        Ok(outcome) => outcome,
        Err(_) => Err(DocumentExtractionError::new(
            &file_type,
            ExtractionErrorKind::Timeout,
            format!(
                "The {file_type} file took too long to process. Paste the text or choose a replacement file."
            ),
        )),
    }
}

fn extract_kind(
    kind: DocumentFileKind,
    bytes: &[u8],
) -> Result<DocumentExtraction, DocumentExtractionError> {
    let deadline = Instant::now() + EXTRACTION_TIME_LIMIT;
    let raw = match kind {
        DocumentFileKind::Txt => extract_txt(bytes, deadline)?,
        DocumentFileKind::Pdf => extract_pdf(bytes, deadline)?,
        DocumentFileKind::Docx => extract_docx(bytes, deadline)?,
    };
    finish_extraction(kind, raw)
}

fn finish_extraction(
    kind: DocumentFileKind,
    raw: ExtractedRaw,
) -> Result<DocumentExtraction, DocumentExtractionError> {
    let file_type = match kind {
        DocumentFileKind::Txt => "TXT",
        DocumentFileKind::Pdf => "PDF",
        DocumentFileKind::Docx => "DOCX",
    };
    let text = clean_text(&raw.text);
    if text.len() > MAX_REVIEWED_TEXT_BYTES {
        return Err(DocumentExtractionError::new(
            file_type,
            ExtractionErrorKind::TooLarge,
            format!(
                "The extracted {file_type} text is larger than 1 MB. Paste a shorter copy or choose a replacement file."
            ),
        ));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        let (error_kind, message) = if kind == DocumentFileKind::Pdf {
            (
                ExtractionErrorKind::Scanned,
                "The PDF appears to be scanned or contains no extractable text. Paste the text or choose a replacement file.",
            )
        } else {
            (
                ExtractionErrorKind::Empty,
                match kind {
                    DocumentFileKind::Docx => {
                        "The DOCX file contains no extractable text (it may contain only images or embedded objects). Paste the text or choose a replacement file."
                    }
                    _ => {
                        "The TXT file contains no text. Paste the text or choose a replacement file."
                    }
                },
            )
        };
        return Err(DocumentExtractionError::new(file_type, error_kind, message.to_string()));
    }

    let mut non_whitespace = 0usize;
    let mut replacement = 0usize;
    let mut alphanumeric = 0usize;
    for character in trimmed.chars().filter(|character| !character.is_whitespace()) {
        non_whitespace += 1;
        if character == '\u{FFFD}' {
            replacement += 1;
        }
        if character.is_alphanumeric() {
            alphanumeric += 1;
        }
    }
    let poor = replacement.saturating_mul(10) > non_whitespace
        || (non_whitespace > 30 && alphanumeric.saturating_mul(100) < non_whitespace * 30);
    if poor {
        return Err(DocumentExtractionError::new(
            file_type,
            ExtractionErrorKind::PoorlyExtracted,
            format!(
                "The {file_type} text could not be cleanly extracted. Paste the text or choose a replacement file."
            ),
        ));
    }
    if kind == DocumentFileKind::Pdf
        && raw.page_count.unwrap_or(1) > 0
        && non_whitespace < raw.page_count.unwrap_or(1) as usize * 10
    {
        return Err(DocumentExtractionError::new(
            file_type,
            ExtractionErrorKind::Scanned,
            "The PDF appears to be scanned or contains almost no extractable text. Paste the text or choose a replacement file."
                .to_string(),
        ));
    }

    Ok(DocumentExtraction {
        file_type: file_type.to_string(),
        page_count: raw.page_count,
        text: text.trim().to_string(),
    })
}

fn clean_text(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\n');
            }
            '\u{000C}' => normalized.push('\n'),
            '\n' | '\t' => normalized.push(character),
            other if other.is_control() => normalized.push(' '),
            other => normalized.push(other),
        }
    }
    let trimmed_lines = normalized
        .split('\n')
        .map(|line| line.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    trimmed_lines.trim().to_string()
}

fn extract_txt(
    bytes: &[u8],
    deadline: Instant,
) -> Result<ExtractedRaw, DocumentExtractionError> {
    if Instant::now() >= deadline {
        return Err(DocumentExtractionError::new(
            "TXT",
            ExtractionErrorKind::Timeout,
            "The TXT file took too long to process. Paste the text or choose a replacement file."
                .to_string(),
        ));
    }
    let text = decode_text(bytes).map_err(|_| {
        DocumentExtractionError::new(
            "TXT",
            ExtractionErrorKind::Corrupt,
            "The TXT file is not valid UTF-8 or UTF-16 text. Paste the text or choose a replacement file."
                .to_string(),
        )
    })?;
    Ok(ExtractedRaw {
        text,
        page_count: None,
    })
}

fn decode_text(bytes: &[u8]) -> Result<String, ()> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if rest.contains(&0) {
        return Err(());
    }
    String::from_utf8(rest.to_vec()).map_err(|_| ())
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, ()> {
    if bytes.len() % 2 != 0 {
        return Err(());
    }
    let units = bytes.chunks_exact(2).map(|pair| {
        if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    char::decode_utf16(units).collect::<Result<String, _>>().map_err(|_| ())
}

fn pdf_failure(
    kind: ExtractionErrorKind,
    message: &str,
) -> DocumentExtractionError {
    DocumentExtractionError::new("PDF", kind, message.to_string())
}

fn extract_pdf(
    bytes: &[u8],
    deadline: Instant,
) -> Result<ExtractedRaw, DocumentExtractionError> {
    let header_end = bytes.len().min(1024);
    if !bytes[..header_end].windows(5).any(|window| window == b"%PDF-") {
        return Err(pdf_failure(
            ExtractionErrorKind::Corrupt,
            "The PDF file is corrupt or not a valid PDF. Paste the text or choose a replacement file.",
        ));
    }
    if Instant::now() >= deadline {
        return Err(pdf_failure(
            ExtractionErrorKind::Timeout,
            "The PDF file took too long to process. Paste the text or choose a replacement file.",
        ));
    }

    let document = match catch_unwind(AssertUnwindSafe(|| Document::load_mem(bytes))) {
        Ok(Ok(document)) => document,
        Ok(Err(_)) | Err(_) => {
            return Err(pdf_failure(
                ExtractionErrorKind::Corrupt,
                "The PDF file is corrupt or could not be read. Paste the text or choose a replacement file.",
            ))
        }
    };
    if document.is_encrypted() {
        return Err(pdf_failure(
            ExtractionErrorKind::Encrypted,
            "The PDF file is encrypted. Paste the text or choose an unprotected replacement file.",
        ));
    }
    let pages = document.get_pages();
    if pages.is_empty() {
        return Err(pdf_failure(
            ExtractionErrorKind::Corrupt,
            "The PDF file has no readable pages. Paste the text or choose a replacement file.",
        ));
    }
    if pages.len() > MAX_PDF_PAGES {
        return Err(pdf_failure(
            ExtractionErrorKind::TooManyPages,
            &format!(
                "The PDF has {} pages; the limit is {MAX_PDF_PAGES}. Paste the text or choose a replacement file.",
                pages.len()
            ),
        ));
    }

    let mut collector = BoundedPdfText::new(deadline, MAX_REVIEWED_TEXT_BYTES);
    for page_number in pages.keys().copied().collect::<Vec<_>>() {
        if Instant::now() >= deadline {
            return Err(pdf_failure(
                ExtractionErrorKind::Timeout,
                "The PDF file took too long to process. Paste the text or choose a replacement file.",
            ));
        }
        let page_result = catch_unwind(AssertUnwindSafe(|| {
            pdf_extract::output_doc_page(&document, &mut collector, page_number)
        }));
        match page_result {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                if let Some(failure) = collector.failure.take() {
                    return Err(failure);
                }
                return Err(pdf_failure(
                    ExtractionErrorKind::Corrupt,
                    "The PDF text could not be extracted. Paste the text or choose a replacement file.",
                ));
            }
            Err(_) => {
                return Err(pdf_failure(
                    ExtractionErrorKind::Corrupt,
                    "The PDF text could not be extracted. Paste the text or choose a replacement file.",
                ))
            }
        }
        if let Some(failure) = collector.failure.take() {
            return Err(failure);
        }
    }

    Ok(ExtractedRaw {
        text: collector.text,
        page_count: Some(pages.len() as u32),
    })
}

struct BoundedPdfText {
    text: String,
    last_end: f64,
    last_y: f64,
    first_char: bool,
    flip_ctm: Transform,
    deadline: Instant,
    limit: usize,
    failure: Option<DocumentExtractionError>,
}

impl BoundedPdfText {
    fn new(deadline: Instant, limit: usize) -> Self {
        Self {
            text: String::new(),
            last_end: 100_000.0,
            last_y: 0.0,
            first_char: false,
            flip_ctm: Transform::identity(),
            deadline,
            limit,
            failure: None,
        }
    }

    fn check_deadline(&mut self) -> Result<(), OutputError> {
        if Instant::now() >= self.deadline {
            self.failure = Some(pdf_failure(
                ExtractionErrorKind::Timeout,
                "The PDF file took too long to process. Paste the text or choose a replacement file.",
            ));
            return Err(OutputError::IoError(io::Error::new(
                ErrorKind::TimedOut,
                "pdf extraction timed out",
            )));
        }
        Ok(())
    }

    fn push(&mut self, value: &str) -> Result<(), OutputError> {
        if self.text.len().saturating_add(value.len()) > self.limit {
            self.failure = Some(pdf_failure(
                ExtractionErrorKind::TooLarge,
                "The extracted PDF text is larger than 1 MB. Paste a shorter copy or choose a replacement file.",
            ));
            return Err(OutputError::IoError(io::Error::new(
                ErrorKind::Other,
                "pdf extraction limit reached",
            )));
        }
        self.text.push_str(value);
        Ok(())
    }
}

impl OutputDev for BoundedPdfText {
    fn begin_page(
        &mut self,
        _page_num: u32,
        media_box: &MediaBox,
        _art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), OutputError> {
        self.check_deadline()?;
        self.flip_ctm = Transform::row_major(1.0, 0.0, 0.0, -1.0, 0.0, media_box.ury - media_box.lly);
        self.first_char = false;
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push("\n")?;
        }
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), OutputError> {
        self.check_deadline()?;
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push("\n")?;
        }
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        _spacing: f64,
        font_size: f64,
        char: &str,
    ) -> Result<(), OutputError> {
        self.check_deadline()?;
        if char.is_empty() {
            return Ok(());
        }
        let position = trm.post_transform(&self.flip_ctm);
        let vector_x = (trm.m11 + trm.m21) * font_size;
        let vector_y = (trm.m12 + trm.m22) * font_size;
        let transformed_font_size = (vector_x * vector_y).abs().sqrt();
        let transformed_font_size = if transformed_font_size.is_finite() && transformed_font_size > 0.0 {
            transformed_font_size
        } else {
            1.0
        };
        let x = position.m31;
        let y = position.m32;
        if self.first_char {
            if (y - self.last_y).abs() > transformed_font_size * 1.5 {
                self.push("\n")?;
            }
            if x < self.last_end && (y - self.last_y).abs() > transformed_font_size * 0.5 {
                self.push("\n")?;
            }
            if x > self.last_end + transformed_font_size * 0.1 {
                self.push(" ")?;
            }
        }
        self.push(char)?;
        self.first_char = false;
        self.last_y = y;
        self.last_end = x + width * transformed_font_size;
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), OutputError> {
        self.first_char = true;
        Ok(())
    }

    fn end_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
}

fn docx_failure(
    kind: ExtractionErrorKind,
    message: &str,
) -> DocumentExtractionError {
    DocumentExtractionError::new("DOCX", kind, message.to_string())
}

fn extract_docx(
    bytes: &[u8],
    deadline: Instant,
) -> Result<ExtractedRaw, DocumentExtractionError> {
    if !bytes.starts_with(b"PK") {
        return Err(docx_failure(
            ExtractionErrorKind::Corrupt,
            "The DOCX file is corrupt or not a valid DOCX archive. Paste the text or choose a replacement file.",
        ));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| {
        docx_failure(
            ExtractionErrorKind::Corrupt,
            "The DOCX file is corrupt or not a valid DOCX archive. Paste the text or choose a replacement file.",
        )
    })?;
    if archive.len() > MAX_DOCX_ENTRIES {
        return Err(docx_failure(
            ExtractionErrorKind::TooLarge,
            "The DOCX archive contains too many entries. Paste the text or choose a replacement file.",
        ));
    }

    let mut total_expanded: u64 = 0;
    let mut document_index: Option<usize> = None;
    for index in 0..archive.len() {
        let entry = archive.by_index_data(index).map_err(|_| {
            docx_failure(
                ExtractionErrorKind::Corrupt,
                "The DOCX file is corrupt or not a valid DOCX archive. Paste the text or choose a replacement file.",
            )
        })?;
        if entry.encrypted() {
            return Err(docx_failure(
                ExtractionErrorKind::Encrypted,
                "The DOCX file is encrypted. Paste the text or choose an unprotected replacement file.",
            ));
        }
        total_expanded = total_expanded.saturating_add(entry.size());
        if total_expanded > MAX_DOCX_TOTAL_EXPANDED {
            return Err(docx_failure(
                ExtractionErrorKind::TooLarge,
                "The DOCX archive expands beyond the 32 MB limit. Paste the text or choose a replacement file.",
            ));
        }
        let name = entry.name().map(|name| name.into_owned()).unwrap_or_default();
        if name == "word/document.xml" {
            document_index = Some(index);
        }
    }
    let document_index = document_index.ok_or_else(|| {
        docx_failure(
            ExtractionErrorKind::Corrupt,
            "The DOCX file does not contain word/document.xml. Paste the text or choose a replacement file.",
        )
    })?;

    let mut file = archive.by_index(document_index).map_err(|_| {
        docx_failure(
            ExtractionErrorKind::Corrupt,
            "The DOCX document could not be read. Paste the text or choose a replacement file.",
        )
    })?;
    if file.encrypted() {
        return Err(docx_failure(
            ExtractionErrorKind::Encrypted,
            "The DOCX file is encrypted. Paste the text or choose an unprotected replacement file.",
        ));
    }
    if file.size() > MAX_DOCX_DOCUMENT_XML as u64 {
        return Err(docx_failure(
            ExtractionErrorKind::TooLarge,
            "The DOCX document XML is larger than the 16 MB limit. Paste the text or choose a replacement file.",
        ));
    }
    let mut xml = Vec::with_capacity(file.size().min(MAX_DOCX_DOCUMENT_XML as u64) as usize);
    let mut buffer = [0u8; 8192];
    loop {
        if Instant::now() >= deadline {
            return Err(docx_failure(
                ExtractionErrorKind::Timeout,
                "The DOCX file took too long to process. Paste the text or choose a replacement file.",
            ));
        }
        let read = file.read(&mut buffer).map_err(|_| {
            docx_failure(
                ExtractionErrorKind::Corrupt,
                "The DOCX document could not be read. Paste the text or choose a replacement file.",
            )
        })?;
        if read == 0 {
            break;
        }
        if xml.len().saturating_add(read) > MAX_DOCX_DOCUMENT_XML {
            return Err(docx_failure(
                ExtractionErrorKind::TooLarge,
                "The DOCX document XML expands beyond the 16 MB limit. Paste the text or choose a replacement file.",
            ));
        }
        xml.extend_from_slice(&buffer[..read]);
    }
    drop(file);
    drop(archive);

    let text = extract_docx_xml(&xml, deadline)?;
    // XML bytes are dropped before returning extracted text.
    drop(xml);
    Ok(ExtractedRaw {
        text,
        page_count: None,
    })
}

fn is_wml_name(name: &quick_xml::name::QName<'_>) -> bool {
    matches!(name.prefix().map(|prefix| prefix.into_inner()), None | Some("w"))
}

fn push_xml_text(
    output: &mut String,
    value: &str,
) -> Result<(), DocumentExtractionError> {
    if output.len().saturating_add(value.len()) > MAX_REVIEWED_TEXT_BYTES {
        return Err(docx_failure(
            ExtractionErrorKind::TooLarge,
            "The extracted DOCX text is larger than 1 MB. Paste a shorter copy or choose a replacement file.",
        ));
    }
    output.push_str(value);
    Ok(())
}

fn extract_docx_xml(
    xml: &[u8],
    deadline: Instant,
) -> Result<String, DocumentExtractionError> {
    let xml_text = std::str::from_utf8(xml).map_err(|_| {
        docx_failure(
            ExtractionErrorKind::Corrupt,
            "The DOCX document XML is not valid UTF-8. Paste the text or choose a replacement file.",
        )
    })?;
    let mut reader = Reader::from_str(xml_text);
    let mut output = String::new();
    let mut in_text_depth: u32 = 0;
    let mut event_count: u64 = 0;
    loop {
        event_count = event_count.wrapping_add(1);
        if event_count % 256 == 0 && Instant::now() >= deadline {
            return Err(docx_failure(
                ExtractionErrorKind::Timeout,
                "The DOCX file took too long to process. Paste the text or choose a replacement file.",
            ));
        }
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) => {
                if is_wml_name(&start.name()) {
                    match start.name().local_name().into_inner() {
                        "t" => in_text_depth = in_text_depth.saturating_add(1),
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(empty)) => {
                if is_wml_name(&empty.name()) {
                    match empty.name().local_name().into_inner() {
                        "p" => push_xml_text(&mut output, "\n")?,
                        "tab" => push_xml_text(&mut output, "\t")?,
                        "br" | "cr" => push_xml_text(&mut output, "\n")?,
                        _ => {}
                    }
                }
            }
            Ok(Event::End(end)) => {
                if is_wml_name(&end.name()) {
                    match end.name().local_name().into_inner() {
                        "t" => in_text_depth = in_text_depth.saturating_sub(1),
                        "p" => push_xml_text(&mut output, "\n")?,
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(text)) => {
                if in_text_depth > 0 {
                    let content = text.xml10_content();
                    push_xml_text(&mut output, content.as_ref())?;
                }
            }
            Ok(Event::CData(data)) => {
                if in_text_depth > 0 {
                    let content = data.xml10_content();
                    push_xml_text(&mut output, content.as_ref())?;
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if in_text_depth > 0 {
                    if let Ok(Some(character)) = reference.resolve_char_ref() {
                        let mut encoded = [0u8; 4];
                        let value = character.encode_utf8(&mut encoded);
                        push_xml_text(&mut output, value)?;
                    } else if let Some(entity) =
                        quick_xml::escape::resolve_predefined_entity(reference.as_ref())
                    {
                        push_xml_text(&mut output, entity)?;
                    }
                }
            }
            Ok(_) => {}
            Err(_) => {
                return Err(docx_failure(
                    ExtractionErrorKind::Corrupt,
                    "The DOCX document XML is corrupt. Paste the text or choose a replacement file.",
                ))
            }
        }
    }
    Ok(output)
}

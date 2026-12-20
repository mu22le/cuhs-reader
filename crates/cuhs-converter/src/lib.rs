#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use cuhs_format::{
    CuhsHeader, NodeRecord, NodeType, TocEntry, CUHS_MAGIC, CUHS_VERSION, HEADER_SIZE, NODE_SIZE,
    NO_INDEX, TOC_ENTRY_SIZE,
};

const END_88A_MARKER: &str = "** END OF 88A FORMAT **";

/// Node flag bit indicating a `link` hunk whose target was resolved in-place.
pub const NODE_FLAG_RESOLVED_LINK: u8 = 1 << 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UhsFormat {
    Legacy88a,
    Modern9x,
}

impl fmt::Display for UhsFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UhsFormat::Legacy88a => write!(f, "UHS 88a"),
            UhsFormat::Modern9x => write!(f, "UHS 91a/95a/96a"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionPhase {
    Decrypting,
    IndexingToc,
    WritingCuhs,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversionProgress {
    pub phase: ConversionPhase,
    pub processed_units: usize,
    pub total_units: usize,
    pub percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionError {
    /// Input byte slice was empty (0 bytes).
    EmptyInput,
    /// Modern UHS 9x file contained the 88A end marker but no valid root hunk followed.
    MissingRootSubject,
    /// Root hunk header line was missing or did not start with `<line_count> <type>`.
    InvalidRootHeader { line: usize, content: String },
    /// Flattened node table exceeded the 32-bit index limit.
    TooManyNodes { count: usize },
    /// A node had more direct children than fit in a `u16` count.
    TooManyChildren { line: usize, count: usize },
    /// Legacy 88a file produced no sections or hints.
    EmptyGuide,
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConversionError::EmptyInput => write!(f, "Input .uhs file is empty"),
            ConversionError::MissingRootSubject => {
                write!(
                    f,
                    "No valid root hunk found after '{END_88A_MARKER}' marker"
                )
            }
            ConversionError::InvalidRootHeader { line, content } => {
                write!(f, "Invalid root hunk header at line {line}: '{content}'")
            }
            ConversionError::TooManyNodes { count } => {
                write!(f, "Guide has too many nodes ({count}) for .cuhs format")
            }
            ConversionError::TooManyChildren { line, count } => {
                write!(
                    f,
                    "Node at line {line} has too many children ({count}) for u16 count"
                )
            }
            ConversionError::EmptyGuide => {
                write!(f, "Guide contained no convertible sections or hints")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionWarning {
    TruncatedHunk {
        line: usize,
        hunk_type: String,
        expected_end: usize,
        actual_end: usize,
    },
    InvalidHunkHeader {
        line: usize,
        content: String,
    },
    UnsupportedHunk {
        line: usize,
        hunk_type: String,
    },
    InvalidTextPointer {
        line: usize,
        label: String,
        pointer: String,
    },
    OutOfBoundsTextBlob {
        line: usize,
        label: String,
        offset: usize,
        length: usize,
        file_len: usize,
    },
    MissingEncryptionKey {
        line: usize,
        label: String,
    },
    DanglingSeparator {
        line: usize,
        label: String,
    },
    InvalidLinkTarget {
        line: usize,
        label: String,
        target: String,
    },
    UnresolvedLink {
        line: usize,
        label: String,
        target_line: usize,
    },
    NonPrintableHint {
        line: usize,
        label: String,
    },
    TruncatedLabel {
        line: usize,
        hunk_type: String,
    },
}

impl fmt::Display for ConversionWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConversionWarning::TruncatedHunk {
                line,
                hunk_type,
                expected_end,
                actual_end,
            } => write!(
                f,
                "Line {line}: '{hunk_type}' hunk truncated (expected end line {expected_end}, file ends at {actual_end})"
            ),
            ConversionWarning::InvalidHunkHeader { line, content } => {
                write!(f, "Line {line}: skipped invalid hunk header '{content}'")
            }
            ConversionWarning::UnsupportedHunk { line, hunk_type } => {
                write!(f, "Line {line}: skipped unsupported '{hunk_type}' hunk")
            }
            ConversionWarning::InvalidTextPointer {
                line,
                label,
                pointer,
            } => write!(
                f,
                "Line {line}: text hunk '{label}' has invalid binary pointer '{pointer}', reading inline"
            ),
            ConversionWarning::OutOfBoundsTextBlob {
                line,
                label,
                offset,
                length,
                file_len,
            } => write!(
                f,
                "Line {line}: text hunk '{label}' blob [{offset}..+{length}] exceeds file size ({file_len})"
            ),
            ConversionWarning::MissingEncryptionKey { line, label } => {
                write!(
                    f,
                    "Line {line}: decrypted '{label}' without a derived UHS 95a key"
                )
            }
            ConversionWarning::DanglingSeparator { line, label } => {
                write!(
                    f,
                    "Line {line}: trailing '=' separator with no child hunk inside '{label}'"
                )
            }
            ConversionWarning::InvalidLinkTarget {
                line,
                label,
                target,
            } => write!(
                f,
                "Line {line}: link '{label}' has non-numeric target '{target}'"
            ),
            ConversionWarning::UnresolvedLink {
                line,
                label,
                target_line,
            } => write!(
                f,
                "Line {line}: link '{label}' target line {target_line} did not match any parsed node"
            ),
            ConversionWarning::NonPrintableHint { line, label } => {
                write!(
                    f,
                    "Line {line}: hint/text '{label}' contains unexpected control or non-ASCII bytes"
                )
            }
            ConversionWarning::TruncatedLabel { line, hunk_type } => {
                write!(
                    f,
                    "Line {line}: '{hunk_type}' hunk is missing its label line"
                )
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConversionReport {
    pub format: UhsFormat,
    pub toc_count: usize,
    pub node_count: usize,
    pub hints_count: usize,
    pub text_hunks_count: usize,
    pub links_resolved: usize,
    pub links_unresolved: usize,
    pub unsupported_count: usize,
    pub output_bytes: usize,
    pub warnings: Vec<ConversionWarning>,
    pub error: Option<ConversionError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSpan {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone)]
struct ParsedNode {
    node_type: NodeType,
    source_line: usize, // 1-based line relative to post-marker slice (0 for synthetic nodes)
    link_target_line: Option<usize>,
    label_offset: u32,
    payload_offset: u32,
    children: Vec<ParsedNode>,
}

#[derive(Default)]
struct ParseCounters {
    hints_count: usize,
    text_hunks_count: usize,
    unsupported_count: usize,
    links_resolved: usize,
    links_unresolved: usize,
}

/// Legacy UHS88a per-character arithmetic substitution cipher (Stefan Wolff spec).
pub fn decrypt_88a(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input {
        let dec = if b < 32 {
            b
        } else if b < 80 {
            (2u16 * b as u16).saturating_sub(32) as u8
        } else {
            (2u16 * b as u16).saturating_sub(127) as u8
        };
        out.push(dec as char);
    }
    out
}

/// Derives the UHS95a key from the root subject label and constant `"key"`.
pub fn derive_95a_key(main_label: &[u8]) -> Vec<u8> {
    const K: [u8; 3] = *b"key";
    let mut key = Vec::with_capacity(main_label.len());
    for (i, &b) in main_label.iter().enumerate() {
        let mut val = (b as i32) + ((K[i % 3] ^ ((i as u8).wrapping_add(40))) as i32);
        while val > 127 {
            val -= 96;
        }
        key.push(val.max(0) as u8);
    }
    key
}

/// Decrypts UHS95a `nesthint` (Variant 1) or `text` (Variant 2) lines.
pub fn decrypt_95a(input: &[u8], key: &[u8], variant2_text: bool) -> String {
    if key.is_empty() {
        return String::from_utf8_lossy(input).into_owned();
    }
    let mut out = String::with_capacity(input.len());
    for (i, &b) in input.iter().enumerate() {
        if b < 32 {
            out.push(b as char);
            continue;
        }
        let code_offset = i % key.len();
        let xor_term = if variant2_text {
            (code_offset as i32) + 40
        } else {
            (i as i32) + 40
        };
        let mut val = (b as i32) - ((key[code_offset] as i32) ^ xor_term);
        while val < 32 {
            val += 96;
        }
        out.push((val as u8) as char);
    }
    out
}

fn push_pool_str(pool: &mut Vec<u8>, s: &str) -> (u32, u16) {
    let offset = pool.len() as u32;
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    pool.extend_from_slice(&len.to_le_bytes());
    pool.extend_from_slice(&bytes[..len as usize]);
    (offset, len)
}

fn push_pool_bytes(pool: &mut Vec<u8>, bytes: &[u8]) -> (u32, u16) {
    let offset = pool.len() as u32;
    let len = bytes.len().min(u16::MAX as usize) as u16;
    pool.extend_from_slice(&len.to_le_bytes());
    pool.extend_from_slice(&bytes[..len as usize]);
    (offset, len)
}

fn start_pool_payload(pool: &mut Vec<u8>) -> u32 {
    let offset = pool.len() as u32;
    pool.extend_from_slice(&[0u8, 0u8]); // placeholder for u16 count
    offset
}

fn finish_pool_payload(pool: &mut Vec<u8>, payload_offset: u32, count: u16) {
    let off = payload_offset as usize;
    let bytes = count.to_le_bytes();
    if off + 1 < pool.len() {
        pool[off] = bytes[0];
        pool[off + 1] = bytes[1];
    }
}

fn append_line_to_pool(pool: &mut Vec<u8>, line: &str) {
    let b = line.as_bytes();
    let len = b.len().min(u16::MAX as usize) as u16;
    pool.extend_from_slice(&len.to_le_bytes());
    pool.extend_from_slice(&b[..len as usize]);
}

fn has_excessive_non_printable(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let bad = bytes
        .iter()
        .filter(|&&b| !((32..=126).contains(&b) || matches!(b, b'\t' | b'\n' | b'\r')))
        .count();
    bad * 10 > bytes.len()
}

fn decrypt_95a_bytes(input: &[u8], key: &[u8], variant2_text: bool, out: &mut Vec<u8>) {
    if key.is_empty() {
        out.extend_from_slice(input);
        return;
    }
    for (i, &b) in input.iter().enumerate() {
        if b < 32 {
            out.push(b);
            continue;
        }
        let code_offset = i % key.len();
        let xor_term = if variant2_text {
            (code_offset as i32) + 40
        } else {
            (i as i32) + 40
        };
        let mut val = (b as i32) - ((key[code_offset] as i32) ^ xor_term);
        while val < 32 {
            val += 96;
        }
        out.push(val as u8);
    }
}

fn decrypt_88a_bytes(input: &[u8], out: &mut Vec<u8>) {
    for &b in input {
        let dec = if b < 32 {
            b
        } else if b < 80 {
            (2u16 * b as u16).saturating_sub(32) as u8
        } else {
            (2u16 * b as u16).saturating_sub(127) as u8
        };
        out.push(dec);
    }
}

fn append_decrypted_95a_line(
    pool: &mut Vec<u8>,
    input: &[u8],
    key: &[u8],
    variant2_text: bool,
) -> bool {
    if key.is_empty() {
        append_line_to_pool(pool, core::str::from_utf8(input).unwrap_or(""));
        return has_excessive_non_printable(input);
    }
    let len_pos = pool.len();
    pool.extend_from_slice(&[0u8, 0u8]); // placeholder for len
    let mut written = 0usize;
    let mut bad = 0usize;
    for (i, &b) in input.iter().enumerate() {
        let dec = if b < 32 {
            b
        } else {
            let code_offset = i % key.len();
            let xor_term = if variant2_text {
                (code_offset as i32) + 40
            } else {
                (i as i32) + 40
            };
            let mut val = (b as i32) - ((key[code_offset] as i32) ^ xor_term);
            while val < 32 {
                val += 96;
            }
            val as u8
        };
        if !((32..=126).contains(&dec) || matches!(dec, b'\t' | b'\n' | b'\r')) {
            bad += 1;
        }
        pool.push(dec);
        written += 1;
        if written >= u16::MAX as usize {
            break;
        }
    }
    let len_bytes = (written as u16).to_le_bytes();
    pool[len_pos] = len_bytes[0];
    pool[len_pos + 1] = len_bytes[1];
    written > 0 && bad * 10 > written
}

fn lossy_preview(slice: &[u8], max_len: usize) -> String {
    let s = String::from_utf8_lossy(slice);
    if s.len() <= max_len {
        s.into_owned()
    } else {
        let mut out = String::new();
        for ch in s.chars() {
            if out.len() + ch.len_utf8() > max_len {
                break;
            }
            out.push(ch);
        }
        out
    }
}

/// Cooperative chunked `.uhs` -> `.cuhs` converter state machine with full error & warning reporting.
pub struct ConversionJob {
    raw: Vec<u8>,
    lines: Vec<LineSpan>,
    cursor: usize,
    phase: ConversionPhase,
    key95: Option<Vec<u8>>,
    root: Option<ParsedNode>,
    flat_nodes: Vec<NodeRecord>,
    toc_entries: Vec<TocEntry>,
    string_pool: Vec<u8>,
    output: Vec<u8>,
    is_modern: bool,
    warnings: Vec<ConversionWarning>,
    error: Option<ConversionError>,
    counters: ParseCounters,
}

impl ConversionJob {
    pub fn empty() -> Self {
        Self {
            raw: Vec::new(),
            lines: Vec::new(),
            cursor: 0,
            phase: ConversionPhase::Done,
            key95: None,
            root: None,
            flat_nodes: Vec::new(),
            toc_entries: Vec::new(),
            string_pool: Vec::new(),
            output: Vec::new(),
            is_modern: false,
            warnings: Vec::new(),
            error: None,
            counters: ParseCounters::default(),
        }
    }

    pub fn new(raw_uhs: &[u8]) -> Self {
        Self::from_vec(raw_uhs.to_vec())
    }

    /// Takes ownership of `raw` to avoid duplicating the full `.uhs` buffer on low-RAM devices.
    pub fn from_vec(raw: Vec<u8>) -> Self {
        if raw.is_empty() {
            return Self {
                raw,
                lines: Vec::new(),
                cursor: 0,
                phase: ConversionPhase::Failed,
                key95: None,
                root: None,
                flat_nodes: Vec::new(),
                toc_entries: Vec::new(),
                string_pool: Vec::new(),
                output: Vec::new(),
                is_modern: false,
                warnings: Vec::new(),
                error: Some(ConversionError::EmptyInput),
                counters: ParseCounters::default(),
            };
        }

        // UHS 91a/95a/96a files terminate the text portion with 0x1A (Ctrl-Z) before binary data.
        let text_end = raw.iter().position(|&b| b == 0x1A).unwrap_or(raw.len());
        let text_slice = &raw[..text_end];

        let line_count = text_slice.iter().filter(|&&b| b == b'\n').count() + 1;
        let mut lines = Vec::with_capacity(line_count);
        let mut start = 0usize;
        for (i, &b) in text_slice.iter().enumerate() {
            if b == b'\n' {
                let mut end = i;
                if end > start && text_slice[end - 1] == b'\r' {
                    end -= 1;
                }
                lines.push(LineSpan {
                    start: start as u32,
                    end: end as u32,
                });
                start = i + 1;
            }
        }
        if start < text_slice.len() {
            let mut end = text_slice.len();
            if end > start && text_slice[end - 1] == b'\r' {
                end -= 1;
            }
            lines.push(LineSpan {
                start: start as u32,
                end: end as u32,
            });
        }

        // Check for "** END OF 88A FORMAT **" marker to distinguish UHS88a vs UHS95a+
        let marker_idx = lines.iter().position(|span| {
            let slice = trim_nulls(&raw[span.start as usize..span.end as usize]);
            slice == END_88A_MARKER.as_bytes()
        });

        let is_modern = match marker_idx {
            Some(idx) if idx + 1 < lines.len() => {
                lines.drain(0..=idx);
                true
            }
            _ => false,
        };

        Self {
            raw,
            lines,
            cursor: 0,
            phase: ConversionPhase::Decrypting,
            key95: None,
            root: None,
            flat_nodes: Vec::new(),
            toc_entries: Vec::new(),
            string_pool: Vec::new(),
            output: Vec::new(),
            is_modern,
            warnings: Vec::new(),
            error: None,
            counters: ParseCounters::default(),
        }
    }

    /// Advances conversion by up to `budget_lines` and returns live progress.
    pub fn step(&mut self, budget_lines: usize) -> ConversionProgress {
        match self.phase {
            ConversionPhase::Decrypting => {
                if self.is_modern {
                    let end = (self.cursor + budget_lines).min(self.lines.len());
                    if self.root.is_none() {
                        let (parsed, next_idx, key) = parse_modern_hunks(
                            &self.raw,
                            &self.lines,
                            self.cursor,
                            end,
                            &mut self.string_pool,
                            self.key95.as_deref(),
                            &mut self.warnings,
                            &mut self.counters,
                        );
                        if self.key95.is_none() {
                            self.key95 = key;
                        }
                        self.cursor = next_idx;
                        if self.cursor >= self.lines.len() || parsed.is_some() {
                            if let Some(root) = parsed {
                                self.root = Some(root);
                                self.cursor = self.lines.len();
                                self.phase = ConversionPhase::IndexingToc;
                            } else {
                                let preview = self
                                    .lines
                                    .first()
                                    .map(|sp| {
                                        lossy_preview(
                                            trim_nulls(&self.raw[sp.start as usize..sp.end as usize]),
                                            48,
                                        )
                                    })
                                    .unwrap_or_default();
                                self.error = Some(if preview.is_empty() {
                                    ConversionError::MissingRootSubject
                                } else {
                                    ConversionError::InvalidRootHeader {
                                        line: 1,
                                        content: preview,
                                    }
                                });
                                self.phase = ConversionPhase::Failed;
                            }
                        }
                    }
                } else {
                    match parse_legacy_88a(
                        &self.raw,
                        &self.lines,
                        &mut self.string_pool,
                        &mut self.warnings,
                        &mut self.counters,
                    ) {
                        Ok(root) => {
                            self.root = Some(root);
                            self.cursor = self.lines.len();
                            self.phase = ConversionPhase::IndexingToc;
                        }
                        Err(err) => {
                            self.error = Some(err);
                            self.phase = ConversionPhase::Failed;
                        }
                    }
                }
            }
            ConversionPhase::IndexingToc => {
                if let Some(root) = self.root.take() {
                    if let Err(err) = flatten_tree_and_toc(
                        &root,
                        &mut self.flat_nodes,
                        &mut self.toc_entries,
                        &self.string_pool,
                        &mut self.warnings,
                        &mut self.counters,
                    ) {
                        self.error = Some(err);
                        self.phase = ConversionPhase::Failed;
                        return self.progress();
                    }
                }
                self.phase = ConversionPhase::WritingCuhs;
            }
            ConversionPhase::WritingCuhs => {
                self.output =
                    serialize_cuhs(&self.toc_entries, &self.flat_nodes, &self.string_pool);
                self.phase = ConversionPhase::Done;
            }
            ConversionPhase::Done | ConversionPhase::Failed => {}
        }

        self.progress()
    }

    pub fn progress(&self) -> ConversionProgress {
        let total = self.lines.len().max(1);
        let percent = match self.phase {
            ConversionPhase::Decrypting => ((self.cursor * 45) / total).min(45) as u8,
            ConversionPhase::IndexingToc => 70,
            ConversionPhase::WritingCuhs => 90,
            ConversionPhase::Done => 100,
            ConversionPhase::Failed => 0,
        };
        ConversionProgress {
            phase: self.phase,
            processed_units: self.cursor,
            total_units: total,
            percent,
        }
    }

    pub fn error(&self) -> Option<&ConversionError> {
        self.error.as_ref()
    }

    pub fn warnings(&self) -> &[ConversionWarning] {
        &self.warnings
    }

    pub fn is_failed(&self) -> bool {
        self.phase == ConversionPhase::Failed || self.error.is_some()
    }

    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    pub fn report(&self) -> ConversionReport {
        ConversionReport {
            format: if self.is_modern {
                UhsFormat::Modern9x
            } else {
                UhsFormat::Legacy88a
            },
            toc_count: self.toc_entries.len(),
            node_count: self.flat_nodes.len(),
            hints_count: self.counters.hints_count,
            text_hunks_count: self.counters.text_hunks_count,
            links_resolved: self.counters.links_resolved,
            links_unresolved: self.counters.links_unresolved,
            unsupported_count: self.counters.unsupported_count,
            output_bytes: self.output.len(),
            warnings: self.warnings.clone(),
            error: self.error.clone(),
        }
    }

    pub fn take_output(self) -> Vec<u8> {
        self.output
    }

    pub fn stats(&self) -> (usize, usize) {
        (self.toc_entries.len(), self.flat_nodes.len())
    }
}

fn parse_legacy_88a(
    raw: &[u8],
    lines: &[LineSpan],
    pool: &mut Vec<u8>,
    warnings: &mut Vec<ConversionWarning>,
    counters: &mut ParseCounters,
) -> Result<ParsedNode, ConversionError> {
    let title = lines
        .first()
        .and_then(|span| core::str::from_utf8(&raw[span.start as usize..span.end as usize]).ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("UHS Guide");

    let (root_lbl, _) = push_pool_str(pool, title);
    let mut root = ParsedNode {
        node_type: NodeType::Subject,
        source_line: 0,
        link_target_line: None,
        label_offset: root_lbl,
        payload_offset: NO_INDEX,
        children: Vec::new(),
    };

    let (gen_lbl, _) = push_pool_str(pool, "General Hints");
    let mut current_section = ParsedNode {
        node_type: NodeType::Subject,
        source_line: 0,
        link_target_line: None,
        label_offset: gen_lbl,
        payload_offset: NO_INDEX,
        children: Vec::new(),
    };

    for (line_offset, span) in lines.iter().skip(1).enumerate() {
        let line_no = line_offset + 2;
        let line_slice = &raw[span.start as usize..span.end as usize];
        let text = decrypt_88a(line_slice);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if !current_section.children.is_empty() {
                root.children.push(current_section);
            }
            let label = trimmed.trim_matches(&['[', ']'][..]);
            let (sec_lbl, _) = push_pool_str(pool, label);
            current_section = ParsedNode {
                node_type: NodeType::Subject,
                source_line: line_no,
                link_target_line: None,
                label_offset: sec_lbl,
                payload_offset: NO_INDEX,
                children: Vec::new(),
            };
        } else if let Some((q, a)) = trimmed.split_once("::") {
            let q_trim = q.trim();
            if has_excessive_non_printable(a.as_bytes()) {
                warnings.push(ConversionWarning::NonPrintableHint {
                    line: line_no,
                    label: q_trim.to_string(),
                });
            }
            let (lbl, _) = push_pool_str(pool, q_trim);
            let payload_off = start_pool_payload(pool);
            let mut count = 0u16;
            for hint in a.split('|') {
                append_line_to_pool(pool, hint.trim());
                count = count.saturating_add(1);
            }
            finish_pool_payload(pool, payload_off, count);
            counters.hints_count += 1;

            current_section.children.push(ParsedNode {
                node_type: NodeType::Hint,
                source_line: line_no,
                link_target_line: None,
                label_offset: lbl,
                payload_offset: payload_off,
                children: Vec::new(),
            });
        } else {
            if has_excessive_non_printable(trimmed.as_bytes()) {
                warnings.push(ConversionWarning::NonPrintableHint {
                    line: line_no,
                    label: lossy_preview(trimmed.as_bytes(), 32),
                });
            }
            let (lbl, _) = push_pool_str(pool, trimmed);
            let payload_off = start_pool_payload(pool);
            append_line_to_pool(pool, trimmed);
            finish_pool_payload(pool, payload_off, 1);
            counters.hints_count += 1;

            current_section.children.push(ParsedNode {
                node_type: NodeType::Hint,
                source_line: line_no,
                link_target_line: None,
                label_offset: lbl,
                payload_offset: payload_off,
                children: Vec::new(),
            });
        }
    }
    if !current_section.children.is_empty() {
        root.children.push(current_section);
    }
    if root.children.is_empty() {
        return Err(ConversionError::EmptyGuide);
    }
    Ok(root)
}

#[allow(clippy::too_many_arguments)]
fn parse_modern_hunks(
    raw: &[u8],
    lines: &[LineSpan],
    start: usize,
    _budget_end: usize,
    pool: &mut Vec<u8>,
    existing_key: Option<&[u8]>,
    warnings: &mut Vec<ConversionWarning>,
    counters: &mut ParseCounters,
) -> (Option<ParsedNode>, usize, Option<Vec<u8>>) {
    let mut key: Option<Vec<u8>> = existing_key.map(|k| k.to_vec());
    let (node, next_idx) =
        parse_hunk_recursive(raw, lines, start, pool, &mut key, true, warnings, counters);
    (node, next_idx, key)
}

fn trim_nulls(mut s: &[u8]) -> &[u8] {
    while let Some((&0, rest)) = s.split_first() {
        s = rest;
    }
    while let Some((&0, rest)) = s.split_last() {
        s = rest;
    }
    s
}

fn flush_hint_batch(batches: &mut Vec<Vec<u8>>, current: &mut Vec<u8>) {
    if !current.is_empty() {
        batches.push(core::mem::take(current));
    }
}

fn write_hint_batches_to_pool(pool: &mut Vec<u8>, batches: &[Vec<u8>]) -> u32 {
    if batches.is_empty() {
        return NO_INDEX;
    }
    let payload_offset = start_pool_payload(pool);
    let count = batches.len().min(u16::MAX as usize) as u16;
    for batch in batches.iter().take(count as usize) {
        let len = batch.len().min(u16::MAX as usize) as u16;
        pool.extend_from_slice(&len.to_le_bytes());
        pool.extend_from_slice(&batch[..len as usize]);
    }
    finish_pool_payload(pool, payload_offset, count);
    payload_offset
}

#[allow(clippy::too_many_arguments)]
fn parse_hunk_recursive(
    raw: &[u8],
    lines: &[LineSpan],
    idx: usize,
    pool: &mut Vec<u8>,
    key: &mut Option<Vec<u8>>,
    is_root: bool,
    warnings: &mut Vec<ConversionWarning>,
    counters: &mut ParseCounters,
) -> (Option<ParsedNode>, usize) {
    if idx >= lines.len() {
        return (None, idx);
    }
    let line_no = idx + 1;
    let header_slice = trim_nulls(&raw[lines[idx].start as usize..lines[idx].end as usize]);
    let header_str = core::str::from_utf8(header_slice).unwrap_or("");
    let mut parts = header_str.split_whitespace();
    let count: usize = match parts.next().and_then(|s| s.parse().ok()) {
        Some(n) if n > 0 => n,
        _ => {
            warnings.push(ConversionWarning::InvalidHunkHeader {
                line: line_no,
                content: lossy_preview(header_slice, 48),
            });
            return (None, idx + 1);
        }
    };
    let hunk_type = parts.next().unwrap_or("");
    let expected_end = idx + count;
    let block_end = expected_end.min(lines.len());
    if expected_end > lines.len() {
        warnings.push(ConversionWarning::TruncatedHunk {
            line: line_no,
            hunk_type: hunk_type.to_string(),
            expected_end,
            actual_end: lines.len(),
        });
    }

    match hunk_type {
        "subject" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "subject".to_string(),
                });
                b"Section"
            };
            if is_root && key.is_none() {
                *key = Some(derive_95a_key(label_slice));
            }
            let (label_offset, _) = push_pool_bytes(pool, label_slice);
            let mut node = ParsedNode {
                node_type: NodeType::Subject,
                source_line: line_no,
                link_target_line: None,
                label_offset,
                payload_offset: NO_INDEX,
                children: Vec::new(),
            };
            let mut cur = idx + 2;
            while cur < block_end {
                let (child, next) = parse_hunk_recursive(
                    raw, lines, cur, pool, key, false, warnings, counters,
                );
                if let Some(c) = child {
                    node.children.push(c);
                }
                cur = next.max(cur + 1);
            }
            (Some(node), block_end)
        }
        "nesthint" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "nesthint".to_string(),
                });
                b"Hint"
            };
            let label_preview = lossy_preview(label_slice, 48);
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let mut hint_batches: Vec<Vec<u8>> = Vec::new();
            let mut current_batch: Vec<u8> = Vec::new();
            let mut children: Vec<ParsedNode> = Vec::new();
            let mut warned_no_key = false;
            let mut warned_non_printable = false;

            let mut cur = idx + 2;
            while cur < block_end {
                let line_slice = trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                if line_slice == b"-" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    cur += 1;
                } else if line_slice == b"=" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    if cur + 1 < block_end {
                        let (child, next) = parse_hunk_recursive(
                            raw,
                            lines,
                            cur + 1,
                            pool,
                            key,
                            false,
                            warnings,
                            counters,
                        );
                        if let Some(c) = child {
                            children.push(c);
                        }
                        cur = next.max(cur + 2).min(block_end);
                    } else {
                        warnings.push(ConversionWarning::DanglingSeparator {
                            line: cur + 1,
                            label: label_preview.clone(),
                        });
                        break;
                    }
                } else {
                    if !current_batch.is_empty() {
                        current_batch.push(b' ');
                    }
                    let batch_start = current_batch.len();
                    let k = key.as_deref().unwrap_or(&[]);
                    if k.is_empty() && !warned_no_key {
                        warnings.push(ConversionWarning::MissingEncryptionKey {
                            line: cur + 1,
                            label: label_preview.clone(),
                        });
                        warned_no_key = true;
                    }
                    decrypt_95a_bytes(line_slice, k, false, &mut current_batch);
                    if !warned_non_printable
                        && has_excessive_non_printable(&current_batch[batch_start..])
                    {
                        warnings.push(ConversionWarning::NonPrintableHint {
                            line: cur + 1,
                            label: label_preview.clone(),
                        });
                        warned_non_printable = true;
                    }
                    cur += 1;
                }
            }
            flush_hint_batch(&mut hint_batches, &mut current_batch);

            // A nesthint that embeds `=` sub-hunks (such as Episode 2 in Phoenix Wright 2)
            // acts as a navigable section so it stays visible in the 2-layer TOC and readers.
            if !children.is_empty() {
                if !hint_batches.is_empty() {
                    let payload_offset = write_hint_batches_to_pool(pool, &hint_batches);
                    let (hints_lbl, _) = push_pool_str(pool, "Hints");
                    counters.hints_count += 1;
                    children.insert(
                        0,
                        ParsedNode {
                            node_type: NodeType::Hint,
                            source_line: 0,
                            link_target_line: None,
                            label_offset: hints_lbl,
                            payload_offset,
                            children: Vec::new(),
                        },
                    );
                }
                (
                    Some(ParsedNode {
                        node_type: NodeType::Subject,
                        source_line: line_no,
                        link_target_line: None,
                        label_offset,
                        payload_offset: NO_INDEX,
                        children,
                    }),
                    block_end,
                )
            } else {
                let payload_offset = write_hint_batches_to_pool(pool, &hint_batches);
                counters.hints_count += 1;
                (
                    Some(ParsedNode {
                        node_type: NodeType::Hint,
                        source_line: line_no,
                        link_target_line: None,
                        label_offset,
                        payload_offset,
                        children: Vec::new(),
                    }),
                    block_end,
                )
            }
        }
        "hint" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "hint".to_string(),
                });
                b"Hint"
            };
            let label_preview = lossy_preview(label_slice, 48);
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let mut hint_batches: Vec<Vec<u8>> = Vec::new();
            let mut current_batch: Vec<u8> = Vec::new();
            let mut warned_non_printable = false;

            for cur in (idx + 2)..block_end {
                let hint_slice = trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                if hint_slice == b"-" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    continue;
                }
                if !current_batch.is_empty() {
                    current_batch.push(b' ');
                }
                let batch_start = current_batch.len();
                decrypt_88a_bytes(hint_slice, &mut current_batch);
                if !warned_non_printable
                    && has_excessive_non_printable(&current_batch[batch_start..])
                {
                    warnings.push(ConversionWarning::NonPrintableHint {
                        line: cur + 1,
                        label: label_preview.clone(),
                    });
                    warned_non_printable = true;
                }
            }
            flush_hint_batch(&mut hint_batches, &mut current_batch);

            let payload_offset = write_hint_batches_to_pool(pool, &hint_batches);
            counters.hints_count += 1;
            (
                Some(ParsedNode {
                    node_type: NodeType::Hint,
                    source_line: line_no,
                    link_target_line: None,
                    label_offset,
                    payload_offset,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
        "text" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "text".to_string(),
                });
                b"Note"
            };
            let label_preview = lossy_preview(label_slice, 48);
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let payload_offset = start_pool_payload(pool);
            let mut text_count = 0u16;
            let k = key.as_deref().unwrap_or(&[]);
            if k.is_empty() {
                warnings.push(ConversionWarning::MissingEncryptionKey {
                    line: line_no,
                    label: label_preview.clone(),
                });
            }

            // In UHS 95a/96a, `text` bodies store a pointer line: `000000 0 <offset> <length>`
            // referencing encrypted bytes located after the 0x1A marker.
            let mut decoded_from_binary = false;
            let mut warned_non_printable = false;
            if idx + 2 < block_end {
                let ptr_slice =
                    trim_nulls(&raw[lines[idx + 2].start as usize..lines[idx + 2].end as usize]);
                if let Ok(ptr_str) = core::str::from_utf8(ptr_slice) {
                    let tokens: Vec<&str> = ptr_str.split_whitespace().collect();
                    if tokens.len() >= 3 {
                        if let (Ok(offset), Ok(length)) = (
                            tokens[tokens.len() - 2].parse::<usize>(),
                            tokens[tokens.len() - 1].parse::<usize>(),
                        ) {
                            match offset.checked_add(length) {
                                Some(end) if end <= raw.len() => {
                                    decoded_from_binary = true;
                                    let blob = &raw[offset..end];
                                    let mut start = 0usize;
                                    for (i, &b) in blob.iter().enumerate() {
                                        if b == b'\n' {
                                            let mut line_end = i;
                                            if line_end > start && blob[line_end - 1] == b'\r' {
                                                line_end -= 1;
                                            }
                                            if append_decrypted_95a_line(
                                                pool,
                                                &blob[start..line_end],
                                                k,
                                                true,
                                            ) && !warned_non_printable
                                            {
                                                warnings.push(ConversionWarning::NonPrintableHint {
                                                    line: line_no,
                                                    label: label_preview.clone(),
                                                });
                                                warned_non_printable = true;
                                            }
                                            text_count = text_count.saturating_add(1);
                                            start = i + 1;
                                        }
                                    }
                                    if start < blob.len() {
                                        let mut line_end = blob.len();
                                        if line_end > start && blob[line_end - 1] == b'\r' {
                                            line_end -= 1;
                                        }
                                        if append_decrypted_95a_line(
                                            pool,
                                            &blob[start..line_end],
                                            k,
                                            true,
                                        ) && !warned_non_printable
                                        {
                                            warnings.push(ConversionWarning::NonPrintableHint {
                                                line: line_no,
                                                label: label_preview.clone(),
                                            });
                                            warned_non_printable = true;
                                        }
                                        text_count = text_count.saturating_add(1);
                                    }
                                }
                                _ => {
                                    warnings.push(ConversionWarning::OutOfBoundsTextBlob {
                                        line: idx + 3,
                                        label: label_preview.clone(),
                                        offset,
                                        length,
                                        file_len: raw.len(),
                                    });
                                }
                            }
                        } else if tokens[0].chars().all(|c| c.is_ascii_digit()) {
                            warnings.push(ConversionWarning::InvalidTextPointer {
                                line: idx + 3,
                                label: label_preview.clone(),
                                pointer: lossy_preview(ptr_slice, 48),
                            });
                        }
                    }
                }
            }

            if !decoded_from_binary {
                for cur in (idx + 2)..block_end {
                    let text_slice =
                        trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                    if append_decrypted_95a_line(pool, text_slice, k, true) && !warned_non_printable
                    {
                        warnings.push(ConversionWarning::NonPrintableHint {
                            line: cur + 1,
                            label: label_preview.clone(),
                        });
                        warned_non_printable = true;
                    }
                    text_count = text_count.saturating_add(1);
                }
            }
            finish_pool_payload(pool, payload_offset, text_count);
            counters.text_hunks_count += 1;

            (
                Some(ParsedNode {
                    node_type: NodeType::Text,
                    source_line: line_no,
                    link_target_line: None,
                    label_offset,
                    payload_offset,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
        "credit" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "credit".to_string(),
                });
                b"Credits"
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);
            let payload_offset = start_pool_payload(pool);
            let mut line_count = 0u16;
            for cur in (idx + 2)..block_end {
                let line_slice = trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                let len = line_slice.len().min(u16::MAX as usize) as u16;
                pool.extend_from_slice(&len.to_le_bytes());
                pool.extend_from_slice(&line_slice[..len as usize]);
                line_count = line_count.saturating_add(1);
            }
            finish_pool_payload(pool, payload_offset, line_count);
            counters.text_hunks_count += 1;
            (
                Some(ParsedNode {
                    node_type: NodeType::Text,
                    source_line: line_no,
                    link_target_line: None,
                    label_offset,
                    payload_offset,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
        "link" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                warnings.push(ConversionWarning::TruncatedLabel {
                    line: line_no,
                    hunk_type: "link".to_string(),
                });
                b"Link"
            };
            let label_preview = lossy_preview(label_slice, 48);
            let target_line = if idx + 2 < block_end {
                let tgt_slice =
                    trim_nulls(&raw[lines[idx + 2].start as usize..lines[idx + 2].end as usize]);
                let tgt_str = core::str::from_utf8(tgt_slice).unwrap_or("").trim();
                match tgt_str.parse::<usize>() {
                    Ok(n) if n > 0 => Some(n),
                    _ => {
                        warnings.push(ConversionWarning::InvalidLinkTarget {
                            line: idx + 3,
                            label: label_preview,
                            target: lossy_preview(tgt_slice, 32),
                        });
                        None
                    }
                }
            } else {
                warnings.push(ConversionWarning::InvalidLinkTarget {
                    line: line_no,
                    label: label_preview,
                    target: "<missing>".to_string(),
                });
                None
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);
            (
                Some(ParsedNode {
                    node_type: NodeType::Link,
                    source_line: line_no,
                    link_target_line: target_line,
                    label_offset,
                    payload_offset: NO_INDEX,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
        "comment" | "version" | "info" | "incentive" | "blank" => (None, block_end),
        _ => {
            counters.unsupported_count += 1;
            warnings.push(ConversionWarning::UnsupportedHunk {
                line: line_no,
                hunk_type: hunk_type.to_string(),
            });
            let (label_offset, _) = push_pool_str(pool, "[Media hunk skipped]");
            (
                Some(ParsedNode {
                    node_type: NodeType::Unsupported,
                    source_line: line_no,
                    link_target_line: None,
                    label_offset,
                    payload_offset: NO_INDEX,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
    }
}

fn flatten_tree_and_toc(
    root: &ParsedNode,
    nodes: &mut Vec<NodeRecord>,
    toc: &mut Vec<TocEntry>,
    pool: &[u8],
    warnings: &mut Vec<ConversionWarning>,
    counters: &mut ParseCounters,
) -> Result<(), ConversionError> {
    let mut line_to_node: BTreeMap<usize, u32> = BTreeMap::new();
    let mut pending_links: Vec<(u32, usize, usize)> = Vec::new(); // (node_idx, src_line, target_line)

    if root.children.len() > u16::MAX as usize {
        return Err(ConversionError::TooManyChildren {
            line: root.source_line,
            count: root.children.len(),
        });
    }

    nodes.push(NodeRecord {
        parent_index: NO_INDEX,
        first_child_index: NO_INDEX,
        child_count: root.children.len() as u16,
        node_type: root.node_type,
        flags: 0,
        label_offset: root.label_offset,
        payload_offset: root.payload_offset,
    });
    if root.source_line > 0 {
        line_to_node.insert(root.source_line, 0);
    }

    fn insert_children(
        parent_idx: u32,
        children: &[ParsedNode],
        nodes: &mut Vec<NodeRecord>,
        line_to_node: &mut BTreeMap<usize, u32>,
        pending_links: &mut Vec<(u32, usize, usize)>,
    ) -> Result<(), ConversionError> {
        if children.is_empty() {
            return Ok(());
        }
        if children.len() > u16::MAX as usize {
            return Err(ConversionError::TooManyChildren {
                line: children[0].source_line,
                count: children.len(),
            });
        }
        if nodes.len() + children.len() >= u32::MAX as usize {
            return Err(ConversionError::TooManyNodes {
                count: nodes.len() + children.len(),
            });
        }
        let first_idx = nodes.len() as u32;
        nodes[parent_idx as usize].first_child_index = first_idx;
        nodes[parent_idx as usize].child_count = children.len() as u16;

        for (i, child) in children.iter().enumerate() {
            let my_idx = first_idx + i as u32;
            nodes.push(NodeRecord {
                parent_index: parent_idx,
                first_child_index: NO_INDEX,
                child_count: child.children.len() as u16,
                node_type: child.node_type,
                flags: 0,
                label_offset: child.label_offset,
                payload_offset: child.payload_offset,
            });
            if child.source_line > 0 {
                line_to_node.insert(child.source_line, my_idx);
            }
            if child.node_type == NodeType::Link {
                if let Some(target_line) = child.link_target_line {
                    pending_links.push((my_idx, child.source_line, target_line));
                }
            }
        }
        for (i, child) in children.iter().enumerate() {
            insert_children(
                first_idx + i as u32,
                &child.children,
                nodes,
                line_to_node,
                pending_links,
            )?;
        }
        Ok(())
    }

    fn collect_toc_preorder(
        parent_idx: u32,
        depth: u8,
        nodes: &[NodeRecord],
        pool: &[u8],
        toc: &mut Vec<TocEntry>,
    ) {
        if depth > 2 {
            return;
        }
        let parent = &nodes[parent_idx as usize];
        if parent.first_child_index == NO_INDEX || parent.child_count == 0 {
            return;
        }
        for i in 0..(parent.child_count as u32) {
            let child_idx = parent.first_child_index + i;
            let child = &nodes[child_idx as usize];
            if child.node_type == NodeType::Subject {
                let len_off = child.label_offset as usize;
                let title_len = if len_off + 2 <= pool.len() {
                    u16::from_le_bytes([pool[len_off], pool[len_off + 1]])
                } else {
                    0
                };
                toc.push(TocEntry {
                    depth,
                    node_index: child_idx,
                    title_offset: child.label_offset,
                    title_len,
                    child_count: child.child_count,
                });
                collect_toc_preorder(child_idx, depth + 1, nodes, pool, toc);
            }
        }
    }

    insert_children(0, &root.children, nodes, &mut line_to_node, &mut pending_links)?;
    // Collect TOC before resolving links so linked sections never duplicate or loop in the TOC.
    collect_toc_preorder(0, 1, nodes, pool, toc);

    // Resolve `link` nodes in-place by copying target node pointers (zero file bloat, v1 compatible).
    for (link_idx, src_line, target_line) in pending_links {
        if let Some(&target_idx) = line_to_node.get(&target_line) {
            let target = nodes[target_idx as usize];
            if target_idx != link_idx && target.node_type != NodeType::Link {
                let link_node = &mut nodes[link_idx as usize];
                link_node.node_type = target.node_type;
                link_node.first_child_index = target.first_child_index;
                link_node.child_count = target.child_count;
                link_node.payload_offset = target.payload_offset;
                link_node.flags |= NODE_FLAG_RESOLVED_LINK;
                counters.links_resolved += 1;
                continue;
            }
        }
        let label_off = nodes[link_idx as usize].label_offset as usize;
        let label = if label_off + 2 <= pool.len() {
            let len = u16::from_le_bytes([pool[label_off], pool[label_off + 1]]) as usize;
            let end = (label_off + 2 + len).min(pool.len());
            lossy_preview(&pool[label_off + 2..end], 48)
        } else {
            String::from("Link")
        };
        counters.links_unresolved += 1;
        warnings.push(ConversionWarning::UnresolvedLink {
            line: src_line,
            label,
            target_line,
        });
    }

    Ok(())
}

fn serialize_cuhs(toc: &[TocEntry], nodes: &[NodeRecord], pool: &[u8]) -> Vec<u8> {
    let toc_offset = HEADER_SIZE as u32;
    let node_offset = toc_offset + (toc.len() * TOC_ENTRY_SIZE) as u32;
    let string_pool_offset = node_offset + (nodes.len() * NODE_SIZE) as u32;

    let header = CuhsHeader {
        magic: CUHS_MAGIC,
        version: CUHS_VERSION,
        flags: 0,
        toc_count: toc.len() as u32,
        node_count: nodes.len() as u32,
        toc_offset,
        node_offset,
        string_pool_offset,
        title_offset: nodes.first().map(|n| n.label_offset).unwrap_or(0),
    };

    let mut out = Vec::with_capacity(string_pool_offset as usize + pool.len());
    out.extend_from_slice(&header.to_bytes());
    for entry in toc {
        out.extend_from_slice(&entry.to_bytes());
    }
    for node in nodes {
        out.extend_from_slice(&node.to_bytes());
    }
    out.extend_from_slice(pool);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn encrypt_95a(input: &[u8], key: &[u8], variant2_text: bool) -> String {
        let mut out = String::with_capacity(input.len());
        for (i, &b) in input.iter().enumerate() {
            if b < 32 {
                out.push(b as char);
                continue;
            }
            let code_offset = i % key.len();
            let xor_term = if variant2_text {
                (code_offset as i32) + 40
            } else {
                (i as i32) + 40
            };
            let mut val = (b as i32) + ((key[code_offset] as i32) ^ xor_term);
            while val > 127 {
                val -= 96;
            }
            out.push((val as u8) as char);
        }
        out
    }

    fn encrypt_88a(input: &[u8]) -> Vec<u8> {
        // Inverse of decrypt_88a for printable ASCII (32..=126)
        input
            .iter()
            .map(|&b| {
                if b < 32 {
                    b
                } else if b % 2 == 0 {
                    ((b as u16 + 32) / 2) as u8
                } else {
                    ((b as u16 + 127) / 2) as u8
                }
            })
            .collect()
    }

    fn run_job(raw: Vec<u8>) -> (Vec<u8>, ConversionReport) {
        let mut job = ConversionJob::from_vec(raw);
        loop {
            let p = job.step(128);
            if matches!(p.phase, ConversionPhase::Done | ConversionPhase::Failed) {
                break;
            }
        }
        let report = job.report();
        (job.take_output(), report)
    }

    #[test]
    fn test_88a_cipher_roundtrip_examples() {
        assert_eq!(decrypt_88a(b"g"), "O");
        assert_eq!(decrypt_88a(b"H"), "p");
        let sample = b"Open the door with the brass key.";
        let enc = encrypt_88a(sample);
        assert_eq!(decrypt_88a(&enc), core::str::from_utf8(sample).unwrap());
    }

    #[test]
    fn test_95a_key_and_long_line_roundtrip() {
        let key = derive_95a_key(b"Test Game Title");
        assert_eq!(key.len(), 15);
        // Line longer than 216 characters exercises i32 xor_term without u8 wrapping.
        let long_plain = "Examine the ornate bronze clockwork pedestal in the center of the observatory hall and turn the largest gear clockwise three full rotations until the hidden stone archway slides open revealing the subterranean staircase below the library floor.";
        assert!(long_plain.len() > 216);
        let enc = encrypt_95a(long_plain.as_bytes(), &key, false);
        assert_eq!(decrypt_95a(enc.as_bytes(), &key, false), long_plain);
    }

    #[test]
    fn test_legacy_88a_guide_conversion() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Classic Adventure\r\n");
        raw.extend_from_slice(&encrypt_88a(b"[Act 1]"));
        raw.extend_from_slice(b"\r\n");
        raw.extend_from_slice(&encrypt_88a(b"Where is the lantern? :: Look in the desk | Try the top drawer"));
        raw.extend_from_slice(b"\r\n");

        let (out, report) = run_job(raw);
        assert!(report.error.is_none());
        assert_eq!(report.format, UhsFormat::Legacy88a);
        assert_eq!(report.toc_count, 1);
        assert_eq!(report.hints_count, 1);
        assert!(report.warnings.is_empty(), "unexpected warnings: {:?}", report.warnings);
        assert!(out.windows(b"Look in the desk".len()).any(|w| w == b"Look in the desk"));
        assert!(out.windows(b"Try the top drawer".len()).any(|w| w == b"Try the top drawer"));
    }

    #[test]
    fn test_nesthint_with_embedded_subjects_appears_in_toc() {
        let title = "Phoenix Wright Ace Attorney: Justice For All";
        let key = derive_95a_key(title.as_bytes());
        let intro_enc = encrypt_95a(b"Intro hint line", &key, false);
        let hint_enc = encrypt_95a(b"Present the badge", &key, false);
        let text_line1 = encrypt_95a(b"About these hints", &key, true);
        let text_line2 = encrypt_95a(b"Author: Test", &key, true);
        let text_enc = format!("{text_line1}\r\n{text_line2}");

        let mut text_section = String::new();
        text_section.push_str("UHS\r\n");
        text_section.push_str("Legacy header\r\n");
        text_section.push_str("** END OF 88A FORMAT **\r\n");
        // Root subject: 2 header + Ep1 (3) + Ep2 nesthint (10) + Ep3 (3) + text (3) = 21 lines
        text_section.push_str("21 subject\r\n");
        text_section.push_str(title);
        text_section.push_str("\r\n");
        text_section.push_str("3 subject\r\n");
        text_section.push_str("Episode 1: The Lost Turnabout\r\n");
        text_section.push_str("1 blank\r\n");
        text_section.push_str("10 nesthint\r\n");
        text_section.push_str("Episode 2: Reunion, and Turnabout\r\n");
        text_section.push_str(&intro_enc);
        text_section.push_str("\r\n=\r\n");
        text_section.push_str("6 subject\r\n");
        text_section.push_str("Day 1: June 19\r\n");
        text_section.push_str("4 nesthint\r\n");
        text_section.push_str("What do I do?\r\n");
        text_section.push_str(&hint_enc);
        text_section.push_str("\r\n-\r\n");
        text_section.push_str("3 subject\r\n");
        text_section.push_str("Episode 3: Turnabout Big Top\r\n");
        text_section.push_str("1 blank\r\n");

        let placeholder = format!("3 text\r\nAbout\r\n000000 0 {:06} {:04}\r\n", 0, text_enc.len());
        let blob_offset = text_section.len() + placeholder.len() + 1;
        text_section.push_str(&format!(
            "3 text\r\nAbout\r\n000000 0 {:06} {:04}\r\n",
            blob_offset,
            text_enc.len()
        ));

        let mut raw = text_section.into_bytes();
        raw.push(0x1A);
        raw.extend_from_slice(text_enc.as_bytes());

        let (output, report) = run_job(raw);
        assert!(report.error.is_none());
        assert_eq!(report.format, UhsFormat::Modern9x);
        assert_eq!(report.toc_count, 4);
        assert_eq!(report.text_hunks_count, 1);
        assert!(report.warnings.is_empty(), "unexpected warnings: {:?}", report.warnings);
        assert!(output
            .windows(b"Episode 2: Reunion, and Turnabout".len())
            .any(|w| w == b"Episode 2: Reunion, and Turnabout"));
        assert!(output
            .windows(b"Intro hint line".len())
            .any(|w| w == b"Intro hint line"));
        assert!(output
            .windows(b"Present the badge".len())
            .any(|w| w == b"Present the badge"));
        assert!(output
            .windows(b"Author: Test".len())
            .any(|w| w == b"Author: Test"));
    }

    #[test]
    fn test_link_resolution_and_unresolved_link_warning() {
        let title = "Link Test Game";
        let key = derive_95a_key(title.as_bytes());
        let h_enc = encrypt_95a(b"Use the silver key", &key, false);

        // Post-marker 1-based lines:
        // 1: 18 subject
        // 2: Link Test Game
        // 3: 6 subject (Section A)
        // 4: Section A
        // 5: 4 nesthint
        // 6: How to unlock?
        // 7: <h_enc>
        // 8: -
        // 9: 8 subject (Section B)
        // 10: Section B
        // 11: 3 link -> 5 (valid)
        // 12: See lock hint
        // 13: 5
        // 14: 3 link -> 999 (broken)
        // 15: Missing link
        // 16: 999
        // 17: 2 blank
        // 18: -
        let mut s = String::from("UHS\r\n** END OF 88A FORMAT **\r\n");
        s.push_str(&format!(
            "16 subject\r\n{title}\r\n6 subject\r\nSection A\r\n4 nesthint\r\nHow to unlock?\r\n{h_enc}\r\n-\r\n8 subject\r\nSection B\r\n3 link\r\nSee lock hint\r\n5\r\n3 link\r\nMissing link\r\n999\r\n"
        ));

        let (output, report) = run_job(s.into_bytes());
        assert!(report.error.is_none());
        assert_eq!(report.toc_count, 2); // Section A, Section B (no duplicates)
        assert_eq!(report.links_resolved, 1);
        assert_eq!(report.links_unresolved, 1);
        assert!(report.warnings.iter().any(|w| matches!(
            w,
            ConversionWarning::UnresolvedLink { target_line: 999, .. }
        )));

        // Verify resolved link node shares the Hint payload offset and NODE_FLAG_RESOLVED_LINK.
        let hdr = CuhsHeader::from_bytes(&output).unwrap();
        let mut found_resolved_hint = false;
        for i in 0..hdr.node_count {
            let off = hdr.node_offset as usize + i as usize * NODE_SIZE;
            let rec = NodeRecord::from_bytes(&output[off..off + NODE_SIZE]).unwrap();
            if (rec.flags & NODE_FLAG_RESOLVED_LINK) != 0 {
                assert_eq!(rec.node_type, NodeType::Hint);
                assert_ne!(rec.payload_offset, NO_INDEX);
                found_resolved_hint = true;
            }
        }
        assert!(found_resolved_hint, "expected resolved link to point to Hint node");
    }

    #[test]
    fn test_credit_hint_and_unsupported_media_warnings() {
        let title = "Mixed Hunks Game";
        let hint88 = encrypt_88a(b"Talk to the guard");
        let mut raw = Vec::new();
        raw.extend_from_slice(b"UHS\r\n** END OF 88A FORMAT **\r\n");
        raw.extend_from_slice(b"15 subject\r\nMixed Hunks Game\r\n");
        raw.extend_from_slice(b"4 hint\r\nFirst clue\r\n");
        raw.extend_from_slice(&hint88);
        raw.extend_from_slice(b"\r\n-\r\n");
        raw.extend_from_slice(b"3 credit\r\nCredits\r\nAuthor: Demo\r\n");
        raw.extend_from_slice(b"3 hyperpng\r\nMap Image\r\n000000 0 1 1\r\n");
        raw.extend_from_slice(b"3 blank\r\n-\r\n-\r\n");

        let (output, report) = run_job(raw);
        assert!(report.error.is_none());
        assert_eq!(report.hints_count, 1);
        assert_eq!(report.text_hunks_count, 1);
        assert_eq!(report.unsupported_count, 1);
        assert!(report.warnings.iter().any(|w| matches!(
            w,
            ConversionWarning::UnsupportedHunk { hunk_type, .. } if hunk_type == "hyperpng"
        )));
        assert!(output.windows(title.len()).any(|w| w == title.as_bytes()));
        assert!(output.windows(b"Talk to the guard".len()).any(|w| w == b"Talk to the guard"));
        assert!(output.windows(b"Author: Demo".len()).any(|w| w == b"Author: Demo"));
    }

    #[test]
    fn test_error_and_warning_diagnostics() {
        // 1. Empty input -> ConversionError::EmptyInput
        let (_, empty_rep) = run_job(Vec::new());
        assert_eq!(empty_rep.error, Some(ConversionError::EmptyInput));

        // 2. Bad root header after 88A marker -> InvalidRootHeader
        let (_, bad_root) = run_job(b"UHS\r\n** END OF 88A FORMAT **\r\nnot_a_header\r\n".to_vec());
        assert!(matches!(
            bad_root.error,
            Some(ConversionError::InvalidRootHeader { line: 1, .. })
        ));

        // 3. Truncated hunk + OOB binary text pointer + dangling '='
        let s = "UHS\r\n** END OF 88A FORMAT **\r\n\
                 20 subject\r\nDiag Test\r\n\
                 3 text\r\nBroken Blob\r\n000000 0 999999 000050\r\n\
                 3 nesthint\r\nDangling\r\n=\r\n";
        let (_, rep) = run_job(s.as_bytes().to_vec());
        assert!(rep.error.is_none());
        assert!(rep
            .warnings
            .iter()
            .any(|w| matches!(w, ConversionWarning::TruncatedHunk { .. })));
        assert!(rep
            .warnings
            .iter()
            .any(|w| matches!(w, ConversionWarning::OutOfBoundsTextBlob { .. })));
        assert!(rep
            .warnings
            .iter()
            .any(|w| matches!(w, ConversionWarning::DanglingSeparator { .. })));
    }
}

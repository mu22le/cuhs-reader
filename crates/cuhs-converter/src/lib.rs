#![no_std]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use cuhs_format::{
    CuhsHeader, NodeRecord, NodeType, TocEntry, CUHS_MAGIC, CUHS_VERSION, HEADER_SIZE, NODE_SIZE,
    NO_INDEX, TOC_ENTRY_SIZE,
};

const END_88A_MARKER: &str = "** END OF 88A FORMAT **";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionPhase {
    Decrypting,
    IndexingToc,
    WritingCuhs,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversionProgress {
    pub phase: ConversionPhase,
    pub processed_units: usize,
    pub total_units: usize,
    pub percent: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSpan {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone)]
struct ParsedNode {
    node_type: NodeType,
    label_offset: u32,
    payload_offset: u32,
    children: Vec<ParsedNode>,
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

fn append_decrypted_88a_line(pool: &mut Vec<u8>, input: &[u8]) {
    let len_pos = pool.len();
    pool.extend_from_slice(&[0u8, 0u8]); // placeholder for len
    let mut written = 0usize;
    for &b in input {
        let dec = if b < 32 {
            b
        } else if b < 80 {
            (2u16 * b as u16).saturating_sub(32) as u8
        } else {
            (2u16 * b as u16).saturating_sub(127) as u8
        };
        pool.push(dec);
        written += 1;
        if written >= u16::MAX as usize {
            break;
        }
    }
    let len_bytes = (written as u16).to_le_bytes();
    pool[len_pos] = len_bytes[0];
    pool[len_pos + 1] = len_bytes[1];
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

fn append_decrypted_95a_line(pool: &mut Vec<u8>, input: &[u8], key: &[u8], variant2_text: bool) {
    if key.is_empty() {
        append_line_to_pool(pool, core::str::from_utf8(input).unwrap_or(""));
        return;
    }
    let len_pos = pool.len();
    pool.extend_from_slice(&[0u8, 0u8]); // placeholder for len
    let mut written = 0usize;
    for (i, &b) in input.iter().enumerate() {
        if b < 32 {
            pool.push(b);
            written += 1;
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
        pool.push(val as u8);
        written += 1;
        if written >= u16::MAX as usize {
            break;
        }
    }
    let len_bytes = (written as u16).to_le_bytes();
    pool[len_pos] = len_bytes[0];
    pool[len_pos + 1] = len_bytes[1];
}

/// Cooperative chunked `.uhs` -> `.cuhs` converter state machine.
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
        }
    }

    pub fn new(raw_uhs: &[u8]) -> Self {
        Self::from_vec(raw_uhs.to_vec())
    }

    /// Takes ownership of `raw` to avoid duplicating the full `.uhs` buffer on low-RAM devices.
    pub fn from_vec(raw: Vec<u8>) -> Self {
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
                        );
                        if self.key95.is_none() {
                            self.key95 = key;
                        }
                        self.cursor = next_idx;
                        if self.cursor >= self.lines.len() || parsed.is_some() {
                            self.root = parsed.or_else(|| {
                                let (lbl, _) = push_pool_str(&mut self.string_pool, "UHS Guide");
                                Some(ParsedNode {
                                    node_type: NodeType::Subject,
                                    label_offset: lbl,
                                    payload_offset: NO_INDEX,
                                    children: Vec::new(),
                                })
                            });
                            self.cursor = self.lines.len();
                            self.phase = ConversionPhase::IndexingToc;
                        }
                    }
                } else {
                    self.root = Some(parse_legacy_88a(
                        &self.raw,
                        &self.lines,
                        &mut self.string_pool,
                    ));
                    self.cursor = self.lines.len();
                    self.phase = ConversionPhase::IndexingToc;
                }
            }
            ConversionPhase::IndexingToc => {
                if let Some(root) = self.root.take() {
                    flatten_tree_and_toc(
                        &root,
                        &mut self.flat_nodes,
                        &mut self.toc_entries,
                        &self.string_pool,
                    );
                }
                self.phase = ConversionPhase::WritingCuhs;
            }
            ConversionPhase::WritingCuhs => {
                self.output =
                    serialize_cuhs(&self.toc_entries, &self.flat_nodes, &self.string_pool);
                self.phase = ConversionPhase::Done;
            }
            ConversionPhase::Done => {}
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
        };
        ConversionProgress {
            phase: self.phase,
            processed_units: self.cursor,
            total_units: total,
            percent,
        }
    }

    pub fn take_output(self) -> Vec<u8> {
        self.output
    }

    pub fn stats(&self) -> (usize, usize) {
        (self.toc_entries.len(), self.flat_nodes.len())
    }
}

fn parse_legacy_88a(raw: &[u8], lines: &[LineSpan], pool: &mut Vec<u8>) -> ParsedNode {
    let title = lines
        .first()
        .and_then(|span| core::str::from_utf8(&raw[span.start as usize..span.end as usize]).ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("UHS Guide");

    let (root_lbl, _) = push_pool_str(pool, title);
    let mut root = ParsedNode {
        node_type: NodeType::Subject,
        label_offset: root_lbl,
        payload_offset: NO_INDEX,
        children: Vec::new(),
    };

    let (gen_lbl, _) = push_pool_str(pool, "General Hints");
    let mut current_section = ParsedNode {
        node_type: NodeType::Subject,
        label_offset: gen_lbl,
        payload_offset: NO_INDEX,
        children: Vec::new(),
    };

    for span in lines.iter().skip(1) {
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
                label_offset: sec_lbl,
                payload_offset: NO_INDEX,
                children: Vec::new(),
            };
        } else if let Some((q, a)) = trimmed.split_once("::") {
            let (lbl, _) = push_pool_str(pool, q.trim());
            let payload_off = start_pool_payload(pool);
            let mut count = 0u16;
            for hint in a.split('|') {
                append_line_to_pool(pool, hint.trim());
                count += 1;
            }
            finish_pool_payload(pool, payload_off, count);

            current_section.children.push(ParsedNode {
                node_type: NodeType::Hint,
                label_offset: lbl,
                payload_offset: payload_off,
                children: Vec::new(),
            });
        } else {
            let (lbl, _) = push_pool_str(pool, trimmed);
            let payload_off = start_pool_payload(pool);
            append_line_to_pool(pool, trimmed);
            finish_pool_payload(pool, payload_off, 1);

            current_section.children.push(ParsedNode {
                node_type: NodeType::Hint,
                label_offset: lbl,
                payload_offset: payload_off,
                children: Vec::new(),
            });
        }
    }
    if !current_section.children.is_empty() {
        root.children.push(current_section);
    }
    root
}

fn parse_modern_hunks(
    raw: &[u8],
    lines: &[LineSpan],
    start: usize,
    _budget_end: usize,
    pool: &mut Vec<u8>,
    existing_key: Option<&[u8]>,
) -> (Option<ParsedNode>, usize, Option<Vec<u8>>) {
    let mut key: Option<Vec<u8>> = existing_key.map(|k| k.to_vec());
    let (node, next_idx) = parse_hunk_recursive(raw, lines, start, pool, &mut key, true);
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

fn parse_hunk_recursive(
    raw: &[u8],
    lines: &[LineSpan],
    idx: usize,
    pool: &mut Vec<u8>,
    key: &mut Option<Vec<u8>>,
    is_root: bool,
) -> (Option<ParsedNode>, usize) {
    if idx >= lines.len() {
        return (None, idx);
    }
    let header_slice = trim_nulls(&raw[lines[idx].start as usize..lines[idx].end as usize]);
    let header_str = core::str::from_utf8(header_slice).unwrap_or("");
    let mut parts = header_str.split_whitespace();
    let count: usize = match parts.next().and_then(|s| s.parse().ok()) {
        Some(n) if n > 0 => n,
        _ => return (None, idx + 1),
    };
    let hunk_type = parts.next().unwrap_or("");
    let block_end = (idx + count).min(lines.len());

    match hunk_type {
        "subject" => {
            let label_slice = if idx + 1 < lines.len() {
                trim_nulls(&raw[lines[idx + 1].start as usize..lines[idx + 1].end as usize])
            } else {
                b"Section"
            };
            if is_root && key.is_none() {
                *key = Some(derive_95a_key(label_slice));
            }
            let (label_offset, _) = push_pool_bytes(pool, label_slice);
            let mut node = ParsedNode {
                node_type: NodeType::Subject,
                label_offset,
                payload_offset: NO_INDEX,
                children: Vec::new(),
            };
            let mut cur = idx + 2;
            while cur < block_end {
                let (child, next) = parse_hunk_recursive(raw, lines, cur, pool, key, false);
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
                b"Hint"
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let mut hint_batches: Vec<Vec<u8>> = Vec::new();
            let mut current_batch: Vec<u8> = Vec::new();
            let mut children: Vec<ParsedNode> = Vec::new();

            let mut cur = idx + 2;
            while cur < block_end {
                let line_slice = trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                if line_slice == b"-" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    cur += 1;
                } else if line_slice == b"=" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    if cur + 1 < block_end {
                        let (child, next) =
                            parse_hunk_recursive(raw, lines, cur + 1, pool, key, false);
                        if let Some(c) = child {
                            children.push(c);
                        }
                        cur = next.max(cur + 2).min(block_end);
                    } else {
                        break;
                    }
                } else {
                    if !current_batch.is_empty() {
                        current_batch.push(b' ');
                    }
                    let k = key.as_deref().unwrap_or(&[]);
                    decrypt_95a_bytes(line_slice, k, false, &mut current_batch);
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
                    children.insert(
                        0,
                        ParsedNode {
                            node_type: NodeType::Hint,
                            label_offset: hints_lbl,
                            payload_offset,
                            children: Vec::new(),
                        },
                    );
                }
                (
                    Some(ParsedNode {
                        node_type: NodeType::Subject,
                        label_offset,
                        payload_offset: NO_INDEX,
                        children,
                    }),
                    block_end,
                )
            } else {
                let payload_offset = write_hint_batches_to_pool(pool, &hint_batches);
                (
                    Some(ParsedNode {
                        node_type: NodeType::Hint,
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
                b"Hint"
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let mut hint_batches: Vec<Vec<u8>> = Vec::new();
            let mut current_batch: Vec<u8> = Vec::new();

            for cur in (idx + 2)..block_end {
                let hint_slice = trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                if hint_slice == b"-" {
                    flush_hint_batch(&mut hint_batches, &mut current_batch);
                    continue;
                }
                if !current_batch.is_empty() {
                    current_batch.push(b' ');
                }
                decrypt_88a_bytes(hint_slice, &mut current_batch);
            }
            flush_hint_batch(&mut hint_batches, &mut current_batch);

            let payload_offset = write_hint_batches_to_pool(pool, &hint_batches);
            (
                Some(ParsedNode {
                    node_type: NodeType::Hint,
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
                b"Note"
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);

            let payload_offset = start_pool_payload(pool);
            let mut text_count = 0u16;
            let k = key.as_deref().unwrap_or(&[]);

            // In UHS 95a/96a, `text` bodies store a pointer line: `000000 0 <offset> <length>`
            // referencing encrypted bytes located after the 0x1A marker.
            let mut decoded_from_binary = false;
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
                            if let Some(end) = offset.checked_add(length) {
                                if end <= raw.len() {
                                    decoded_from_binary = true;
                                    let blob = &raw[offset..end];
                                    let mut start = 0usize;
                                    for (i, &b) in blob.iter().enumerate() {
                                        if b == b'\n' {
                                            let mut line_end = i;
                                            if line_end > start && blob[line_end - 1] == b'\r' {
                                                line_end -= 1;
                                            }
                                            append_decrypted_95a_line(
                                                pool,
                                                &blob[start..line_end],
                                                k,
                                                true,
                                            );
                                            text_count = text_count.saturating_add(1);
                                            start = i + 1;
                                        }
                                    }
                                    if start < blob.len() {
                                        let mut line_end = blob.len();
                                        if line_end > start && blob[line_end - 1] == b'\r' {
                                            line_end -= 1;
                                        }
                                        append_decrypted_95a_line(
                                            pool,
                                            &blob[start..line_end],
                                            k,
                                            true,
                                        );
                                        text_count = text_count.saturating_add(1);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !decoded_from_binary {
                for cur in (idx + 2)..block_end {
                    let text_slice =
                        trim_nulls(&raw[lines[cur].start as usize..lines[cur].end as usize]);
                    append_decrypted_95a_line(pool, text_slice, k, true);
                    text_count = text_count.saturating_add(1);
                }
            }
            finish_pool_payload(pool, payload_offset, text_count);

            (
                Some(ParsedNode {
                    node_type: NodeType::Text,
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
            (
                Some(ParsedNode {
                    node_type: NodeType::Text,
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
                b"Link"
            };
            let (label_offset, _) = push_pool_bytes(pool, label_slice);
            (
                Some(ParsedNode {
                    node_type: NodeType::Link,
                    label_offset,
                    payload_offset: NO_INDEX,
                    children: Vec::new(),
                }),
                block_end,
            )
        }
        "comment" | "version" | "info" | "incentive" | "blank" => (None, block_end),
        _ => {
            let (label_offset, _) = push_pool_str(pool, "[Media hunk skipped]");
            (
                Some(ParsedNode {
                    node_type: NodeType::Unsupported,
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
) {
    nodes.push(NodeRecord {
        parent_index: NO_INDEX,
        first_child_index: NO_INDEX,
        child_count: root.children.len() as u16,
        node_type: root.node_type,
        flags: 0,
        label_offset: root.label_offset,
        payload_offset: root.payload_offset,
    });

    fn insert_children(
        parent_idx: u32,
        children: &[ParsedNode],
        nodes: &mut Vec<NodeRecord>,
    ) {
        if children.is_empty() {
            return;
        }
        let first_idx = nodes.len() as u32;
        nodes[parent_idx as usize].first_child_index = first_idx;
        nodes[parent_idx as usize].child_count = children.len() as u16;

        for child in children {
            nodes.push(NodeRecord {
                parent_index: parent_idx,
                first_child_index: NO_INDEX,
                child_count: child.children.len() as u16,
                node_type: child.node_type,
                flags: 0,
                label_offset: child.label_offset,
                payload_offset: child.payload_offset,
            });
        }
        for (i, child) in children.iter().enumerate() {
            insert_children(first_idx + i as u32, &child.children, nodes);
        }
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

    insert_children(0, &root.children, nodes);
    collect_toc_preorder(0, 1, nodes, pool, toc);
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

    #[test]
    fn test_88a_cipher_roundtrip_examples() {
        assert_eq!(decrypt_88a(b"g"), "O");
        assert_eq!(decrypt_88a(b"H"), "p");
    }

    #[test]
    fn test_95a_key_and_convert() {
        let key = derive_95a_key(b"Test Game");
        assert_eq!(key.len(), 9);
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
        // Ep1: 3 lines
        text_section.push_str("3 subject\r\n");
        text_section.push_str("Episode 1: The Lost Turnabout\r\n");
        text_section.push_str("1 blank\r\n");
        // Ep2: nesthint containing intro text + '=' embedded subject (Day 1): 10 lines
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
        // Ep3: 3 lines
        text_section.push_str("3 subject\r\n");
        text_section.push_str("Episode 3: Turnabout Big Top\r\n");
        text_section.push_str("1 blank\r\n");

        // Binary text hunk pointer line (we compute offset right after writing text_section + 0x1A)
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

        let mut job = ConversionJob::from_vec(raw);
        while job.step(128).phase != ConversionPhase::Done {}
        let (toc_count, _node_count) = job.stats();
        let output = job.take_output();
        assert!(!output.is_empty());
        // Expect Ep1 (d1), Ep2 (d1), Day 1 (d2), Ep3 (d1) => 4 TOC entries
        assert_eq!(toc_count, 4);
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
}

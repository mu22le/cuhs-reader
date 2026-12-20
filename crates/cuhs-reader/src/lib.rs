#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use cuhs_format::{
    CuhsHeader, NodeRecord, NodeType, TocEntry, HEADER_SIZE, NODE_SIZE, NO_INDEX, TOC_ENTRY_SIZE,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderError<E> {
    Io(E),
    InvalidHeader,
    OutOfBounds,
}

/// Abstract seekable byte source (Memory Stick, SD card, std::fs::File, or `&[u8]`).
pub trait CuhsReadSource {
    type Error;
    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Self::Error>;
}

/// Zero-copy in-memory source for bundled sample `.cuhs` guides.
pub struct SliceSource<'a>(pub &'a [u8]);

impl<'a> CuhsReadSource for SliceSource<'a> {
    type Error = ();

    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Self::Error> {
        let start = offset as usize;
        let end = start.checked_add(buf.len()).ok_or(())?;
        let slice = self.0.get(start..end).ok_or(())?;
        buf.copy_from_slice(slice);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct TocItem {
    pub depth: u8,
    pub node_index: u32,
    pub title: String,
    pub child_count: u16,
}

#[derive(Debug, Clone)]
pub struct NodeItem {
    pub node_index: u32,
    pub parent_index: u32,
    pub first_child_index: u32,
    pub child_count: u16,
    pub node_type: NodeType,
    pub label: String,
    pub payload_offset: u32,
}

pub struct CuhsDocument<S> {
    source: S,
    pub header: CuhsHeader,
    pub title: String,
    pub toc: Vec<TocItem>,
}

impl<S: CuhsReadSource> CuhsDocument<S> {
    /// Opens a `.cuhs` guide by reading ONLY the header, title, and 2-layer TOC.
    pub fn open(mut source: S) -> Result<Self, ReaderError<S::Error>> {
        let mut hbuf = [0u8; HEADER_SIZE];
        source.read_at(0, &mut hbuf).map_err(ReaderError::Io)?;
        let header = CuhsHeader::from_bytes(&hbuf).ok_or(ReaderError::InvalidHeader)?;

        let title = read_pool_string(&mut source, header.string_pool_offset, header.title_offset)
            .map_err(ReaderError::Io)?;

        let mut toc = Vec::with_capacity(header.toc_count as usize);
        let mut tbuf = [0u8; TOC_ENTRY_SIZE];
        for i in 0..header.toc_count {
            let off = header.toc_offset + i * (TOC_ENTRY_SIZE as u32);
            source.read_at(off, &mut tbuf).map_err(ReaderError::Io)?;
            let raw = TocEntry::from_bytes(&tbuf).ok_or(ReaderError::InvalidHeader)?;
            let entry_title =
                read_pool_string(&mut source, header.string_pool_offset, raw.title_offset)
                    .map_err(ReaderError::Io)?;
            toc.push(TocItem {
                depth: raw.depth,
                node_index: raw.node_index,
                title: entry_title,
                child_count: raw.child_count,
            });
        }

        Ok(Self {
            source,
            header,
            title,
            toc,
        })
    }

    pub fn read_node(&mut self, node_index: u32) -> Result<NodeItem, ReaderError<S::Error>> {
        if node_index >= self.header.node_count {
            return Err(ReaderError::OutOfBounds);
        }
        let off = self.header.node_offset + node_index * (NODE_SIZE as u32);
        let mut nbuf = [0u8; NODE_SIZE];
        self.source.read_at(off, &mut nbuf).map_err(ReaderError::Io)?;
        let rec = NodeRecord::from_bytes(&nbuf).ok_or(ReaderError::InvalidHeader)?;
        let label = read_pool_string(
            &mut self.source,
            self.header.string_pool_offset,
            rec.label_offset,
        )
        .map_err(ReaderError::Io)?;

        Ok(NodeItem {
            node_index,
            parent_index: rec.parent_index,
            first_child_index: rec.first_child_index,
            child_count: rec.child_count,
            node_type: rec.node_type,
            label,
            payload_offset: rec.payload_offset,
        })
    }

    /// Reads direct children of `parent_index` in one contiguous slice seek.
    pub fn read_children(&mut self, parent_index: u32) -> Result<Vec<NodeItem>, ReaderError<S::Error>> {
        let parent = self.read_node(parent_index)?;
        if parent.first_child_index == NO_INDEX || parent.child_count == 0 {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(parent.child_count as usize);
        for i in 0..(parent.child_count as u32) {
            out.push(self.read_node(parent.first_child_index + i)?);
        }
        Ok(out)
    }

    /// Reads progressive hint or text lines for a leaf node on demand.
    pub fn read_lines(&mut self, node: &NodeItem) -> Result<Vec<String>, ReaderError<S::Error>> {
        if node.payload_offset == NO_INDEX {
            return Ok(Vec::new());
        }
        let mut pos = self.header.string_pool_offset + node.payload_offset;
        let mut count_buf = [0u8; 2];
        self.source.read_at(pos, &mut count_buf).map_err(ReaderError::Io)?;
        pos += 2;
        let count = u16::from_le_bytes(count_buf) as usize;
        let mut lines = Vec::with_capacity(count);
        for _ in 0..count {
            let mut len_buf = [0u8; 2];
            self.source.read_at(pos, &mut len_buf).map_err(ReaderError::Io)?;
            pos += 2;
            let len = u16::from_le_bytes(len_buf) as usize;
            let mut str_buf = vec![0u8; len];
            self.source.read_at(pos, &mut str_buf).map_err(ReaderError::Io)?;
            pos += len as u32;
            lines.push(String::from_utf8_lossy(&str_buf).into_owned());
        }
        Ok(lines)
    }
}

fn read_pool_string<S: CuhsReadSource>(
    source: &mut S,
    pool_offset: u32,
    rel_offset: u32,
) -> Result<String, S::Error> {
    let pos = pool_offset + rel_offset;
    let mut len_buf = [0u8; 2];
    source.read_at(pos, &mut len_buf)?;
    let len = u16::from_le_bytes(len_buf) as usize;
    let mut buf = vec![0u8; len];
    source.read_at(pos + 2, &mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Manages active TOC / Tree / Hint navigation state across desktop & handheld UIs.
#[derive(Debug, Clone)]
pub struct ReaderSession {
    pub current_node: u32,
    pub cursor: usize,
    pub breadcrumbs: Vec<u32>,
    pub revealed_hints: usize,
}

impl Default for ReaderSession {
    fn default() -> Self {
        Self {
            current_node: 0,
            cursor: 0,
            breadcrumbs: Vec::new(),
            revealed_hints: 1,
        }
    }
}

impl ReaderSession {
    pub fn jump_to_node(&mut self, node_index: u32) {
        self.breadcrumbs.clear();
        self.breadcrumbs.push(0);
        self.current_node = node_index;
        self.cursor = 0;
        self.revealed_hints = 1;
    }

    pub fn enter_node(&mut self, child_index: u32) {
        self.breadcrumbs.push(self.current_node);
        self.current_node = child_index;
        self.cursor = 0;
        self.revealed_hints = 1;
    }

    pub fn go_back(&mut self) -> bool {
        if let Some(prev) = self.breadcrumbs.pop() {
            self.current_node = prev;
            self.cursor = 0;
            self.revealed_hints = 1;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sample_user_guide_opens_and_reads_all_hints() {
        let bytes = include_bytes!("../../../samples/cuhs-user-guide.cuhs");
        let mut doc = CuhsDocument::open(SliceSource(bytes)).expect("sample guide should open");
        assert_eq!(doc.title, "CUHS Reader - Quick Start Guide");
        assert_eq!(doc.toc.len(), 4);
        let mut total_items = 0usize;
        let mut total_lines = 0usize;
        for entry in doc.toc.clone() {
            let children = doc
                .read_children(entry.node_index)
                .expect("section children should read");
            assert!(!children.is_empty());
            for child in children {
                let lines = doc.read_lines(&child).expect("hint lines should read");
                assert!(!lines.is_empty());
                total_items += 1;
                total_lines += lines.len();
            }
        }
        assert_eq!(total_items, 12);
        assert!(total_lines >= 30);
    }
}

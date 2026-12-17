#![no_std]

//! Binary layout definitions for Compact Universal Hint System (`.cuhs`) files.
//!
//! Layout (Little-Endian):
//!   1. `CuhsHeader`   (32 bytes)
//!   2. `TocEntry`     (16 bytes * toc_count)  — 2-layer TOC (depth 1 & 2)
//!   3. `NodeRecord`   (20 bytes * node_count) — flat tree in pre-order/level slices
//!   4. String & Payload Pool (variable UTF-8 + u16/u32 line tables)

pub const CUHS_MAGIC: [u8; 4] = *b"CUHS";
pub const CUHS_VERSION: u16 = 1;
pub const HEADER_SIZE: usize = 32;
pub const TOC_ENTRY_SIZE: usize = 16;
pub const NODE_SIZE: usize = 20;
pub const NO_INDEX: u32 = u32::MAX;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeType {
    Subject = 0,
    Hint = 1,
    Text = 2,
    Link = 3,
    Unsupported = 4,
}

impl NodeType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Subject,
            1 => Self::Hint,
            2 => Self::Text,
            3 => Self::Link,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuhsHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub flags: u16,
    pub toc_count: u32,
    pub node_count: u32,
    pub toc_offset: u32,
    pub node_offset: u32,
    pub string_pool_offset: u32,
    pub title_offset: u32,
}

impl CuhsHeader {
    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut buf = [0u8; HEADER_SIZE];
        buf[0..4].copy_from_slice(&self.magic);
        buf[4..6].copy_from_slice(&self.version.to_le_bytes());
        buf[6..8].copy_from_slice(&self.flags.to_le_bytes());
        buf[8..12].copy_from_slice(&self.toc_count.to_le_bytes());
        buf[12..16].copy_from_slice(&self.node_count.to_le_bytes());
        buf[16..20].copy_from_slice(&self.toc_offset.to_le_bytes());
        buf[20..24].copy_from_slice(&self.node_offset.to_le_bytes());
        buf[24..28].copy_from_slice(&self.string_pool_offset.to_le_bytes());
        buf[28..32].copy_from_slice(&self.title_offset.to_le_bytes());
        buf
    }

    pub fn from_bytes(buf: &[u8]) -> Option<Self> {
        if buf.len() < HEADER_SIZE {
            return None;
        }
        let magic = [buf[0], buf[1], buf[2], buf[3]];
        if magic != CUHS_MAGIC {
            return None;
        }
        let version = u16::from_le_bytes([buf[4], buf[5]]);
        if version != CUHS_VERSION {
            return None;
        }
        Some(Self {
            magic,
            version,
            flags: u16::from_le_bytes([buf[6], buf[7]]),
            toc_count: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
            node_count: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            toc_offset: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
            node_offset: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            string_pool_offset: u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]),
            title_offset: u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TocEntry {
    pub depth: u8,
    pub node_index: u32,
    pub title_offset: u32,
    pub title_len: u16,
    pub child_count: u16,
}

impl TocEntry {
    pub fn to_bytes(&self) -> [u8; TOC_ENTRY_SIZE] {
        let mut buf = [0u8; TOC_ENTRY_SIZE];
        buf[0] = self.depth;
        buf[4..8].copy_from_slice(&self.node_index.to_le_bytes());
        buf[8..12].copy_from_slice(&self.title_offset.to_le_bytes());
        buf[12..14].copy_from_slice(&self.title_len.to_le_bytes());
        buf[14..16].copy_from_slice(&self.child_count.to_le_bytes());
        buf
    }

    pub fn from_bytes(buf: &[u8]) -> Option<Self> {
        if buf.len() < TOC_ENTRY_SIZE {
            return None;
        }
        Some(Self {
            depth: buf[0],
            node_index: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            title_offset: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
            title_len: u16::from_le_bytes([buf[12], buf[13]]),
            child_count: u16::from_le_bytes([buf[14], buf[15]]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeRecord {
    pub parent_index: u32,
    pub first_child_index: u32,
    pub child_count: u16,
    pub node_type: NodeType,
    pub flags: u8,
    pub label_offset: u32,
    pub payload_offset: u32,
}

impl NodeRecord {
    pub fn to_bytes(&self) -> [u8; NODE_SIZE] {
        let mut buf = [0u8; NODE_SIZE];
        buf[0..4].copy_from_slice(&self.parent_index.to_le_bytes());
        buf[4..8].copy_from_slice(&self.first_child_index.to_le_bytes());
        buf[8..10].copy_from_slice(&self.child_count.to_le_bytes());
        buf[10] = self.node_type as u8;
        buf[11] = self.flags;
        buf[12..16].copy_from_slice(&self.label_offset.to_le_bytes());
        buf[16..20].copy_from_slice(&self.payload_offset.to_le_bytes());
        buf
    }

    pub fn from_bytes(buf: &[u8]) -> Option<Self> {
        if buf.len() < NODE_SIZE {
            return None;
        }
        Some(Self {
            parent_index: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
            first_child_index: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            child_count: u16::from_le_bytes([buf[8], buf[9]]),
            node_type: NodeType::from_u8(buf[10]),
            flags: buf[11],
            label_offset: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            payload_offset: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
        })
    }
}

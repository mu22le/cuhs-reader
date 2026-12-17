use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

use ctru::prelude::*;
use cuhs_format::NodeType;
use cuhs_reader::{CuhsDocument, CuhsReadSource, ReaderSession};

#[cfg(feature = "on-device-convert")]
use cuhs_converter::{ConversionJob, ConversionPhase};

const GUIDES_DIR: &str = "sdmc:/3ds/cuhs-reader/guides";

struct DsFileSource(File);

impl CuhsReadSource for DsFileSource {
    type Error = io::Error;

    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.0.seek(SeekFrom::Start(offset as u64))?;
        self.0.read_exact(buf)
    }
}

#[derive(Clone)]
struct SdEntry {
    name: String,
    path: PathBuf,
    is_uhs: bool,
}

fn scan_sd_guides() -> Vec<SdEntry> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(GUIDES_DIR) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".cuhs") {
                out.push(SdEntry {
                    name,
                    path,
                    is_uhs: false,
                });
            } else if lower.ends_with(".uhs") {
                out.push(SdEntry {
                    name,
                    path,
                    is_uhs: true,
                });
            }
        }
    }
    out
}

enum DsScreen {
    Chooser {
        entries: Vec<SdEntry>,
        cursor: usize,
    },
    #[cfg(feature = "on-device-convert")]
    ConfirmConvert {
        entry: SdEntry,
    },
    #[cfg(feature = "on-device-convert")]
    Converting {
        entry: SdEntry,
        job: ConversionJob,
    },
    Reader {
        doc: CuhsDocument<DsFileSource>,
        session: ReaderSession,
        in_toc: bool,
        in_hint: bool,
    },
}

fn main() {
    let gfx = Gfx::new().expect("Couldn't obtain GFX controller");
    let mut hid = Hid::new().expect("Couldn't obtain HID controller");
    let apt = Apt::new().expect("Couldn't obtain APT controller");
    let top_console = Console::new(gfx.top_screen.borrow_mut());
    let bottom_console = Console::new(gfx.bottom_screen.borrow_mut());

    let mut state = DsScreen::Chooser {
        entries: scan_sd_guides(),
        cursor: 0,
    };

    while apt.main_loop() {
        hid.scan_input();
        let down = hid.keys_down();
        if down.contains(KeyPad::START) {
            break;
        }

        match &mut state {
            DsScreen::Chooser { entries, cursor } => {
                bottom_console.select();
                println!("\x1b[2JCUHS 3DS — Guides ({})\n", GUIDES_DIR);
                for (i, e) in entries.iter().enumerate() {
                    let mark = if i == *cursor { ">" } else { " " };
                    let tag = if e.is_uhs { "[UHS]" } else { "[CUHS]" };
                    println!("{} {} {}", mark, tag, e.name);
                }
                top_console.select();
                println!("\x1b[2J[A] Open  [X] Refresh  [Start] Exit");

                if down.contains(KeyPad::DPAD_UP) && *cursor > 0 {
                    *cursor -= 1;
                } else if down.contains(KeyPad::DPAD_DOWN) && *cursor + 1 < entries.len() {
                    *cursor += 1;
                } else if down.contains(KeyPad::X) {
                    *entries = scan_sd_guides();
                    *cursor = 0;
                } else if down.contains(KeyPad::A) {
                    if let Some(sel) = entries.get(*cursor).cloned() {
                        if sel.is_uhs {
                            #[cfg(feature = "on-device-convert")]
                            {
                                state = DsScreen::ConfirmConvert { entry: sel };
                            }
                        } else if let Ok(f) = File::open(&sel.path) {
                            if let Ok(doc) = CuhsDocument::open(DsFileSource(f)) {
                                state = DsScreen::Reader {
                                    doc,
                                    session: ReaderSession::default(),
                                    in_toc: true,
                                    in_hint: false,
                                };
                            }
                        }
                    }
                }
            }

            #[cfg(feature = "on-device-convert")]
            DsScreen::ConfirmConvert { entry } => {
                top_console.select();
                println!(
                    "\x1b[2JConvert '{}' to .cuhs?\n\n[A] Confirm Convert\n[B] Cancel",
                    entry.name
                );
                if down.contains(KeyPad::A) {
                    if let Ok(raw) = fs::read(&entry.path) {
                        state = DsScreen::Converting {
                            entry: entry.clone(),
                            job: ConversionJob::new(&raw),
                        };
                    }
                } else if down.contains(KeyPad::B) {
                    state = DsScreen::Chooser {
                        entries: scan_sd_guides(),
                        cursor: 0,
                    };
                }
            }

            #[cfg(feature = "on-device-convert")]
            DsScreen::Converting { entry, job } => {
                let progress = job.step(128);
                top_console.select();
                println!("\x1b[2JConverting '{}'...\nProgress: {}%", entry.name, progress.percent);

                if down.contains(KeyPad::B) {
                    state = DsScreen::Chooser {
                        entries: scan_sd_guides(),
                        cursor: 0,
                    };
                } else if progress.phase == ConversionPhase::Done {
                    let out_path = entry.path.with_extension("cuhs");
                    let done = std::mem::replace(job, ConversionJob::new(&[]));
                    let _ = fs::write(&out_path, done.take_output());
                    if let Ok(f) = File::open(&out_path) {
                        if let Ok(doc) = CuhsDocument::open(DsFileSource(f)) {
                            state = DsScreen::Reader {
                                doc,
                                session: ReaderSession::default(),
                                in_toc: true,
                                in_hint: false,
                            };
                        }
                    }
                }
            }

            DsScreen::Reader {
                doc,
                session,
                in_toc,
                in_hint,
            } => {
                // Bottom screen: 2-Layer TOC / Tree navigation
                bottom_console.select();
                if *in_toc {
                    println!("\x1b[2J{} — Table of Contents\n", doc.title);
                    for (i, item) in doc.toc.iter().enumerate() {
                        let mark = if i == session.cursor { ">" } else { " " };
                        let indent = if item.depth == 2 { "  └─ " } else { "" };
                        println!("{} {}{}", mark, indent, item.title);
                    }
                } else {
                    let children = doc.read_children(session.current_node).unwrap_or_default();
                    println!("\x1b[2JTree ({} items)\n", children.len());
                    for (i, ch) in children.iter().enumerate() {
                        let mark = if i == session.cursor { ">" } else { " " };
                        println!("{} {}", mark, ch.label);
                    }
                }

                // Top screen: Progressive hint display
                top_console.select();
                if *in_hint {
                    if let Ok(node) = doc.read_node(session.current_node) {
                        let lines = doc.read_lines(&node).unwrap_or_default();
                        println!("\x1b[2J{}\n", node.label);
                        for (i, line) in lines.iter().take(session.revealed_hints).enumerate() {
                            println!("Hint {}/{}: {}\n", i + 1, lines.len(), line);
                        }
                    }
                } else {
                    println!("\x1b[2J[A] Open/Reveal  [B] Back  [Select] Index");
                }

                if *in_toc {
                    if down.contains(KeyPad::DPAD_UP) && session.cursor > 0 {
                        session.cursor -= 1;
                    } else if down.contains(KeyPad::DPAD_DOWN)
                        && session.cursor + 1 < doc.toc.len()
                    {
                        session.cursor += 1;
                    } else if down.contains(KeyPad::A) {
                        if let Some(entry) = doc.toc.get(session.cursor) {
                            session.jump_to_node(entry.node_index);
                        } else {
                            *session = ReaderSession::default();
                        }
                        *in_toc = false;
                    } else if down.contains(KeyPad::B) {
                        state = DsScreen::Chooser {
                            entries: scan_sd_guides(),
                            cursor: 0,
                        };
                    }
                } else if *in_hint {
                    if down.contains(KeyPad::A) {
                        if let Ok(node) = doc.read_node(session.current_node) {
                            let total = doc.read_lines(&node).map(|l| l.len()).unwrap_or(0);
                            if session.revealed_hints < total {
                                session.revealed_hints += 1;
                            }
                        }
                    } else if down.contains(KeyPad::B) {
                        session.go_back();
                        *in_hint = false;
                    }
                } else {
                    let children = doc.read_children(session.current_node).unwrap_or_default();
                    if down.contains(KeyPad::DPAD_UP) && session.cursor > 0 {
                        session.cursor -= 1;
                    } else if down.contains(KeyPad::DPAD_DOWN)
                        && session.cursor + 1 < children.len()
                    {
                        session.cursor += 1;
                    } else if down.contains(KeyPad::SELECT) {
                        session.cursor = 0;
                        *in_toc = true;
                    } else if down.contains(KeyPad::A) {
                        if let Some(child) = children.get(session.cursor) {
                            session.enter_node(child.node_index);
                            *in_hint = matches!(child.node_type, NodeType::Hint | NodeType::Text);
                        }
                    } else if down.contains(KeyPad::B) && !session.go_back() {
                        *in_toc = true;
                    }
                }
            }
        }

        gfx.wait_for_vblank();
    }
}

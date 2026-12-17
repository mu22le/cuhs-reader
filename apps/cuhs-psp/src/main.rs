#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;

use cuhs_format::NodeType;
use cuhs_reader::{CuhsDocument, CuhsReadSource, ReaderSession};
use psp::sys::{
    sceCtrlPeekBufferPositive, sceDisplayWaitVblankStart, sceIoClose, sceIoDclose, sceIoDopen,
    sceIoDread, sceIoLseek, sceIoOpen, sceIoRead, sceIoWrite, sceUtilityGetSystemParamInt,
    CtrlButtons, IoOpenFlags, IoWhence, SceCtrlData, SceIoDirent, SystemParamId,
};

#[cfg(feature = "on-device-convert")]
use cuhs_converter::{ConversionJob, ConversionPhase};

psp::module!("cuhs_psp", 1, 0);

const GUIDES_DIR: &[u8] = b"ms0:/PSP/GAME/UHSReader/guides\0";

#[derive(Clone, Copy, PartialEq, Eq)]
struct ButtonScheme {
    confirm: CtrlButtons,
    cancel: CtrlButtons,
    confirm_label: &'static str,
    cancel_label: &'static str,
}

fn query_system_button_scheme() -> ButtonScheme {
    let mut val: i32 = 1; // Default US/EU: Cross confirms
    unsafe {
        // SystemParamId::Unknown corresponds to parameter ID 9 (BUTTON_ASSIGN)
        let _ = sceUtilityGetSystemParamInt(SystemParamId::Unknown, &mut val);
    }
    if val == 0 {
        // JP / Asia: Circle confirms, Cross cancels
        ButtonScheme {
            confirm: CtrlButtons::CIRCLE,
            cancel: CtrlButtons::CROSS,
            confirm_label: "O",
            cancel_label: "X",
        }
    } else {
        ButtonScheme {
            confirm: CtrlButtons::CROSS,
            cancel: CtrlButtons::CIRCLE,
            confirm_label: "X",
            cancel_label: "O",
        }
    }
}

struct PspFileSource {
    fd: psp::sys::SceUid,
}

impl PspFileSource {
    fn open(path_nul: &[u8]) -> Option<Self> {
        let fd = unsafe { sceIoOpen(path_nul.as_ptr(), IoOpenFlags::RD_ONLY, 0o777) };
        if fd.0 < 0 {
            None
        } else {
            Some(Self { fd })
        }
    }
}

impl Drop for PspFileSource {
    fn drop(&mut self) {
        unsafe {
            let _ = sceIoClose(self.fd);
        }
    }
}

impl CuhsReadSource for PspFileSource {
    type Error = i32;

    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Self::Error> {
        let pos = unsafe { sceIoLseek(self.fd, offset as i64, IoWhence::Set) };
        if pos < 0 {
            return Err(pos as i32);
        }
        let read = unsafe { sceIoRead(self.fd, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
        if read < 0 {
            Err(read)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone)]
struct FileChoice {
    name: String,
    is_uhs: bool,
}

fn ends_with_ignore_ascii_case(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

fn scan_guides_dir() -> Vec<FileChoice> {
    let mut items = Vec::new();
    let dir = unsafe { sceIoDopen(GUIDES_DIR.as_ptr()) };
    if dir.0 < 0 {
        return items;
    }
    let mut entry: SceIoDirent = unsafe { core::mem::zeroed() };
    while unsafe { sceIoDread(dir, &mut entry) } > 0 {
        let len = entry.d_name.iter().position(|&b| b == 0).unwrap_or(entry.d_name.len());
        if let Ok(name) = core::str::from_utf8(&entry.d_name[..len]) {
            if ends_with_ignore_ascii_case(name, ".cuhs") {
                items.push(FileChoice {
                    name: name.to_string(),
                    is_uhs: false,
                });
            } else if ends_with_ignore_ascii_case(name, ".uhs") {
                items.push(FileChoice {
                    name: name.to_string(),
                    is_uhs: true,
                });
            }
        }
    }
    unsafe {
        let _ = sceIoDclose(dir);
    }
    items
}

enum PspScreen {
    FileChooser {
        files: Vec<FileChoice>,
        cursor: usize,
    },
    #[cfg(feature = "on-device-convert")]
    ConfirmConvert {
        filename: String,
    },
    #[cfg(feature = "on-device-convert")]
    Converting {
        filename: String,
        job: ConversionJob,
    },
    Reading {
        doc: CuhsDocument<PspFileSource>,
        session: ReaderSession,
        in_toc: bool,
        in_hint: bool,
    },
}

fn psp_main() {
    psp::enable_home_button();
    psp::dprintln!("CUHS Reader for PSP initialized");
    let scheme = query_system_button_scheme();
    let mut screen = PspScreen::FileChooser {
        files: scan_guides_dir(),
        cursor: 0,
    };

    let mut prev_buttons = CtrlButtons::empty();

    loop {
        let mut pad = SceCtrlData::default();
        unsafe {
            sceCtrlPeekBufferPositive(&mut pad, 1);
            sceDisplayWaitVblankStart();
        }
        let pressed = pad.buttons & !prev_buttons;
        prev_buttons = pad.buttons;

        match &mut screen {
            PspScreen::FileChooser { files, cursor } => {
                psp::dprintln!("=== CUHS Guides (ms0:/PSP/GAME/UHSReader/guides) ===");
                for (i, f) in files.iter().enumerate() {
                    let mark = if i == *cursor { ">" } else { " " };
                    let tag = if f.is_uhs { "[UHS->Convert]" } else { "[CUHS]" };
                    psp::dprintln!("{} {} {}", mark, f.name, tag);
                }
                psp::dprintln!("[{}] Open  [{}] Refresh", scheme.confirm_label, scheme.cancel_label);

                if pressed.contains(CtrlButtons::UP) && *cursor > 0 {
                    *cursor -= 1;
                } else if pressed.contains(CtrlButtons::DOWN) && *cursor + 1 < files.len() {
                    *cursor += 1;
                } else if pressed.contains(scheme.confirm) {
                    if let Some(choice) = files.get(*cursor).cloned() {
                        if choice.is_uhs {
                            #[cfg(feature = "on-device-convert")]
                            {
                                screen = PspScreen::ConfirmConvert {
                                    filename: choice.name,
                                };
                            }
                        } else {
                            let path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", choice.name);
                            if let Some(src) = PspFileSource::open(path.as_bytes()) {
                                if let Ok(doc) = CuhsDocument::open(src) {
                                    screen = PspScreen::Reading {
                                        doc,
                                        session: ReaderSession::default(),
                                        in_toc: true,
                                        in_hint: false,
                                    };
                                }
                            }
                        }
                    }
                } else if pressed.contains(scheme.cancel) {
                    *files = scan_guides_dir();
                    *cursor = 0;
                }
            }

            #[cfg(feature = "on-device-convert")]
            PspScreen::ConfirmConvert { filename } => {
                psp::dprintln!("Convert '{}' to .cuhs on Memory Stick?", filename);
                psp::dprintln!(
                    "[{}] Confirm Convert   [{}] Cancel",
                    scheme.confirm_label,
                    scheme.cancel_label
                );

                if pressed.contains(scheme.confirm) {
                    let path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", filename);
                    if let Some(raw) = read_entire_psp_file(path.as_bytes()) {
                        screen = PspScreen::Converting {
                            filename: filename.clone(),
                            job: ConversionJob::new(&raw),
                        };
                    }
                } else if pressed.contains(scheme.cancel) {
                    screen = PspScreen::FileChooser {
                        files: scan_guides_dir(),
                        cursor: 0,
                    };
                }
            }

            #[cfg(feature = "on-device-convert")]
            PspScreen::Converting { filename, job } => {
                let progress = job.step(128);
                psp::dprintln!("Converting {}... {}%", filename, progress.percent);

                if pressed.contains(scheme.cancel) {
                    screen = PspScreen::FileChooser {
                        files: scan_guides_dir(),
                        cursor: 0,
                    };
                } else if progress.phase == ConversionPhase::Done {
                    let stem = if ends_with_ignore_ascii_case(filename, ".uhs") {
                        &filename[..filename.len() - 4]
                    } else {
                        filename.as_str()
                    };
                    let out_name = format!("{}.cuhs", stem);
                    let out_path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", out_name);
                    let mut job_done = core::mem::replace(job, ConversionJob::new(&[]));
                    let bytes = job_done.take_output();
                    write_entire_psp_file(out_path.as_bytes(), &bytes);
                    if let Some(src) = PspFileSource::open(out_path.as_bytes()) {
                        if let Ok(doc) = CuhsDocument::open(src) {
                            screen = PspScreen::Reading {
                                doc,
                                session: ReaderSession::default(),
                                in_toc: true,
                                in_hint: false,
                            };
                        }
                    }
                }
            }

            PspScreen::Reading {
                doc,
                session,
                in_toc,
                in_hint,
            } => {
                if *in_toc {
                    psp::dprintln!("=== {} — Table of Contents ===", doc.title);
                    for (i, item) in doc.toc.iter().enumerate() {
                        let mark = if i == session.cursor { ">" } else { " " };
                        let indent = if item.depth == 2 { "  └─ " } else { "" };
                        psp::dprintln!("{} {}{} ({})", mark, indent, item.title, item.child_count);
                    }
                    if pressed.contains(CtrlButtons::UP) && session.cursor > 0 {
                        session.cursor -= 1;
                    } else if pressed.contains(CtrlButtons::DOWN)
                        && session.cursor + 1 < doc.toc.len()
                    {
                        session.cursor += 1;
                    } else if pressed.contains(scheme.confirm) {
                        if let Some(item) = doc.toc.get(session.cursor) {
                            session.jump_to_node(item.node_index);
                        } else {
                            *session = ReaderSession::default();
                        }
                        *in_toc = false;
                    } else if pressed.contains(scheme.cancel) {
                        screen = PspScreen::FileChooser {
                            files: scan_guides_dir(),
                            cursor: 0,
                        };
                    }
                } else if *in_hint {
                    if pressed.contains(scheme.confirm) {
                        if let Ok(node) = doc.read_node(session.current_node) {
                            let total = doc.read_lines(&node).map(|v| v.len()).unwrap_or(0);
                            if session.revealed_hints < total {
                                session.revealed_hints += 1;
                            }
                        }
                    } else if pressed.contains(scheme.cancel) {
                        session.go_back();
                        *in_hint = false;
                    }
                } else {
                    let children = doc.read_children(session.current_node).unwrap_or_default();
                    if pressed.contains(CtrlButtons::UP) && session.cursor > 0 {
                        session.cursor -= 1;
                    } else if pressed.contains(CtrlButtons::DOWN)
                        && session.cursor + 1 < children.len()
                    {
                        session.cursor += 1;
                    } else if pressed.contains(CtrlButtons::TRIANGLE) {
                        session.cursor = 0;
                        *in_toc = true;
                    } else if pressed.contains(scheme.confirm) {
                        if let Some(child) = children.get(session.cursor) {
                            session.enter_node(child.node_index);
                            *in_hint = matches!(child.node_type, NodeType::Hint | NodeType::Text);
                        }
                    } else if pressed.contains(scheme.cancel) && !session.go_back() {
                        *in_toc = true;
                    }
                }
            }
        }
    }
}

#[cfg(feature = "on-device-convert")]
fn read_entire_psp_file(path_nul: &[u8]) -> Option<Vec<u8>> {
    let fd = unsafe { sceIoOpen(path_nul.as_ptr(), IoOpenFlags::RD_ONLY, 0o777) };
    if fd.0 < 0 {
        return None;
    }
    let size = unsafe { sceIoLseek(fd, 0, IoWhence::End) };
    unsafe {
        let _ = sceIoLseek(fd, 0, IoWhence::Set);
    }
    if size <= 0 {
        unsafe {
            let _ = sceIoClose(fd);
        }
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let _ = unsafe { sceIoRead(fd, buf.as_mut_ptr() as *mut c_void, size as u32) };
    unsafe {
        let _ = sceIoClose(fd);
    }
    Some(buf)
}

#[cfg(feature = "on-device-convert")]
fn write_entire_psp_file(path_nul: &[u8], data: &[u8]) {
    let flags = IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC;
    let fd = unsafe { sceIoOpen(path_nul.as_ptr(), flags, 0o777) };
    if fd.0 >= 0 {
        unsafe {
            let _ = sceIoWrite(fd, data.as_ptr() as *const c_void, data.len());
            let _ = sceIoClose(fd);
        }
    }
}

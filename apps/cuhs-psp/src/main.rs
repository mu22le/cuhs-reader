#![no_std]
#![no_main]

extern crate alloc;

mod font;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;

use cuhs_format::NodeType;
use cuhs_reader::{CuhsDocument, CuhsReadSource, ReaderSession};
use psp::sys::{
    sceCtrlPeekBufferPositive, sceCtrlSetSamplingCycle, sceCtrlSetSamplingMode,
    sceDisplaySetFrameBuf, sceDisplaySetMode, sceDisplayWaitVblankStart, sceGeEdramGetAddr,
    sceIoClose, sceIoDclose, sceIoDopen, sceIoDread, sceIoLseek, sceIoMkdir, sceIoOpen, sceIoRead,
    sceIoWrite, sceUtilityGetSystemParamInt, CtrlButtons, CtrlMode, DisplayMode, DisplayPixelFormat,
    DisplaySetBufSync, IoOpenFlags, IoWhence, SceCtrlData, SceIoDirent, SystemParamId,
};

#[cfg(feature = "on-device-convert")]
use cuhs_converter::{ConversionJob, ConversionPhase};

psp::module!("cuhs_psp", 1, 0);

const SCREEN_W: usize = 480;
const SCREEN_H: usize = 272;
const STRIDE: usize = 512;
const FRAME_WORDS: usize = STRIDE * SCREEN_H;

const PARENT_DIR: &[u8] = b"ms0:/PSP/GAME/UHSReader\0";
const GUIDES_DIR: &[u8] = b"ms0:/PSP/GAME/UHSReader/guides\0";

const fn abgr(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

const COL_BG: u32 = abgr(16, 18, 24);
const COL_HEADER: u32 = abgr(148, 32, 32);
const COL_FOOTER: u32 = abgr(24, 28, 38);
const COL_PANEL: u32 = abgr(26, 30, 40);
const COL_BORDER: u32 = abgr(64, 72, 92);
const COL_SEL_BG: u32 = abgr(46, 74, 128);
const COL_TEXT: u32 = abgr(238, 241, 248);
const COL_MUTED: u32 = abgr(152, 162, 184);
const COL_ACCENT: u32 = abgr(244, 196, 84);
const COL_GREEN: u32 = abgr(92, 214, 141);
const COL_ERROR: u32 = abgr(242, 108, 108);

struct PspDisplay {
    base: *mut u32,
    back_idx: usize,
}

impl PspDisplay {
    fn new() -> Self {
        unsafe {
            // Uncached EDRAM address (0x4000_0000 bypasses CPU data cache cleanly).
            let raw = (0x4000_0000u32 | sceGeEdramGetAddr() as u32) as *mut u32;
            sceDisplaySetMode(DisplayMode::Lcd, SCREEN_W, SCREEN_H);
            let mut disp = Self {
                base: raw,
                back_idx: 0,
            };
            disp.clear(COL_BG);
            disp.present();
            disp
        }
    }

    fn back_ptr(&self) -> *mut u32 {
        unsafe { self.base.add(self.back_idx * FRAME_WORDS) }
    }

    fn clear(&mut self, color: u32) {
        let ptr = self.back_ptr();
        unsafe {
            for y in 0..SCREEN_H {
                let row = ptr.add(y * STRIDE);
                for x in 0..SCREEN_W {
                    *row.add(x) = color;
                }
            }
        }
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        let x2 = (x + w).min(SCREEN_W);
        let y2 = (y + h).min(SCREEN_H);
        let ptr = self.back_ptr();
        unsafe {
            for py in y..y2 {
                let row = ptr.add(py * STRIDE);
                for px in x..x2 {
                    *row.add(px) = color;
                }
            }
        }
    }

    fn draw_rect_outline(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    fn draw_char(&mut self, x: usize, y: usize, ch: u8, color: u32) {
        if x + font::GLYPH_WIDTH > SCREEN_W || y + font::GLYPH_HEIGHT > SCREEN_H {
            return;
        }
        let bits = font::glyph(ch);
        let ptr = self.back_ptr();
        unsafe {
            for (cx, &col_bits) in bits.iter().enumerate() {
                for ry in 0..font::GLYPH_HEIGHT {
                    if (col_bits >> ry) & 1 != 0 {
                        *ptr.add((y + ry) * STRIDE + (x + cx)) = color;
                    }
                }
            }
        }
    }

    fn draw_str(&mut self, x: usize, y: usize, text: &str, color: u32) {
        let mut cx = x;
        for ch in text.chars() {
            if cx + font::CELL_WIDTH > SCREEN_W {
                break;
            }
            let b = if ch.is_ascii() && !ch.is_ascii_control() {
                ch as u8
            } else {
                b'?'
            };
            self.draw_char(cx, y, b, color);
            cx += font::CELL_WIDTH;
        }
    }

    fn draw_chrome(&mut self, title: &str, right_tag: &str, footer: &str) {
        self.clear(COL_BG);
        self.fill_rect(0, 0, SCREEN_W, 22, COL_HEADER);
        self.draw_str(8, 7, title, COL_TEXT);
        let tag_w = right_tag.len() * font::CELL_WIDTH;
        if tag_w + 16 < SCREEN_W {
            self.draw_str(SCREEN_W - tag_w - 8, 7, right_tag, COL_ACCENT);
        }
        self.fill_rect(0, SCREEN_H - 20, SCREEN_W, 20, COL_FOOTER);
        self.fill_rect(0, SCREEN_H - 20, SCREEN_W, 1, COL_BORDER);
        self.draw_str(8, SCREEN_H - 13, footer, COL_MUTED);
    }

    fn present(&mut self) {
        let ptr = self.back_ptr() as *const u8;
        unsafe {
            sceDisplaySetFrameBuf(
                ptr,
                STRIDE,
                DisplayPixelFormat::Psm8888,
                DisplaySetBufSync::NextFrame,
            );
            sceDisplayWaitVblankStart();
        }
        self.back_idx ^= 1;
    }
}

#[derive(Clone, Copy)]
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
        let mut total = 0usize;
        while total < buf.len() {
            let chunk = unsafe {
                sceIoRead(
                    self.fd,
                    buf[total..].as_mut_ptr() as *mut c_void,
                    (buf.len() - total) as u32,
                )
            };
            if chunk < 0 {
                return Err(chunk);
            }
            if chunk == 0 {
                return Err(-1);
            }
            total += chunk as usize;
        }
        Ok(())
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
        let len = entry
            .d_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(entry.d_name.len());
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
        entry = unsafe { core::mem::zeroed() };
    }
    unsafe {
        let _ = sceIoDclose(dir);
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items
}

fn wrap_lines(text: &str, max_cols: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let mut current = String::new();
        for word in raw_line.split_whitespace() {
            if current.is_empty() {
                if word.len() <= max_cols {
                    current.push_str(word);
                } else {
                    for chunk in word.as_bytes().chunks(max_cols) {
                        if let Ok(s) = core::str::from_utf8(chunk) {
                            out.push(s.to_string());
                        }
                    }
                }
            } else if current.len() + 1 + word.len() <= max_cols {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(current);
                current = word.to_string();
            }
        }
        if !current.is_empty() || raw_line.is_empty() {
            out.push(current);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn truncate_ascii(s: &str, max_chars: usize) -> String {
    if s.len() <= max_chars {
        s.to_string()
    } else if max_chars > 3 {
        format!("{}...", &s[..max_chars - 3])
    } else {
        s[..max_chars].to_string()
    }
}

enum PspScreen {
    FileChooser {
        files: Vec<FileChoice>,
        cursor: usize,
        scroll: usize,
        status: Option<String>,
    },
    #[cfg(feature = "on-device-convert")]
    ConfirmConvert { filename: String },
    #[cfg(feature = "on-device-convert")]
    Converting {
        filename: String,
        job: ConversionJob,
        last_percent: u8,
    },
    Reading {
        doc: CuhsDocument<PspFileSource>,
        session: ReaderSession,
        in_toc: bool,
        in_hint: bool,
        scroll: usize,
    },
}

fn psp_main() {
    psp::enable_home_button();
    unsafe {
        sceCtrlSetSamplingCycle(0);
        sceCtrlSetSamplingMode(CtrlMode::Digital);
        let _ = sceIoMkdir(PARENT_DIR.as_ptr(), 0o777);
        let _ = sceIoMkdir(GUIDES_DIR.as_ptr(), 0o777);
    }

    let mut display = PspDisplay::new();
    let scheme = query_system_button_scheme();
    let mut screen = PspScreen::FileChooser {
        files: scan_guides_dir(),
        cursor: 0,
        scroll: 0,
        status: None,
    };

    let mut prev_bits: u32 = 0;
    let mut hold_dir: i8 = 0;
    let mut hold_frames: u16 = 0;
    let mut dirty = true;

    loop {
        if dirty {
            render_screen(&mut display, &mut screen, scheme);
            display.present();
            dirty = false;
        } else {
            unsafe {
                sceDisplayWaitVblankStart();
            }
        }

        let mut pad = SceCtrlData::default();
        unsafe {
            sceCtrlPeekBufferPositive(&mut pad, 1);
        }
        let bits = pad.buttons.bits();
        let pressed_bits = bits & !prev_bits;
        prev_bits = bits;

        let up_held = (bits & CtrlButtons::UP.bits()) != 0;
        let down_held = (bits & CtrlButtons::DOWN.bits()) != 0;
        let mut nav_up = (pressed_bits & CtrlButtons::UP.bits()) != 0;
        let mut nav_down = (pressed_bits & CtrlButtons::DOWN.bits()) != 0;

        if up_held && !down_held {
            if hold_dir == -1 {
                hold_frames = hold_frames.saturating_add(1);
                if hold_frames > 18 && hold_frames % 4 == 0 {
                    nav_up = true;
                }
            } else {
                hold_dir = -1;
                hold_frames = 0;
            }
        } else if down_held && !up_held {
            if hold_dir == 1 {
                hold_frames = hold_frames.saturating_add(1);
                if hold_frames > 18 && hold_frames % 4 == 0 {
                    nav_down = true;
                }
            } else {
                hold_dir = 1;
                hold_frames = 0;
            }
        } else {
            hold_dir = 0;
            hold_frames = 0;
        }

        let confirm_pressed = (pressed_bits & scheme.confirm.bits()) != 0;
        let cancel_pressed = (pressed_bits & scheme.cancel.bits()) != 0;
        let triangle_pressed = (pressed_bits & CtrlButtons::TRIANGLE.bits()) != 0;

        match &mut screen {
            PspScreen::FileChooser {
                files,
                cursor,
                scroll,
                status,
            } => {
                const VISIBLE: usize = 17;
                if nav_up && *cursor > 0 {
                    *cursor -= 1;
                    if *cursor < *scroll {
                        *scroll = *cursor;
                    }
                    dirty = true;
                } else if nav_down && *cursor + 1 < files.len() {
                    *cursor += 1;
                    if *cursor >= *scroll + VISIBLE {
                        *scroll = *cursor + 1 - VISIBLE;
                    }
                    dirty = true;
                } else if cancel_pressed {
                    *files = scan_guides_dir();
                    *cursor = 0;
                    *scroll = 0;
                    *status = Some(format!("Rescanned guides ({} found)", files.len()));
                    dirty = true;
                } else if confirm_pressed {
                    if let Some(choice) = files.get(*cursor).cloned() {
                        if choice.is_uhs {
                            #[cfg(feature = "on-device-convert")]
                            {
                                screen = PspScreen::ConfirmConvert {
                                    filename: choice.name,
                                };
                                dirty = true;
                            }
                        } else {
                            let path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", choice.name);
                            match PspFileSource::open(path.as_bytes()) {
                                Some(src) => match CuhsDocument::open(src) {
                                    Ok(doc) => {
                                        screen = PspScreen::Reading {
                                            doc,
                                            session: ReaderSession::default(),
                                            in_toc: true,
                                            in_hint: false,
                                            scroll: 0,
                                        };
                                        dirty = true;
                                    }
                                    Err(_) => {
                                        *status = Some(format!("Invalid .cuhs file: {}", choice.name));
                                        dirty = true;
                                    }
                                },
                                None => {
                                    *status = Some(format!("Failed to open {}", choice.name));
                                    dirty = true;
                                }
                            }
                        }
                    }
                }
            }

            #[cfg(feature = "on-device-convert")]
            PspScreen::ConfirmConvert { filename } => {
                if confirm_pressed {
                    let path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", filename);
                    if let Some(raw) = read_entire_psp_file(path.as_bytes()) {
                        screen = PspScreen::Converting {
                            filename: filename.clone(),
                            job: ConversionJob::from_vec(raw),
                            last_percent: 255,
                        };
                    } else {
                        screen = PspScreen::FileChooser {
                            files: scan_guides_dir(),
                            cursor: 0,
                            scroll: 0,
                            status: Some(format!("Could not read {}", filename)),
                        };
                    }
                    dirty = true;
                } else if cancel_pressed {
                    screen = PspScreen::FileChooser {
                        files: scan_guides_dir(),
                        cursor: 0,
                        scroll: 0,
                        status: None,
                    };
                    dirty = true;
                }
            }

            #[cfg(feature = "on-device-convert")]
            PspScreen::Converting {
                filename,
                job,
                last_percent,
            } => {
                let progress = job.step(128);
                if progress.percent != *last_percent {
                    *last_percent = progress.percent;
                    dirty = true;
                }

                if cancel_pressed {
                    screen = PspScreen::FileChooser {
                        files: scan_guides_dir(),
                        cursor: 0,
                        scroll: 0,
                        status: Some("Conversion cancelled".to_string()),
                    };
                    dirty = true;
                } else if progress.phase == ConversionPhase::Failed {
                    let msg = job
                        .error()
                        .map(|e| format!("Convert error: {}", e))
                        .unwrap_or_else(|| format!("Failed to convert {}", filename));
                    screen = PspScreen::FileChooser {
                        files: scan_guides_dir(),
                        cursor: 0,
                        scroll: 0,
                        status: Some(msg),
                    };
                    dirty = true;
                } else if progress.phase == ConversionPhase::Done {
                    let stem = if ends_with_ignore_ascii_case(filename, ".uhs") {
                        &filename[..filename.len() - 4]
                    } else {
                        filename.as_str()
                    };
                    let out_name = format!("{}.cuhs", stem);
                    let out_path = format!("ms0:/PSP/GAME/UHSReader/guides/{}\0", out_name);
                    let warn_count = job.warnings().len();
                    let job_done = core::mem::replace(job, ConversionJob::empty());
                    let bytes = job_done.take_output();
                    if !write_entire_psp_file(out_path.as_bytes(), &bytes) {
                        screen = PspScreen::FileChooser {
                            files: scan_guides_dir(),
                            cursor: 0,
                            scroll: 0,
                            status: Some(format!("Failed writing {}", out_name)),
                        };
                    } else if let Some(src) = PspFileSource::open(out_path.as_bytes()) {
                        match CuhsDocument::open(src) {
                            Ok(doc) => {
                                let _ = warn_count;
                                screen = PspScreen::Reading {
                                    doc,
                                    session: ReaderSession::default(),
                                    in_toc: true,
                                    in_hint: false,
                                    scroll: 0,
                                };
                            }
                            Err(_) => {
                                screen = PspScreen::FileChooser {
                                    files: scan_guides_dir(),
                                    cursor: 0,
                                    scroll: 0,
                                    status: Some(format!("Saved {}, open failed", out_name)),
                                };
                            }
                        }
                    }
                    dirty = true;
                }
            }

            PspScreen::Reading {
                doc,
                session,
                in_toc,
                in_hint,
                scroll,
            } => {
                const VISIBLE: usize = 18;
                if *in_toc {
                    if nav_up && session.cursor > 0 {
                        session.cursor -= 1;
                        if session.cursor < *scroll {
                            *scroll = session.cursor;
                        }
                        dirty = true;
                    } else if nav_down && session.cursor + 1 < doc.toc.len() {
                        session.cursor += 1;
                        if session.cursor >= *scroll + VISIBLE {
                            *scroll = session.cursor + 1 - VISIBLE;
                        }
                        dirty = true;
                    } else if confirm_pressed {
                        if let Some(item) = doc.toc.get(session.cursor) {
                            let target = item.node_index;
                            session.jump_to_node(target);
                            let is_leaf = doc
                                .read_node(target)
                                .map(|n| matches!(n.node_type, NodeType::Hint | NodeType::Text))
                                .unwrap_or(false);
                            *in_toc = false;
                            *in_hint = is_leaf;
                            *scroll = 0;
                            dirty = true;
                        }
                    } else if cancel_pressed {
                        screen = PspScreen::FileChooser {
                            files: scan_guides_dir(),
                            cursor: 0,
                            scroll: 0,
                            status: None,
                        };
                        dirty = true;
                    }
                } else if *in_hint {
                    if nav_up && *scroll > 0 {
                        *scroll -= 1;
                        dirty = true;
                    } else if nav_down {
                        *scroll += 1;
                        dirty = true;
                    } else if confirm_pressed {
                        if let Ok(node) = doc.read_node(session.current_node) {
                            let total = doc.read_lines(&node).map(|v| v.len()).unwrap_or(0);
                            if session.revealed_hints < total {
                                session.revealed_hints += 1;
                                dirty = true;
                            }
                        }
                    } else if triangle_pressed {
                        session.cursor = 0;
                        *in_hint = false;
                        *in_toc = true;
                        *scroll = 0;
                        dirty = true;
                    } else if cancel_pressed {
                        session.go_back();
                        *in_hint = false;
                        *scroll = 0;
                        dirty = true;
                    }
                } else {
                    let children = doc.read_children(session.current_node).unwrap_or_default();
                    if nav_up && session.cursor > 0 {
                        session.cursor -= 1;
                        if session.cursor < *scroll {
                            *scroll = session.cursor;
                        }
                        dirty = true;
                    } else if nav_down && session.cursor + 1 < children.len() {
                        session.cursor += 1;
                        if session.cursor >= *scroll + VISIBLE {
                            *scroll = session.cursor + 1 - VISIBLE;
                        }
                        dirty = true;
                    } else if triangle_pressed {
                        session.cursor = 0;
                        *in_toc = true;
                        *scroll = 0;
                        dirty = true;
                    } else if confirm_pressed {
                        if let Some(child) = children.get(session.cursor) {
                            session.enter_node(child.node_index);
                            *in_hint = matches!(child.node_type, NodeType::Hint | NodeType::Text);
                            *scroll = 0;
                            dirty = true;
                        }
                    } else if cancel_pressed {
                        if !session.go_back() {
                            *in_toc = true;
                        }
                        *scroll = 0;
                        dirty = true;
                    }
                }
            }
        }
    }
}

fn render_screen(display: &mut PspDisplay, screen: &mut PspScreen, scheme: ButtonScheme) {
    match screen {
        PspScreen::FileChooser {
            files,
            cursor,
            scroll,
            status,
        } => {
            let footer = format!(
                "[{}] Open   [{}] Refresh   [HOME] Exit",
                scheme.confirm_label, scheme.cancel_label
            );
            display.draw_chrome("CUHS Reader for PSP", "ms0:/.../guides", &footer);

            if let Some(msg) = status {
                display.fill_rect(8, 28, SCREEN_W - 16, 16, COL_PANEL);
                display.draw_rect_outline(8, 28, SCREEN_W - 16, 16, COL_BORDER);
                display.draw_str(14, 33, &truncate_ascii(msg, 74), COL_ACCENT);
            }

            if files.is_empty() {
                display.fill_rect(24, 68, SCREEN_W - 48, 120, COL_PANEL);
                display.draw_rect_outline(24, 68, SCREEN_W - 48, 120, COL_BORDER);
                display.draw_str(40, 86, "No .cuhs or .uhs hint guides found.", COL_TEXT);
                display.draw_str(40, 108, "Copy guide files into:", COL_MUTED);
                display.draw_str(40, 124, "  ms0:/PSP/GAME/UHSReader/guides/", COL_ACCENT);
                display.draw_str(
                    40,
                    152,
                    &format!("Press [{}] to rescan folder.", scheme.cancel_label),
                    COL_MUTED,
                );
                return;
            }

            let start_y = if status.is_some() { 50 } else { 30 };
            const VISIBLE: usize = 17;
            for (row_idx, (idx, f)) in files.iter().enumerate().skip(*scroll).take(VISIBLE).enumerate() {
                let y = start_y + row_idx * 12;
                let selected = idx == *cursor;
                if selected {
                    display.fill_rect(8, y - 1, SCREEN_W - 16, 11, COL_SEL_BG);
                }
                let tag = if f.is_uhs { "[UHS] " } else { "[CUHS]" };
                let tag_col = if f.is_uhs { COL_ACCENT } else { COL_GREEN };
                display.draw_str(12, y + 1, tag, tag_col);
                display.draw_str(
                    54,
                    y + 1,
                    &truncate_ascii(&f.name, 68),
                    if selected { COL_TEXT } else { COL_MUTED },
                );
            }
        }

        #[cfg(feature = "on-device-convert")]
        PspScreen::ConfirmConvert { filename } => {
            let footer = format!(
                "[{}] Confirm Convert   [{}] Cancel",
                scheme.confirm_label, scheme.cancel_label
            );
            display.draw_chrome("CUHS Converter", "On-Device", &footer);
            display.fill_rect(32, 66, SCREEN_W - 64, 130, COL_PANEL);
            display.draw_rect_outline(32, 66, SCREEN_W - 64, 130, COL_BORDER);
            display.draw_str(48, 86, "Convert legacy .uhs file to .cuhs?", COL_TEXT);
            display.draw_str(48, 108, &truncate_ascii(filename, 60), COL_ACCENT);
            display.draw_str(
                48,
                130,
                "Writes compact .cuhs alongside the original file.",
                COL_MUTED,
            );
            display.draw_str(
                48,
                162,
                &format!(
                    "[{}] Start Conversion    [{}] Back",
                    scheme.confirm_label, scheme.cancel_label
                ),
                COL_GREEN,
            );
        }

        #[cfg(feature = "on-device-convert")]
        PspScreen::Converting {
            filename,
            last_percent,
            ..
        } => {
            let footer = format!("[{}] Cancel", scheme.cancel_label);
            display.draw_chrome("Converting to .cuhs", "Please Wait", &footer);
            display.fill_rect(36, 76, SCREEN_W - 72, 110, COL_PANEL);
            display.draw_rect_outline(36, 76, SCREEN_W - 72, 110, COL_BORDER);
            display.draw_str(52, 94, &truncate_ascii(filename, 58), COL_TEXT);

            let pct = (*last_percent).min(100) as usize;
            let bar_w = SCREEN_W - 104;
            let fill_w = (bar_w * pct) / 100;
            display.fill_rect(52, 124, bar_w, 16, COL_BG);
            display.draw_rect_outline(52, 124, bar_w, 16, COL_BORDER);
            if fill_w > 0 {
                display.fill_rect(53, 125, fill_w.saturating_sub(2), 14, COL_GREEN);
            }
            display.draw_str(52, 152, &format!("Progress: {}%", pct), COL_ACCENT);
        }

        PspScreen::Reading {
            doc,
            session,
            in_toc,
            in_hint,
            scroll,
        } => {
            let header_title = truncate_ascii(&doc.title, 54);
            if *in_toc {
                let footer = format!(
                    "[{}] Open Section   [{}] File List",
                    scheme.confirm_label, scheme.cancel_label
                );
                let count_tag = format!("TOC ({}/{})", session.cursor + 1, doc.toc.len().max(1));
                display.draw_chrome(&header_title, &count_tag, &footer);

                const VISIBLE: usize = 18;
                for (row_idx, (idx, item)) in doc.toc.iter().enumerate().skip(*scroll).take(VISIBLE).enumerate() {
                    let y = 30 + row_idx * 12;
                    let selected = idx == session.cursor;
                    if selected {
                        display.fill_rect(8, y - 1, SCREEN_W - 16, 11, COL_SEL_BG);
                    }
                    let line = if item.depth == 2 {
                        format!("  +- {} ({})", item.title, item.child_count)
                    } else {
                        format!("{} ({})", item.title, item.child_count)
                    };
                    let color = if selected {
                        COL_TEXT
                    } else if item.depth == 1 {
                        COL_ACCENT
                    } else {
                        COL_MUTED
                    };
                    display.draw_str(12, y + 1, &truncate_ascii(&line, 74), color);
                }
            } else if *in_hint {
                let node = doc.read_node(session.current_node).ok();
                let (label, lines) = match node {
                    Some(n) => {
                        let l = doc.read_lines(&n).unwrap_or_default();
                        (n.label, l)
                    }
                    None => (String::from("Hint"), Vec::new()),
                };

                let shown = session.revealed_hints.min(lines.len());
                let footer = if shown < lines.len() {
                    format!(
                        "[{}] Reveal Next   [{}] Back   [/\\] Index",
                        scheme.confirm_label, scheme.cancel_label
                    )
                } else {
                    format!(
                        "All hints shown   [{}] Back   [/\\] Index",
                        scheme.cancel_label
                    )
                };
                let tag = format!("Hints {}/{}", shown, lines.len());
                display.draw_chrome(&truncate_ascii(&label, 54), &tag, &footer);

                let mut rendered_rows: Vec<(String, u32)> = Vec::new();
                for (i, line) in lines.iter().take(shown).enumerate() {
                    rendered_rows.push((format!("-- Hint {} of {} --", i + 1, lines.len()), COL_ACCENT));
                    for wrapped in wrap_lines(line, 74) {
                        rendered_rows.push((wrapped, COL_TEXT));
                    }
                    rendered_rows.push((String::new(), COL_TEXT));
                }

                if shown < lines.len() {
                    rendered_rows.push((
                        format!(
                            "Press [{}] to reveal hint {} ({} remaining).",
                            scheme.confirm_label,
                            shown + 1,
                            lines.len() - shown
                        ),
                        COL_GREEN,
                    ));
                }

                const VISIBLE: usize = 18;
                let max_scroll = rendered_rows.len().saturating_sub(VISIBLE);
                if *scroll > max_scroll {
                    *scroll = max_scroll;
                }
                for (row_idx, (txt, col)) in rendered_rows.iter().skip(*scroll).take(VISIBLE).enumerate() {
                    display.draw_str(12, 30 + row_idx * 12, txt, *col);
                }
            } else {
                let current_label = doc
                    .read_node(session.current_node)
                    .map(|n| n.label)
                    .unwrap_or_else(|_| doc.title.clone());
                let children = doc.read_children(session.current_node).unwrap_or_default();

                let footer = format!(
                    "[{}] Open   [{}] Back   [/\\] Index",
                    scheme.confirm_label, scheme.cancel_label
                );
                let tag = format!("Items {}", children.len());
                display.draw_chrome(&truncate_ascii(&current_label, 54), &tag, &footer);

                if children.is_empty() {
                    display.draw_str(16, 48, "No items in this section.", COL_ERROR);
                    return;
                }

                const VISIBLE: usize = 18;
                for (row_idx, (idx, child)) in
                    children.iter().enumerate().skip(*scroll).take(VISIBLE).enumerate()
                {
                    let y = 30 + row_idx * 12;
                    let selected = idx == session.cursor;
                    if selected {
                        display.fill_rect(8, y - 1, SCREEN_W - 16, 11, COL_SEL_BG);
                    }
                    let badge = match child.node_type {
                        NodeType::Hint => "[Hint]",
                        NodeType::Text => "[Text]",
                        _ => "[Dir] ",
                    };
                    let badge_col = match child.node_type {
                        NodeType::Hint | NodeType::Text => COL_GREEN,
                        _ => COL_ACCENT,
                    };
                    display.draw_str(12, y + 1, badge, badge_col);
                    display.draw_str(
                        54,
                        y + 1,
                        &truncate_ascii(&child.label, 68),
                        if selected { COL_TEXT } else { COL_MUTED },
                    );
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
    let mut total = 0usize;
    while total < buf.len() {
        let read = unsafe {
            sceIoRead(
                fd,
                buf[total..].as_mut_ptr() as *mut c_void,
                (buf.len() - total) as u32,
            )
        };
        if read <= 0 {
            break;
        }
        total += read as usize;
    }
    unsafe {
        let _ = sceIoClose(fd);
    }
    if total == buf.len() {
        Some(buf)
    } else {
        None
    }
}

#[cfg(feature = "on-device-convert")]
fn write_entire_psp_file(path_nul: &[u8], data: &[u8]) -> bool {
    let flags = IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC;
    let fd = unsafe { sceIoOpen(path_nul.as_ptr(), flags, 0o777) };
    if fd.0 < 0 {
        return false;
    }
    let written = unsafe { sceIoWrite(fd, data.as_ptr() as *const c_void, data.len()) };
    unsafe {
        let _ = sceIoClose(fd);
    }
    written >= 0 && written as usize == data.len()
}

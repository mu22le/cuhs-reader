use std::env;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::process;

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen,
};
use cuhs_format::NodeType;
use cuhs_reader::{CuhsDocument, CuhsReadSource, ReaderSession};

struct StdFileSource(File);

impl CuhsReadSource for StdFileSource {
    type Error = io::Error;

    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.0.seek(SeekFrom::Start(offset as u64))?;
        self.0.read_exact(buf)
    }
}

#[derive(PartialEq, Eq)]
enum ViewMode {
    Index,
    Tree,
    Hint,
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!("Usage: cuhs-view <guide.cuhs>");
        process::exit(1);
    }

    let file = match File::open(&args[1]) {
        Ok(f) => f,
        Err(err) => {
            eprintln!("Cannot open '{}': {}", args[1], err);
            process::exit(1);
        }
    };

    let mut doc = match CuhsDocument::open(StdFileSource(file)) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("Invalid .cuhs file: {:?}", err);
            process::exit(1);
        }
    };

    if let Err(err) = run_tui(&mut doc) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        eprintln!("Terminal error: {}", err);
        process::exit(1);
    }
}

fn run_tui(doc: &mut CuhsDocument<StdFileSource>) -> io::Result<()> {
    let mut stdout = io::stdout();
    enable_raw_mode()?;
    execute!(stdout, EnterAlternateScreen, Hide)?;

    let mut mode = ViewMode::Index;
    let mut session = ReaderSession::default();
    let mut index_cursor: usize = 0;

    loop {
        execute!(stdout, Clear(ClearType::All), MoveTo(0, 0))?;
        match mode {
            ViewMode::Index => {
                write!(
                    stdout,
                    "{} — Table of Contents\r\n----------------------------------------\r\n",
                    doc.title
                )?;
                for (i, item) in doc.toc.iter().enumerate() {
                    let prefix = if i == index_cursor { ">" } else { " " };
                    let indent = if item.depth == 2 { "  └─ " } else { "▸ " };
                    write!(
                        stdout,
                        "{} {}{} ({})\r\n",
                        prefix, indent, item.title, item.child_count
                    )?;
                }
                write!(
                    stdout,
                    "\r\n[Up/Down] Move  [Right/Enter] Open  [Esc/q] Quit ({} sections)\r\n",
                    doc.toc.len()
                )?;
            }
            ViewMode::Tree => {
                let current = doc.read_node(session.current_node).unwrap();
                let children = doc.read_children(session.current_node).unwrap_or_default();
                write!(
                    stdout,
                    "{} > {}\r\n----------------------------------------\r\n",
                    doc.title, current.label
                )?;
                for (i, child) in children.iter().enumerate() {
                    let prefix = if i == session.cursor { ">" } else { " " };
                    let tag = match child.node_type {
                        NodeType::Subject => "[+]",
                        NodeType::Hint => "[?]",
                        NodeType::Text => "[i]",
                        NodeType::Link => "[->]",
                        NodeType::Unsupported => "[!]",
                    };
                    write!(stdout, "{} {} {}\r\n", prefix, tag, child.label)?;
                }
                write!(
                    stdout,
                    "\r\n[Up/Down] Move  [Right/Enter] Open  [Left] Back  [Esc/q] Quit\r\n"
                )?;
            }
            ViewMode::Hint => {
                let node = doc.read_node(session.current_node).unwrap();
                let lines = doc.read_lines(&node).unwrap_or_default();
                let visible = session.revealed_hints.min(lines.len());
                write!(
                    stdout,
                    "{}\r\n----------------------------------------\r\n",
                    node.label
                )?;
                for (i, line) in lines.iter().take(visible).enumerate() {
                    write!(stdout, "Hint {}/{}: {}\r\n\r\n", i + 1, lines.len(), line)?;
                }
                if visible < lines.len() {
                    write!(
                        stdout,
                        "[Right/Enter] Reveal Hint {}/{}\r\n",
                        visible + 1,
                        lines.len()
                    )?;
                } else {
                    write!(stdout, "[All {} hints revealed]\r\n", lines.len())?;
                }
                write!(stdout, "[Left] Back  [Esc/q] Quit\r\n")?;
            }
        }
        stdout.flush()?;

        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => break,
                KeyCode::Up => match mode {
                    ViewMode::Index => index_cursor = index_cursor.saturating_sub(1),
                    ViewMode::Tree => session.cursor = session.cursor.saturating_sub(1),
                    ViewMode::Hint => {}
                },
                KeyCode::Down => match mode {
                    ViewMode::Index => {
                        if index_cursor + 1 < doc.toc.len() {
                            index_cursor += 1;
                        }
                    }
                    ViewMode::Tree => {
                        let count = doc
                            .read_children(session.current_node)
                            .map(|c| c.len())
                            .unwrap_or(0);
                        if session.cursor + 1 < count {
                            session.cursor += 1;
                        }
                    }
                    ViewMode::Hint => {}
                },
                KeyCode::Right | KeyCode::Enter => match mode {
                    ViewMode::Index => {
                        if let Some(entry) = doc.toc.get(index_cursor) {
                            let target = entry.node_index;
                            session.jump_to_node(target);
                            let is_leaf = doc
                                .read_node(target)
                                .map(|n| matches!(n.node_type, NodeType::Hint | NodeType::Text))
                                .unwrap_or(false);
                            mode = if is_leaf {
                                ViewMode::Hint
                            } else {
                                ViewMode::Tree
                            };
                        } else {
                            session = ReaderSession::default();
                            mode = ViewMode::Tree;
                        }
                    }
                    ViewMode::Tree => {
                        let children = doc.read_children(session.current_node).unwrap_or_default();
                        if let Some(child) = children.get(session.cursor) {
                            session.enter_node(child.node_index);
                            mode = match child.node_type {
                                NodeType::Hint | NodeType::Text => ViewMode::Hint,
                                _ => ViewMode::Tree,
                            };
                        }
                    }
                    ViewMode::Hint => {
                        let node = doc.read_node(session.current_node).unwrap();
                        let total = doc.read_lines(&node).map(|l| l.len()).unwrap_or(0);
                        if session.revealed_hints < total {
                            session.revealed_hints += 1;
                        }
                    }
                },
                KeyCode::Left | KeyCode::Backspace => match mode {
                    ViewMode::Index => {}
                    ViewMode::Tree => {
                        if !session.go_back() {
                            mode = ViewMode::Index;
                        }
                    }
                    ViewMode::Hint => {
                        session.go_back();
                        mode = ViewMode::Tree;
                    }
                },
                _ => {}
            }
        }
    }

    execute!(stdout, Show, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    Ok(())
}

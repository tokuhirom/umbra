//! 端末で動かす。

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::time::Instant;

use umbra_ed::{COLS, Cell, Grid, Style};
use umbra_hal::{Key, KeyEvent};

use crate::session::{Session, SimApp};

pub fn run(mut session: Session) -> Result<(), String> {
    let raw = RawMode::enter().map_err(|e| e.to_string())?;
    let result = run_raw(&mut session);
    // 残した場所や文章が読めるよう、端末を元に戻してから知らせる
    drop(raw);
    session.close()?;
    result.map_err(|e| e.to_string())
}

fn run_raw(session: &mut Session) -> io::Result<()> {
    session.tick();
    let update = session.refresh();
    let mut status = session.describe(&update);
    loop {
        let app = session.app();
        let mut out =
            format!("\x1b[H{}\r\n{status}、電池などは仮の値\x1b[K", draw(app, "\r\n", true));
        let screen = app.screen();
        // 1 始まり。本文はステータス行と罫線の下
        let prompt = screen.status.caret().map(|(_, col)| (1, col));
        match prompt.or(screen.editor.caret().map(|(row, col)| (row + 3, col))) {
            Some((y, col)) => {
                out += &format!("\x1b[{y};{}H\x1b[?25h", col.min(COLS - 1) + 1);
            }
            None => out += "\x1b[?25l",
        }
        io::stdout().write_all(out.as_bytes())?;
        io::stdout().flush()?;

        let start = loop {
            let input = read_input()?;
            let start = Instant::now();
            match input {
                Input::Key(event) if session.handle(event) => return Ok(()),
                Input::Key(_) => break start,
                Input::Interrupt => return Ok(()),
                Input::None => {}
            }
            if session.tick() {
                break start;
            }
        };
        let update = session.refresh();
        status = session.describe(&update);
        update.wait(start);
    }
}

pub fn draw(app: &SimApp, newline: &str, color: bool) -> String {
    let screen = app.screen();
    let rule = "-".repeat(COLS);
    let mut out = String::new();
    draw_grid(&screen.status, &mut out, newline, color);
    out += &[&rule, newline].concat();
    draw_grid(&screen.editor, &mut out, newline, color);
    out += &[&rule, newline].concat();
    draw_grid(&screen.dock, &mut out, newline, color);
    out + &rule
}

fn draw_grid<const N: usize>(grid: &Grid<N>, out: &mut String, newline: &str, color: bool) {
    for row in 0..N {
        let mut style = Style::Normal;
        for cell in grid.row(row) {
            if color && cell.style != style {
                style = cell.style;
                out.push_str(if style == Style::Reverse { "\x1b[7m" } else { "\x1b[0m" });
            }
            if cell.ch != Cell::RIGHT_HALF {
                out.push(cell.ch);
            }
        }
        if color {
            out.push_str("\x1b[0m");
        }
        out.push_str(newline);
    }
}

/// 端末を raw モードにし、終わったら元に戻す。
struct RawMode {
    saved: String,
}

impl RawMode {
    fn enter() -> io::Result<Self> {
        let saved = stty(&["-g"])?;
        // 100ms 入力がなければ read が 0 を返す。単独の Esc を見分けるのに使う。
        stty(&["raw", "-echo", "min", "0", "time", "1"])?;
        let raw = Self { saved: saved.trim().into() };
        print!("\x1b[?1049h");
        Ok(raw)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        print!("\x1b[?1049l");
        let _ = io::stdout().flush();
        let _ = stty(&[&self.saved]);
    }
}

fn stty(args: &[&str]) -> io::Result<String> {
    let output = Command::new("stty").args(args).stdin(Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(io::Error::other("端末の設定に失敗しました (対話モードには端末が必要です)"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 1 バイト読む。100ms 入力がなければ `None`。
fn read_byte() -> io::Result<Option<u8>> {
    let mut byte = [0];
    let n = io::stdin().lock().read(&mut byte)?;
    Ok((n == 1).then_some(byte[0]))
}

enum Input {
    Key(KeyEvent),
    /// `Ctrl+C`。
    Interrupt,
    /// しばらく入力がないか、使わないキー。
    None,
}

fn read_input() -> io::Result<Input> {
    let Some(byte) = read_byte()? else { return Ok(Input::None) };
    let key = match byte {
        0x03 => return Ok(Input::Interrupt),
        b'\r' | b'\n' => Key::Enter,
        b'\t' => Key::Tab,
        0x08 | 0x7f => Key::Backspace,
        // Ctrl+Space。F1 を端末に取られる環境のための別名。
        0x00 => Key::F(1),
        0x1b => return Ok(read_escape()?.map_or(Input::None, Input::Key)),
        0x20..=0x7e => Key::Char(char::from(byte)),
        _ => return Ok(Input::None),
    };
    Ok(Input::Key(KeyEvent { key, shift: byte.is_ascii_uppercase() }))
}

/// `ESC` に続くバイト列を読む。知らない並びは `None`。
fn read_escape() -> io::Result<Option<KeyEvent>> {
    let Some(kind) = read_byte()? else {
        return Ok(Some(KeyEvent { key: Key::Esc, shift: false }));
    };
    if kind != b'[' && kind != b'O' {
        return Ok(None);
    }
    let mut params = String::new();
    let last = loop {
        match read_byte()? {
            Some(b @ (b'0'..=b'9' | b';')) => params.push(char::from(b)),
            Some(b) => break b,
            None => return Ok(None),
        }
    };
    let (number, modifier) = params.split_once(';').unwrap_or((&params, "1"));
    let key = match (last, number) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) | (b'~', "1") => Key::Home,
        (b'F', _) | (b'~', "4") => Key::End,
        (b'P', _) | (b'~', "11") => Key::F(1),
        (b'Q', _) | (b'~', "12") => Key::F(2),
        (b'R', _) | (b'~', "13") => Key::F(3),
        (b'S', _) | (b'~', "14") => Key::F(4),
        (b'~', "3") => Key::Delete,
        _ => return Ok(None),
    };
    Ok(Some(KeyEvent { key, shift: modifier == "2" }))
}

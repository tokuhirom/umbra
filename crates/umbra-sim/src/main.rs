use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use umbra_ed::{COLS, Cell, Grid, Rect, SCREEN_HEIGHT, SCREEN_WIDTH, Style};
use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_sim::{App, Effect, Method, Options, parse_script};

const USAGE: &str = "\
使い方:
  umbra-sim [オプション] [ファイル]   端末で対話的に動かす

オプション:
  --script <キー列>  対話せずにキー列を流し、結果を表示する
  --dict <辞書>      umbra-dictgen で作った辞書を使う (なければ 40 語のモック)
  --method <方式>    lattice (最小コスト法、既定)、open<差> (自信のない語をひらがなに開く)、
                     longest<N> (N 文節最長一致法)
  --sd <ミリ秒>      語の並びを SD カードから読むものとし、512 バイトごとに待たせる

キー列の例: 'watashinonamae<space><s-right><enter>'";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut script = None;
    let mut path = None;
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--script" => script = Some(args.next().ok_or(USAGE)?),
            "--dict" => options.dict = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--method" => {
                options.method = args.next().as_deref().and_then(Method::parse).ok_or(USAGE)?;
            }
            "--sd" => {
                let delay = args.next().and_then(|ms| ms.parse::<f64>().ok()).ok_or(USAGE)?;
                options.sd_delay =
                    Some(Duration::try_from_secs_f64(delay / 1000.0).map_err(|_| USAGE)?);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ if arg.starts_with('-') || path.is_some() => return Err(USAGE.into()),
            _ => path = Some(PathBuf::from(arg)),
        }
    }

    let text = match &path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        },
        None => String::new(),
    };
    let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy());
    let (converter, reads) = options.converter()?;
    let app = App::new(name.as_deref().unwrap_or("(無題)"), &text, converter);

    match script {
        Some(script) => run_script(app, path, &script, &reads),
        None => run_terminal(app, path, &reads).map_err(|e| e.to_string()),
    }
}

/// 終了するなら真を返す。
fn perform<C: Converter>(app: &mut App<C>, path: &Option<PathBuf>, effect: Effect) -> bool {
    match effect {
        Effect::Quit => return true,
        Effect::Sync => app.notify("同期はまだ使えません"),
        Effect::Save => match path {
            None => app.notify("保存先がありません (起動時にファイルを指定)"),
            Some(p) => match std::fs::write(p, app.editor().text()) {
                Ok(()) => app.mark_saved(),
                Err(e) => app.notify(&format!("保存失敗: {e}")),
            },
        },
    }
    false
}

fn run_script<C: Converter>(
    mut app: App<C>,
    path: Option<PathBuf>,
    script: &str,
    reads: &std::cell::Cell<usize>,
) -> Result<(), String> {
    app.refresh();
    for event in parse_script(script)? {
        let effect = app.handle(event);
        let quit = effect.is_some_and(|e| perform(&mut app, &path, e));
        let dirty = app.refresh();
        let shift = if event.shift { "Shift+" } else { "" };
        let status = describe(&dirty, reads);
        println!("{shift}{:?}: {:?}, {status}", event.key, app.ime().state());
        for r in dirty {
            println!("    x={} y={} {}x{}", r.x, r.y, r.width, r.height);
        }
        if quit {
            break;
        }
    }
    println!("{}", draw(&app, "\n", false));
    Ok(())
}

/// `reads` は前回からの SD の読み出し回数。表示したら 0 に戻す。
fn describe(dirty: &[Rect], reads: &std::cell::Cell<usize>) -> String {
    let area: u32 = dirty.iter().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
    let percent = f64::from(area) * 100.0 / f64::from(SCREEN_WIDTH) / f64::from(SCREEN_HEIGHT);
    let sd = match reads.take() {
        0 => String::new(),
        n => format!("、SD {n} 回"),
    };
    format!("描き直し {} 個 / 画面の {percent:.1}%{sd}", dirty.len())
}

fn draw<C: Converter>(app: &App<C>, newline: &str, color: bool) -> String {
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

fn run_terminal<C: Converter>(
    mut app: App<C>,
    path: Option<PathBuf>,
    reads: &std::cell::Cell<usize>,
) -> io::Result<()> {
    let _raw = RawMode::enter()?;
    let mut status = describe(&app.refresh(), reads);
    loop {
        let mut out = format!("\x1b[H{}\r\n{status}\x1b[K", draw(&app, "\r\n", true));
        match app.screen().editor.caret() {
            // ステータス行と罫線の下、1 始まり
            Some((row, col)) => {
                out += &format!("\x1b[{};{}H\x1b[?25h", row + 3, col.min(COLS - 1) + 1);
            }
            None => out += "\x1b[?25l",
        }
        io::stdout().write_all(out.as_bytes())?;
        io::stdout().flush()?;

        let Some(event) = read_key()? else { return Ok(()) };
        let effect = app.handle(event);
        if effect.is_some_and(|e| perform(&mut app, &path, e)) {
            return Ok(());
        }
        status = describe(&app.refresh(), reads);
    }
}

/// 1 バイト読む。100ms 入力がなければ `None`。
fn read_byte() -> io::Result<Option<u8>> {
    let mut byte = [0];
    let n = io::stdin().lock().read(&mut byte)?;
    Ok((n == 1).then_some(byte[0]))
}

/// 次のキーを待つ。`Ctrl+C` なら `None`。
fn read_key() -> io::Result<Option<KeyEvent>> {
    loop {
        let Some(byte) = read_byte()? else { continue };
        let key = match byte {
            0x03 => return Ok(None),
            b'\r' | b'\n' => Key::Enter,
            b'\t' => Key::Tab,
            0x08 | 0x7f => Key::Backspace,
            // Ctrl+Space。F1 を端末に取られる環境のための別名。
            0x00 => Key::F(1),
            0x1b => match read_escape()? {
                Some(event) => return Ok(Some(event)),
                None => continue,
            },
            0x20..=0x7e => Key::Char(char::from(byte)),
            _ => continue,
        };
        return Ok(Some(KeyEvent { key, shift: byte.is_ascii_uppercase() }));
    }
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
        (b'~', "3") => Key::Delete,
        _ => return Ok(None),
    };
    Ok(Some(KeyEvent { key, shift: modifier == "2" }))
}

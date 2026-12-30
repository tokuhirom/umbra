use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

use minifb::Scale;
use umbra_sim::{FakeBattery, Method, Options, parse_script, parse_sync};
use umbra_sync::SyncState;

use crate::session::Session;

mod disk;
mod link;
mod session;
mod terminal;
mod window;

const USAGE: &str = "\
使い方:
  umbra-sim [オプション] [フォルダ | ファイル]   ウィンドウで動かす

フォルダを指定すると、その中の文章を一覧から選べ、前回の続きから始まる。省くと今のフォルダを使う。

オプション:
  --terminal         ウィンドウの代わりに端末で動かす
  --script <キー列>  対話せずにキー列を流し、結果を表示する
  --scale <倍率>     ウィンドウの拡大率。1、2 (既定)、4
  --dict <辞書>      umbra-dictgen で作った辞書を使う (なければ 40 語のモック)
  --method <方式>    lattice (最小コスト法、既定)、open<差> (自信のない語をひらがなに開く)、
                     longest<N> (N 文節最長一致法)
  --sd <ミリ秒>      語の並びを SD カードから読むものとし、512 バイトごとに待たせる
  --battery <残量>   最上部に出す仮の電池残量。85 (既定)、85+ (充電中)、none
  --sync <状態>      最上部に出す仮の同期状態。none、pending (既定)、sending、done、failed
  --link <コマンド>  同期の相手とつなぐプログラム。Esc y で動かす (tools/ble-link を参照)。
                     --script では、キー列の後に同期が終わるまで待つ

--dict と --method は繰り返し指定でき、動かしながら F3 と F2 で切り替える。
変換中に切り替えると、同じ読みを変換し直す。

キー列の例: 'watashinonamae<space><s-right><enter>'";

enum Mode {
    Window,
    Terminal,
    Script(String),
}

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
    let mut mode = Mode::Window;
    let mut scale = Scale::X2;
    let mut path = None;
    let mut options = Options::default();
    let mut battery = FakeBattery::default();
    let mut sync = SyncState::Pending;
    let mut link = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--terminal" => mode = Mode::Terminal,
            "--script" => mode = Mode::Script(args.next().ok_or(USAGE)?),
            "--scale" => {
                scale = match args.next().as_deref() {
                    Some("1") => Scale::X1,
                    Some("2") => Scale::X2,
                    Some("4") => Scale::X4,
                    _ => return Err(USAGE.into()),
                };
            }
            "--dict" => options.dicts.push(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--method" => {
                let method = args.next().as_deref().and_then(Method::parse).ok_or(USAGE)?;
                options.methods.push(method);
            }
            "--sd" => {
                let delay = args.next().and_then(|ms| ms.parse::<f64>().ok()).ok_or(USAGE)?;
                options.sd_delay =
                    Some(Duration::try_from_secs_f64(delay / 1000.0).map_err(|_| USAGE)?);
            }
            "--battery" => {
                battery = args.next().as_deref().and_then(FakeBattery::parse).ok_or(USAGE)?;
            }
            "--sync" => sync = args.next().as_deref().and_then(parse_sync).ok_or(USAGE)?,
            "--link" => link = Some(args.next().ok_or(USAGE)?),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ if arg.starts_with('-') || path.is_some() => return Err(USAGE.into()),
            _ => path = Some(PathBuf::from(arg)),
        }
    }

    if matches!(mode, Mode::Window) {
        bypass_host_ime()?;
    }
    let path = path.unwrap_or_else(|| PathBuf::from("."));
    // キー列を流すだけなら、結果が前回に左右されないようにする。同期には保管フォルダ全体が要る
    let resume = !matches!(mode, Mode::Script(_)) || link.is_some();
    let mut session = Session::new(&path, resume, options.load()?)?;
    session.fake(battery, sync);
    if let Some(command) = link {
        session.enable_sync(command);
    }
    match mode {
        Mode::Window => window::run(session, scale),
        Mode::Terminal => terminal::run(session),
        Mode::Script(script) => run_script(session, &script),
    }
}

/// PC の IME (ibus や fcitx) にキーを取られないよう、X の入力メソッドを切って起動し直す。
fn bypass_host_ime() -> Result<(), String> {
    const NAME: &str = "XMODIFIERS";
    const NONE: &str = "@im=none";
    if std::env::var(NAME).is_ok_and(|v| v == NONE) {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let error = Command::new(exe).args(std::env::args_os().skip(1)).env(NAME, NONE).exec();
    Err(format!("起動し直せませんでした: {error}"))
}

fn run_script(mut session: Session, script: &str) -> Result<(), String> {
    session.app().refresh();
    for event in parse_script(script)? {
        let quit = session.handle(event);
        let dirty = session.app().refresh();
        let shift = if event.shift { "Shift+" } else { "" };
        let state = session.app().ime().state();
        println!("{shift}{:?}: {state:?}, {}", event.key, session.describe(&dirty));
        for r in dirty {
            println!("    x={} y={} {}x{}", r.x, r.y, r.width, r.height);
        }
        if quit {
            break;
        }
    }
    let syncing = session.is_syncing();
    while session.is_syncing() {
        session.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    if syncing {
        // 次に同じフォルダで動かしたときに、続きから始める
        session.close()?;
    }
    session.app().refresh();
    println!("{}", terminal::draw(session.app(), "\n", false));
    if syncing && session.sync_failed() {
        return Err("同期が終わりませんでした".into());
    }
    Ok(())
}

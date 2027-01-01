//! PicoCalc に載せる前の Pico 2 W だけで、変換の速さ、無線、スマホとの同期を確かめるプログラム。
//!
//! 画面の代わりに USB のログを、キーボードの代わりに PC のキーを使う。原稿は RAM に置き、電源を切ると消える。
#![no_std]
#![no_main]

extern crate alloc;

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use core::time::Duration;

use embassy_executor::Spawner;
use embassy_time::{Instant, Timer};
use static_cell::StaticCell;
use umbra_app::Desk;
use umbra_ble::{Phase, Port};
use umbra_files::MemoryStorage;
use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_pico::board::{self, Alive, Board};
use umbra_pico::panel::Painter;
use umbra_pico::{VERSION, dictionary, log, radio, stats, usb};
use umbra_picocalc::stats::Kind;

/// 打って変換する文。ログに出してよいよう、決まった文にしている。
const SENTENCES: [&str; 3] = [
    "kyouhaiitenkidesu.",
    "kinounoyoruhaameganihuttanode,ienonakadehonwoyondeimasita.",
    "atarasiikikaigatodoitara,mazuugokukadoukawotasikametekudasai.",
];
/// 受け取った原稿の合計がこれを超えたら、メモリが足りなくなる前に、保存を断る。
const MAX_FILES: usize = 48 * 1024;
const HELP: &str = "キー: y=同期 t=変換の計測 b=書き込みモード";

type Editor = Desk<Box<dyn Converter>, MemoryStorage>;

struct Solo {
    desk: Editor,
    painter: Painter,
    alive: Alive,
    port: &'static Port,
}

fn since_start() -> Duration {
    Duration::from_micros(Instant::now().as_micros())
}

impl Solo {
    /// PC のキーを待つ。PC から頼まれたら、書き込みモードに入る。
    async fn key(&mut self) -> Option<u8> {
        Timer::after_millis(10).await;
        self.alive.feed();
        let key = usb::take_key();
        if usb::take_request() || key == Some(b'b') {
            board::enter_bootsel();
        }
        key
    }

    fn press(&mut self, key: Key) -> u32 {
        let event = KeyEvent { key, shift: false };
        let micros = stats::timed(Kind::Handle, 1, || self.desk.handle(event)).1;
        let (rects, _) = stats::timed(Kind::Refresh, 1, || self.desk.app.refresh());
        // 画面がつながっていなくても、送るのにかかる時間は変わらない
        self.painter.paint(self.desk.app.screen(), &rects);
        self.alive.feed();
        micros
    }

    fn convert(&mut self) {
        for sentence in SENTENCES {
            let before = self.desk.app.editor().buffer().len();
            let mut longest = 0;
            for c in sentence.chars() {
                longest = longest.max(self.press(Key::Char(c)));
            }
            let conversion = self.press(Key::Char(' '));
            self.press(Key::Enter);
            let buffer = self.desk.app.editor().buffer();
            let text: String = buffer.chars_from(before).map(|(_, c)| c).collect();
            log!("変換: {text}");
            log!("  1キーの処理は最大{longest}us、変換は{conversion}us");
            self.press(Key::Enter);
        }
        if !self.desk.save() {
            log!("保存できません");
        }
        for line in stats::report() {
            log!("  {line}");
        }
    }

    /// 同期し、終わるまで待つ。
    async fn sync(&mut self) {
        log!("同期: 無線を起動し、スマホを探します (20秒ほど)");
        self.press(Key::Esc);
        self.press(Key::Char('y'));
        let mut asked = None;
        let mut notice = String::new();
        loop {
            umbra_ble::drive(&mut self.desk, self.port, since_start());
            self.watch_notice(&mut notice);
            if self.desk.take_time().is_some() {
                log!("同期: スマホから時刻を受け取りました");
            }
            let storage = self.desk.storage();
            let used: usize = storage.paths().filter_map(|p| storage.get(p)).map(<[u8]>::len).sum();
            if used > MAX_FILES && !storage.broken {
                log!("同期: 原稿が多すぎます。スマホで空のフォルダを選んでください");
                storage.broken = true;
            }
            let phase = self.port.phase();
            if let Phase::Confirm(number) = phase
                && asked != Some(number)
            {
                log!(
                    "スマホに {number:06} と出ていますか? 同じならスマホで許可してから =、違えば n"
                );
                asked = Some(number);
            }
            if phase == Phase::Idle && !self.desk.wants_link() {
                break;
            }
            match self.key().await {
                Some(b'=') if asked.is_some() => drop(self.press(Key::Char('='))),
                Some(b'n') if asked.is_some() => drop(self.press(Key::Esc)),
                _ => {}
            }
        }
        self.watch_notice(&mut notice);
        let storage = self.desk.storage();
        let count = storage.paths().filter(|path| !path.starts_with('.')).count();
        log!("同期: 終わりました。Pico にある原稿は{count}個");
    }

    /// 画面の下に出る知らせを、ログにも出す。
    fn watch_notice(&mut self, last: &mut String) {
        let notice = self.desk.app.notice().unwrap_or_default();
        if notice != last {
            if !notice.is_empty() {
                log!("同期: {notice}");
            }
            *last = notice.to_owned();
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let Board { lcd, watchdog, radio, crash, .. } = Board::start(spawner).await;
    static PORT: StaticCell<Port> = StaticCell::new();
    let port: &Port = PORT.init(Port::new());
    let (converter, has_dictionary) = dictionary::converter();
    let mut desk = Desk::resume(MemoryStorage::default(), converter);
    match radio::sync(radio, port) {
        Ok(task) => {
            spawner.spawn(task);
            desk.enable_sync();
        }
        Err(e) => log!("同期を使えません: {e:?}"),
    }
    let mut solo = Solo { desk, painter: Painter::new(lcd), alive: watchdog, port };
    log!("起動しました。変換辞書: {}", if has_dictionary { "あり" } else { "なし" });
    // 止まった原因をくり返さないよう、そのときは自分からは何も始めない
    if crash.is_none() {
        solo.convert();
        solo.sync().await;
    }
    log!("{VERSION}");
    log!("{HELP}");
    loop {
        match solo.key().await {
            Some(b'y') => solo.sync().await,
            Some(b't') => solo.convert(),
            Some(_) => {}
            None => continue,
        }
        log!("{HELP}");
    }
}

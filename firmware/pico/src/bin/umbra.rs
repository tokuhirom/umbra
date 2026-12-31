//! Umbra 本体。
#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use core::convert::Infallible;

use embassy_executor::Spawner;
use embassy_time::{Instant, Timer};
use static_cell::StaticCell;
use umbra_app::{Desk, Meters};
use umbra_ble::Port;
use umbra_hal::{Clock, Key, Keyboard, Storage, Time};
use umbra_ime::image::{HEADER_LEN, ImageDictionary, total_len};
use umbra_ime::{Converter, LatticeConverter, mock::MockDictionary};
use umbra_pico::board::{self, Alive, Board, PicoBattery, PicoKeyboard};
use umbra_pico::card::{Card, Error, later};
use umbra_pico::panel::Painter;
use umbra_pico::radio::Radio;
use umbra_pico::{VERSION, log, stats, usb};
use umbra_picocalc::stats::Kind;

const OPEN_MARGIN: i32 = 300;
const CRASH_PATH: &str = ".umbra/crash.txt";
const MEASURED_PATH: &str = ".umbra/measured.txt";

type Editor = Desk<Box<dyn Converter>, Card>;

/// 同期で受け取った時刻と、そのときのタイマー。
struct SyncedClock(Option<(Time, Instant)>);

impl Clock for SyncedClock {
    type Error = Infallible;

    fn now(&mut self) -> Result<Option<Time>, Infallible> {
        Ok(self.0.map(|(time, at)| later(time, at)))
    }
}

/// Flash に書き込んである変換辞書。
fn dictionary() -> Option<ImageDictionary<'static, &'static [u8]>> {
    unsafe extern "C" {
        static _dict_start: u8;
        static _dict_len: u8;
    }
    // SAFETY: 辞書の領域は Flash の中にあり、動いている間は書き換えない
    let area = unsafe {
        core::slice::from_raw_parts(&raw const _dict_start, &raw const _dict_len as usize)
    };
    let len = total_len(&area[..HEADER_LEN])?;
    ImageDictionary::from_bytes(area.get(..len)?)
}

struct Machine {
    painter: Painter,
    keyboard: PicoKeyboard,
    alive: Alive,
    port: &'static Port,
}

#[embassy_executor::task]
async fn sync(radio: Radio, port: &'static Port) -> ! {
    radio.serve(port).await
}

/// `Desk` に渡す、起動してからの時間。
fn since_start(now: Instant) -> core::time::Duration {
    core::time::Duration::from_micros(now.as_micros())
}

impl Machine {
    /// 少し待ってから、押されたキーを返す。
    async fn key(&mut self) -> Option<Key> {
        Timer::after_millis(20).await;
        self.alive.feed();
        self.keyboard.poll().ok().flatten().map(|event| event.key)
    }

    /// [`Machine::key`] と同じ。まだ文章を開いていないときに使う。`b` か PC からの頼みで、書き込みモードに入る。
    async fn key_before_editing(&mut self) -> Option<Key> {
        let key = self.key().await;
        if usb::take_request() || key == Some(Key::Char('b')) {
            self.bootsel();
        }
        key
    }

    /// `text` を出して、`Enter` か `b` を待つ。
    async fn confirm(&mut self, title: &str, text: &str) {
        self.painter.show(title, text, "Enter:続ける\nb:書き込みモード (PCから書き換える)");
        while self.key_before_editing().await != Some(Key::Enter) {}
    }

    fn bootsel(&mut self) -> ! {
        self.painter.show(
            "書き込みモード",
            "PicoのUSBをPCにつなぐと、RP2350という\nドライブが現れます。UF2を写すと、\n書き込んで再起動します。\n\nやめるときは、電源を入れ直してください。",
            "",
        );
        board::enter_bootsel()
    }

    /// 使えるカードが挿さるまで待つ。
    async fn wait_for_card(&mut self, card: &mut Card) {
        let mut shown = String::new();
        loop {
            let message = match card.open() {
                Ok(_) => return,
                Err(Error::Missing) => "SDカードを入れてください。".into(),
                Err(Error::Fat(umbra_fat::Error::NotFat32)) => {
                    "このSDカードは使えません。\nFAT32でフォーマットしてください。".into()
                }
                Err(e) => format!("SDカードを読めません。\n{e:?}"),
            };
            if message != shown {
                log!("{message}");
                self.painter.show(VERSION, &message, "b:書き込みモード (PCから書き換える)");
                shown = message;
            }
            for _ in 0..50 {
                self.key_before_editing().await;
            }
        }
    }

    /// PC から書き込みモードに入るよう頼まれていたら、保存してから入る。保存できなければ真を返す。
    fn refuse_bootsel(&mut self, desk: &mut Editor) -> bool {
        if !usb::take_request() {
            return false;
        }
        if desk.close() {
            self.bootsel();
        }
        log!("文章を保存できないので、書き込みモードに入りません。画面を確かめてください");
        desk.app.notify("保存できないので、書き換えをやめました");
        true
    }

    /// 書き終えたあとの画面。
    async fn menu(&mut self, desk: &mut Editor) {
        let (title, text, help) = if desk.app.editor().is_modified() {
            (
                "保存していません",
                "まだ文章は残っています。電源を切るか、\n書き込みモードに入ると、保存していない\n変更は消えます。\n\nEnterで戻って、保存し直せます。",
                "Enter:戻る m:計測\nb:保存せずに書き込みモード",
            )
        } else {
            (
                "保存しました。電源を切れます",
                VERSION,
                "Enter:書く m:計測\nb:書き込みモード (PCから書き換える)",
            )
        };
        self.painter.show(title, text, help);
        desk.link_failed("同期をやめました");
        loop {
            // 切り終わるまで動かす
            umbra_ble::drive(desk, self.port, since_start(Instant::now()));
            let key = self.key().await;
            if self.refuse_bootsel(desk) {
                return;
            }
            match key {
                Some(Key::Enter) => return,
                Some(Key::Char('b')) => self.bootsel(),
                Some(Key::Char('m')) => {
                    let report = format!("{VERSION}\n{}\n", stats::report().join("\n"));
                    log!("{report}");
                    let saved = desk.storage().replace(MEASURED_PATH, &[report.as_bytes()]);
                    let title = match saved {
                        Ok(()) => ".umbra/measured.txt に保存しました",
                        Err(_) => "計測 (保存できません)",
                    };
                    self.painter.show(title, &report, help);
                }
                _ => {}
            }
        }
    }

    /// 終える操作をするまで、編集を続ける。
    async fn edit(&mut self, desk: &mut Editor, meters: &mut Meters<PicoBattery, SyncedClock>) {
        desk.app.refresh();
        self.painter.paint_all(desk.app.screen());
        loop {
            self.alive.feed();
            let mut handled = 0;
            let mut quit = false;
            while let Ok(Some(event)) = self.keyboard.poll() {
                let (quits, micros) = stats::timed(Kind::Handle, 1, || desk.handle(event));
                handled += micros;
                quit |= quits;
                self.alive.feed();
                if quit {
                    break;
                }
            }
            self.refuse_bootsel(desk);
            if quit {
                return;
            }
            if self.keyboard.went_silent() {
                desk.app.notify("キーボードから応答がありません");
            }
            if self.keyboard.take_power() && desk.close() {
                // 長押しで電源を切る人がいるので、短押しのうちに保存しておく
                desk.app.notify("保存しました");
            }
            desk.storage().is_present();
            let now = Instant::now();
            desk.tick(since_start(now));
            umbra_ble::drive(desk, self.port, since_start(now));
            if let Some(time) = desk.take_time() {
                meters.clock_mut().0 = Some((time, now));
                desk.storage().set_time(time);
            }
            meters.update(&mut desk.app, since_start(now));
            let (rects, refreshed) = stats::timed(Kind::Refresh, 1, || desk.app.refresh());
            let painted = self.painter.paint(desk.app.screen(), &rects);
            if handled > 0 {
                log!("キー: 処理{handled}us 画面の計算{refreshed}us 送信{painted}us");
            }
            // 全体の検索は、待たずに続ける
            let pause = if desk.is_searching() { 0 } else { 10 };
            Timer::after_millis(pause).await;
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let Board { lcd, keyboard, battery, mut card, watchdog, radio, crash } =
        Board::start(spawner).await;
    static PORT: StaticCell<Port> = StaticCell::new();
    let port: &Port = PORT.init(Port::new());
    let mut machine = Machine { painter: Painter::new(lcd), keyboard, alive: watchdog, port };
    if let Some((reason, before)) = crash {
        // SD が原因でも理由が分かるよう、先に画面に出す
        let title = "前回、途中で止まりました";
        machine.painter.show(title, &reason, "SDカードに記録しています");
        let record = format!("{reason}\n--- 直前のログ\n{before}\n\n");
        let saved = card.open().is_ok() && card.append(CRASH_PATH, record.as_bytes()).is_ok();
        let place = if saved { "\n\n.umbra/crash.txt に記録しました。" } else { "" };
        machine.confirm(title, &format!("{reason}{place}")).await;
    }
    machine.wait_for_card(&mut card).await;

    let dictionary = dictionary();
    let has_dictionary = dictionary.is_some();
    let converter: Box<dyn Converter> = match dictionary {
        Some(dict) => Box::new(LatticeConverter::new(dict).with_open_margin(OPEN_MARGIN)),
        None => Box::new(LatticeConverter::new(MockDictionary)),
    };
    let mut desk = Desk::resume(card, converter);
    match sync(radio, port) {
        Ok(task) => {
            spawner.spawn(task);
            desk.enable_sync();
        }
        Err(e) => log!("同期を使えません: {e:?}"),
    }
    if !has_dictionary {
        log!("変換辞書がありません");
        desk.app.notify("変換辞書がありません。書き込んでください");
    }
    let mut meters = Meters::new(battery, SyncedClock(None));
    let (used, free) = board::heap();
    log!("準備できました。ヒープ 使用{used} 空き{free}");
    loop {
        machine.edit(&mut desk, &mut meters).await;
        machine.menu(&mut desk).await;
    }
}

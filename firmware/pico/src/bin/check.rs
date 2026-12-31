//! 最初に書き込んで、画面、キー、電池、SD カードを順に確かめるプログラム。変換辞書は要らない。
#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use umbra_hal::{Battery, Display, Key, Storage};
use umbra_pico::board::{self, Alive, Board, PicoBattery, PicoKeyboard};
use umbra_pico::card::{Card, Error};
use umbra_pico::panel::Painter;
use umbra_pico::{VERSION, log, stats, usb};
use umbra_picocalc::keyboard::Read;

const HELP: &str = "Enter:次へ (30秒でも進む)\nb:書き込みモード";
const FOLDER: &str = ".umbra/確認";
const RESULT_PATH: &str = ".umbra/check.txt";
/// 読み書きの速さを測る長さ。
const SAMPLE: usize = 32 * 1024;

struct Check {
    painter: Painter,
    keyboard: PicoKeyboard,
    alive: Alive,
    result: String,
}

impl Check {
    fn note(&mut self, line: &str) {
        log!("{line}");
        self.result.push_str(line);
        self.result.push('\n');
    }

    /// `Enter` か 30 秒を待つ。キーが動かなくても、最後まで進む。
    async fn wait(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if self.key().await == Some(Key::Enter) {
                return;
            }
        }
    }

    async fn key(&mut self) -> Option<Key> {
        Timer::after_millis(20).await;
        self.alive.feed();
        if usb::take_request() {
            board::enter_bootsel();
        }
        let raw = self.keyboard.raw().ok()?;
        match self.keyboard.decode(raw) {
            Read::Key(event) if event.key == Key::Char('b') => board::enter_bootsel(),
            Read::Key(event) => Some(event.key),
            _ => None,
        }
    }

    async fn screen(&mut self) {
        // 左から赤、緑、青、白、黒。四隅に印
        const BARS: [u16; 5] = [0xf800, 0x07e0, 0x001f, 0xffff, 0];
        let mut sent = true;
        for (x, color) in (0..).step_by(64).zip(BARS) {
            for y in (0..320).step_by(20) {
                sent &= self.painter.lcd.blit(x, y, 64, 20, &[color; 64 * 20]).is_ok();
            }
        }
        for (x, y, color) in
            [(0, 0, 0xffe0), (312, 0, 0xffe0), (0, 312, 0x07ff), (312, 312, 0x07ff)]
        {
            sent &= self.painter.lcd.blit(x, y, 8, 8, &[color; 64]).is_ok();
        }
        self.note(if sent { "画面: 送信できた" } else { "画面: 送信エラー" });
        self.wait().await;
        self.painter.show(
            "1/4 画面",
            "いま、左から赤、緑、青、白、黒の帯が\n見えましたか?\n上の両隅に黄色、下の両隅に水色の四角が\n見えましたか?\n\nこの文が読めて、向きも正しければ、\n画面は動いています。",
            HELP,
        );
        self.wait().await;
    }

    async fn keys(&mut self) {
        let version = self.keyboard.version();
        let line = match version {
            Ok((major, minor)) => format!("キーボード: ファームウェア {major}.{minor}"),
            Err(e) => format!("キーボード: 読めない ({e:?})"),
        };
        self.note(&line);
        let mut seen: Vec<String> = Vec::new();
        let help = "Escを2回:次へ (30秒触らなくても進む)";
        let mut escapes = 0;
        let mut last = Instant::now();
        let mut changed = true;
        while escapes < 2 && last.elapsed() < Duration::from_secs(30) {
            if changed {
                let intro = "いろいろなキーを押してください。\nShift+←→、Shift+Space、Ctrl+Space、\n電源ボタンの短押しも試してください。\n";
                let recent = seen[seen.len().saturating_sub(12)..].join("\n");
                self.painter.show("2/4 キー", &format!("{intro}{recent}"), help);
                changed = false;
            }
            Timer::after_millis(10).await;
            self.alive.feed();
            if usb::take_request() {
                board::enter_bootsel();
            }
            let Ok(raw) = self.keyboard.raw() else { continue };
            let read = self.keyboard.decode(raw);
            if read == Read::Empty {
                continue;
            }
            last = Instant::now();
            changed = true;
            let [state, code] = raw;
            let line = format!("状態{state} 番号{code:#04x} {read:?}");
            log!("{line}");
            seen.push(line);
            match read {
                Read::Key(event) if event.key == Key::Esc => escapes += 1,
                Read::Key(_) => escapes = 0,
                _ => {}
            }
        }
        self.note(&format!("キー: {}個のイベントを受け取った", seen.len()));
    }

    async fn battery(&mut self, battery: &mut PicoBattery) {
        let line = match battery.charge() {
            Ok(Some(charge)) => {
                let charging = if charge.charging { " 充電中" } else { "" };
                format!("電池: {}%{charging}", charge.percent)
            }
            Ok(None) => "電池: ないか、まだ分からない".into(),
            Err(e) => format!("電池: 読めない ({e:?})"),
        };
        self.note(&line);
        self.painter.show("3/4 電池", &line, HELP);
        self.wait().await;
    }

    async fn card(&mut self, card: &mut Card) {
        self.painter.show("4/4 SDカード", "調べています...", "");
        let line = match self.try_card(card) {
            Ok(()) => "SDカード: 日本語名の読み書きと名前の変更ができた".into(),
            Err(Error::Missing) => "SDカード: 挿さっていない".into(),
            Err(Error::Fat(umbra_fat::Error::NotFat32)) => "SDカード: FAT32ではない".into(),
            Err(e) => format!("SDカード: 失敗 {e:?}"),
        };
        self.note(&line);
    }

    fn try_card(&mut self, card: &mut Card) -> Result<(), Error> {
        let mut found = 0;
        let start = Instant::now();
        card.open()?;
        let opened = start.elapsed().as_millis();
        self.note(&format!("SDカード: {}kHz 開くのに{opened}ms", card.hz() / 1000));
        card.list("", &mut |_, _| found += 1)?;
        self.note(&format!("SDカード: 最上位に{found}個"));
        let data: Vec<u8> = (0..SAMPLE).map(|i| (i / 512 + i) as u8).collect();
        let (first, second) = (format!("{FOLDER}/試し書き.txt"), format!("{FOLDER}/前の試し.txt"));
        // 前に確かめたときのものが残っていたら、上書きする
        let start = Instant::now();
        card.replace(&second, &[&data])?;
        let written = start.elapsed().as_millis();
        let mut back = alloc::vec![0; SAMPLE];
        let start = Instant::now();
        let len = card.read(&second, 0, &mut back)?;
        let read = start.elapsed().as_millis();
        self.note(&format!("SDカード: 32KBの書き込み{written}ms 読み出し{read}ms"));
        if len != SAMPLE || back != data {
            self.note("SDカード: 読み直した内容が違う");
        }
        card.replace(&second, &[b"umbra"])?;
        if !card.rename(&second, &first)? {
            // 前回の名前が残っている。中身を入れ替えて、逆向きに変える
            card.replace(&first, &[b"umbra"])?;
        }
        if card.stat(&first)?.is_none() {
            self.note("SDカード: 名前を変えたファイルが見つからない");
        }
        Ok(())
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let Board { lcd, keyboard, mut battery, mut card, watchdog, crash, .. } =
        Board::start(spawner).await;
    let painter = Painter::new(lcd);
    let mut check = Check { painter, keyboard, alive: watchdog, result: String::new() };
    check.note(VERSION);
    if let Some((reason, _)) = crash {
        check.note(&format!("前回止まった理由: {reason}"));
        check.painter.show("前回、途中で止まりました", &reason, HELP);
        check.wait().await;
    }
    check.screen().await;
    check.keys().await;
    check.battery(&mut battery).await;
    check.card(&mut card).await;
    for line in stats::report() {
        check.note(&line);
    }
    let result = core::mem::take(&mut check.result);
    let saved = card.replace(RESULT_PATH, &[result.as_bytes()]).is_ok();
    let title = if saved {
        "結果 (.umbra/check.txt に保存)"
    } else {
        "結果 (保存できません)"
    };
    loop {
        check.painter.show(title, &result, "Enter:描き直す\nb:書き込みモード");
        while check.key().await != Some(Key::Enter) {}
    }
}

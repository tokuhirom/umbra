use std::convert::Infallible;
use std::time::Duration;

use umbra_hal::{Clock, Key, KeyEvent, Time};
use umbra_ime::Converter;
use umbra_sim::{
    Desk, FakeBattery, Frame, Meter, MeteredStorage, Meters, Method, Pace, Source, parse_sync,
};

#[cfg(target_family = "wasm")]
use crate::local::LocalStorage as Store;
#[cfg(not(target_family = "wasm"))]
use umbra_files::MemoryStorage as Store;

pub struct Web {
    desk: Desk<Box<dyn Converter>, MeteredStorage<Store>>,
    meters: Meters<FakeBattery, PageClock>,
    frame: Frame,
    /// canvas に渡す形 (メモリ上で R、G、B、A の順) の画素。
    rgba: Vec<u8>,
    dicts: Vec<Source>,
    /// 選んでいる辞書。読み込む前はモックを使う。
    dict: Source,
    method: Method,
    meter: Meter,
    /// 実機での時間を見積もるなら、その速さ。
    pace: Option<Pace>,
    /// 最後に描き直すまでの仕事に、実機でかかる時間。
    time: Option<umbra_sim::Time>,
}

impl Web {
    pub fn new() -> Self {
        let method = Method::default();
        let (dict, meter) = (Source::Mock, Meter::default());
        let storage = MeteredStorage::new(Store::default(), meter.clone());
        let mut desk = Desk::resume(storage, dict.converter(method, &meter));
        desk.app.refresh();
        let frame = Frame::new(desk.app.screen());
        let meters = Meters::new(FakeBattery::default(), PageClock::default());
        let mut web = Self {
            desk,
            meters,
            frame,
            rgba: Vec::new(),
            dicts: Vec::new(),
            dict,
            method,
            meter,
            pace: None,
            time: None,
        };
        web.refresh();
        web
    }

    /// 選んである辞書と方式のまま、保存してあるものを読み直して前回の続きを開く。
    pub fn resume(&mut self) {
        let status = self.desk.app.status();
        let storage = std::mem::take(&mut self.desk.storage().inner);
        let storage = MeteredStorage::new(storage, self.meter.clone());
        self.desk = Desk::resume(storage, self.dict.converter(self.method, &self.meter));
        self.desk.app.set_status(status);
        self.desk.app.refresh();
        self.frame = Frame::new(self.desk.app.screen());
    }

    /// 辞書を加え、[`Web::choose`] に渡す番号を返す。形式が違えば `None`。
    pub fn add_dictionary(&mut self, bytes: Vec<u8>) -> Option<usize> {
        self.dicts.push(Source::image(bytes, false)?);
        Some(self.dicts.len() - 1)
    }

    /// 辞書と変換方式を選ぶ。変換中なら同じ読みを変換し直す。
    /// `on_card` なら、語の並びを SD カードから読むものとする。
    pub fn choose(&mut self, dict: usize, on_card: bool, method: &str) -> bool {
        let (Some(&Source::Image { bytes, .. }), Some(method)) =
            (self.dicts.get(dict), Method::parse(method))
        else {
            return false;
        };
        self.dict = Source::Image { bytes, on_card };
        self.method = method;
        self.desk.app.set_converter(self.dict.converter(method, &self.meter));
        true
    }

    /// 今の時刻を受け取る。表示が変わったら真を返す。
    pub fn set_time(&mut self, time: Time) -> bool {
        self.meters.clock_mut().0 = Some(time);
        self.update_meters()
    }

    /// 最上部に出す仮の電池残量。`FakeBattery::parse` の形で渡す。
    pub fn set_battery(&mut self, text: &str) -> bool {
        let Some(battery) = FakeBattery::parse(text) else { return false };
        self.meters.set_battery(battery);
        self.update_meters();
        true
    }

    /// 最上部に出す仮の同期状態。`parse_sync` の形で渡す。
    pub fn set_sync(&mut self, text: &str) -> bool {
        let Some(sync) = parse_sync(text) else { return false };
        let mut status = self.desk.app.status();
        status.sync = sync;
        self.desk.app.set_status(status);
        true
    }

    fn update_meters(&mut self) -> bool {
        let now = self.meters.clock_mut().0.map_or(0, |time| time.unix);
        self.meters.update(&mut self.desk.app, Duration::from_secs(now))
    }

    /// 実機での時間を見積もる速さを `Pace::parse` の形で選ぶ。ほかの文字列なら見積もらない。
    pub fn set_pace(&mut self, name: &str) {
        self.pace = Pace::parse(name);
        self.meter.take();
    }

    pub fn time(&self) -> Option<umbra_sim::Time> {
        self.time
    }

    /// ブラウザの `KeyboardEvent.key` を受け取る。
    pub fn key(&mut self, name: &str, shift: bool) {
        let Some(key) = parse_key(name) else { return };
        self.meter.key();
        if self.desk.handle(KeyEvent { key, shift }) {
            self.desk.app.notify("タブを閉じて終了");
        }
    }

    /// 全体の検索を少し進める。
    pub fn search(&mut self) {
        self.desk.search();
    }

    pub fn is_searching(&self) -> bool {
        self.desk.is_searching()
    }

    pub fn autosave(&mut self) {
        self.desk.save();
    }

    pub fn suspend(&mut self) {
        self.desk.close();
    }

    pub fn text(&self) -> String {
        self.desk.app.editor().text()
    }

    pub fn name(&self) -> String {
        umbra_files::file_name(self.desk.app.path()).into()
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// 前回からの変化を画面に描く。
    pub fn refresh(&mut self) {
        let dirty = self.desk.app.refresh();
        self.meter.screen(self.desk.app.editor().take_wrapped(), &dirty);
        let work = self.meter.take();
        self.time = self.pace.map(|pace| pace.time(&work));
        self.frame.paint(self.desk.app.screen(), &dirty);
        self.rgba.clear();
        for pixel in self.frame.pixels() {
            let [_, r, g, b] = pixel.to_be_bytes();
            self.rgba.extend([r, g, b, 0xff]);
        }
    }
}

/// ページが最後に知らせてきた時刻。
#[derive(Default)]
struct PageClock(Option<Time>);

impl Clock for PageClock {
    type Error = Infallible;

    fn now(&mut self) -> Result<Option<Time>, Infallible> {
        Ok(self.0)
    }
}

fn parse_key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c @ ' '..='~'), None) = (chars.next(), chars.next()) {
        return Some(Key::Char(c));
    }
    Some(match name {
        "Enter" => Key::Enter,
        "Escape" => Key::Esc,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "Home" => Key::Home,
        "End" => Key::End,
        "F1" => Key::F(1),
        "F4" => Key::F(4),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_keys(web: &mut Web, text: &str) {
        for c in text.chars() {
            web.key(&c.to_string(), false);
        }
    }

    #[test]
    fn converts_and_saves() {
        let mut web = Web::new();
        web.desk.storage().inner.put("memo.md", "前の文章。");
        web.desk.storage().inner.put(".umbra/recent", "0\tmemo.md\n");
        web.resume();
        assert_eq!((web.name().as_str(), web.text().as_str()), ("memo.md", "前の文章。"));
        web.key("End", false);
        let before = web.rgba().to_vec();
        type_keys(&mut web, "watashinonamae ");
        web.refresh();
        assert_ne!(web.rgba(), before);
        web.key("Enter", false);
        web.autosave();
        let saved = web.desk.storage().inner.get("memo.md").unwrap();
        assert_eq!(saved, "前の文章。私の名前".as_bytes());
    }

    #[test]
    fn shows_the_time_and_fake_values() {
        let mut web = Web::new();
        let time = Time { unix: 0, utc_offset_minutes: 540 };
        assert!(web.set_time(time));
        assert!(!web.set_time(Time { unix: 59, ..time }));
        assert!(web.set_battery("7+") && web.set_sync("done"));
        assert!(!web.set_battery("101") && !web.set_sync("?"));
        web.refresh();
        let before = web.rgba().to_vec();
        // 読み直しても消えない
        web.resume();
        web.refresh();
        assert_eq!(web.rgba(), before);
        assert!(web.set_time(Time { unix: 60, ..time }));
        web.refresh();
        assert_ne!(web.rgba(), before);
    }

    #[test]
    fn ignores_keys_it_does_not_know() {
        let mut web = Web::new();
        for name in ["", "Shift", "Process", "Dead", "あ", "F5"] {
            web.key(name, false);
        }
        assert_eq!(web.text(), "");
    }

    #[test]
    fn rejects_broken_dictionaries_and_choices() {
        let mut web = Web::new();
        assert_eq!(web.add_dictionary(Vec::new()), None);
        assert_eq!(web.add_dictionary(vec![0; 1000]), None);
        assert!(!web.choose(0, false, "lattice"));
    }

    #[test]
    fn estimates_the_time_only_when_asked() {
        let mut web = Web::new();
        web.key("a", false);
        web.refresh();
        assert_eq!(web.time(), None);
        web.set_pace("typical");
        web.key("a", false);
        web.refresh();
        let typing = web.time().unwrap();
        assert!(!typing.keys.is_zero() && !typing.screen.is_zero() && typing.card.is_zero());
        web.key("Enter", false);
        web.autosave();
        web.refresh();
        assert!(!web.time().unwrap().card.is_zero());
        web.set_pace("off");
        web.refresh();
        assert_eq!(web.time(), None);
    }
}

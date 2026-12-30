use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_sim::{Desk, Frame, Meter, MeteredStorage, Method, Pace, Source, Time};

#[cfg(target_family = "wasm")]
use crate::local::LocalStorage as Store;
#[cfg(not(target_family = "wasm"))]
use umbra_files::MemoryStorage as Store;

pub struct Web {
    desk: Desk<Box<dyn Converter>, MeteredStorage<Store>>,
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
    time: Option<Time>,
}

impl Web {
    pub fn new() -> Self {
        let method = Method::default();
        let (dict, meter) = (Source::Mock, Meter::default());
        let storage = MeteredStorage::new(Store::default(), meter.clone());
        let mut desk = Desk::resume(storage, dict.converter(method, &meter));
        desk.app.refresh();
        let frame = Frame::new(desk.app.screen());
        let mut web = Self {
            desk,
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
        let storage = std::mem::take(&mut self.desk.storage().inner);
        let storage = MeteredStorage::new(storage, self.meter.clone());
        self.desk = Desk::resume(storage, self.dict.converter(self.method, &self.meter));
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

    /// 実機での時間を見積もる速さを `Pace::parse` の形で選ぶ。ほかの文字列なら見積もらない。
    pub fn set_pace(&mut self, name: &str) {
        self.pace = Pace::parse(name);
        self.meter.take();
    }

    pub fn time(&self) -> Option<Time> {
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

use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_ime::image::ImageDictionary;
use umbra_ime::mock::MockDictionary;
use umbra_sim::{App, Effect, Frame, Method};

/// 終了まで置いたままにする辞書。実機の Flash と同じ扱い。
type Dict = ImageDictionary<'static, &'static [u8]>;

pub struct Web {
    app: App<Box<dyn Converter>>,
    frame: Frame,
    /// canvas に渡す形 (メモリ上で R、G、B、A の順) の画素。
    rgba: Vec<u8>,
    dicts: Vec<&'static [u8]>,
    /// 選んでいる辞書。読み込む前はモックを使う。
    dict: Option<usize>,
    method: Method,
}

impl Web {
    pub fn new() -> Self {
        let method = Method::default();
        let mut app = App::new(NAME, "", method.with(MockDictionary));
        app.refresh();
        let frame = Frame::new(app.screen());
        let mut web = Self { app, frame, rgba: Vec::new(), dicts: Vec::new(), dict: None, method };
        web.refresh();
        web
    }

    /// 選んである辞書と方式のまま、`text` を開き直す。
    pub fn open(&mut self, text: &str) {
        self.app = App::new(NAME, text, self.converter());
        self.app.refresh();
        self.frame = Frame::new(self.app.screen());
        self.refresh();
    }

    /// 辞書を加え、[`Web::choose`] に渡す番号を返す。形式が違えば `None`。
    pub fn add_dictionary(&mut self, bytes: Vec<u8>) -> Option<usize> {
        ImageDictionary::from_bytes(&bytes)?;
        self.dicts.push(bytes.leak());
        Some(self.dicts.len() - 1)
    }

    /// 辞書と変換方式を選ぶ。変換中なら同じ読みを変換し直す。
    pub fn choose(&mut self, dict: usize, method: &str) -> bool {
        let Some(method) = Method::parse(method).filter(|_| dict < self.dicts.len()) else {
            return false;
        };
        self.dict = Some(dict);
        self.method = method;
        self.app.set_converter(self.converter());
        self.refresh();
        true
    }

    /// ブラウザの `KeyboardEvent.key` を受け取る。文章を保存する操作なら真を返す。
    pub fn key(&mut self, name: &str, shift: bool) -> bool {
        let Some(key) = parse_key(name) else { return false };
        let effect = self.app.handle(KeyEvent { key, shift });
        match effect {
            Some(Effect::Sync) => self.app.notify("同期はまだ使えません"),
            Some(Effect::Quit) => self.app.notify("タブを閉じて終了 (文章は残ります)"),
            Some(Effect::Save) | None => {}
        }
        self.refresh();
        effect == Some(Effect::Save)
    }

    /// 保存の結果を画面に出す。
    pub fn saved(&mut self, ok: bool) {
        if ok {
            self.app.mark_saved();
        } else {
            self.app.notify("保存できませんでした");
        }
        self.refresh();
    }

    pub fn text(&self) -> String {
        self.app.editor().text()
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    fn converter(&self) -> Box<dyn Converter> {
        match self.dict {
            None => self.method.with(MockDictionary),
            Some(i) => {
                self.method.with(Dict::from_bytes(self.dicts[i]).expect("加えるときに確かめた"))
            }
        }
    }

    fn refresh(&mut self) {
        let dirty = self.app.refresh();
        self.frame.paint(self.app.screen(), &dirty);
        self.rgba.clear();
        for pixel in self.frame.pixels() {
            let [_, r, g, b] = pixel.to_be_bytes();
            self.rgba.extend([r, g, b, 0xff]);
        }
    }
}

const NAME: &str = "memo.md";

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
            assert!(!web.key(&c.to_string(), false));
        }
    }

    #[test]
    fn converts_and_saves() {
        let mut web = Web::new();
        web.open("前の文章。");
        web.key("End", false);
        let before = web.rgba().to_vec();
        type_keys(&mut web, "watashinonamae ");
        assert_ne!(web.rgba(), before);
        web.key("Enter", false);
        assert_eq!(web.text(), "前の文章。私の名前");
        web.key("Escape", false);
        assert!(web.key("s", false));
        web.saved(true);
        assert!(!web.app.editor().is_modified());
    }

    #[test]
    fn ignores_keys_it_does_not_know() {
        let mut web = Web::new();
        for name in ["", "Shift", "Process", "Dead", "あ", "F5"] {
            assert!(!web.key(name, false), "{name}");
        }
        assert_eq!(web.text(), "");
    }

    #[test]
    fn rejects_broken_dictionaries_and_choices() {
        let mut web = Web::new();
        assert_eq!(web.add_dictionary(Vec::new()), None);
        assert_eq!(web.add_dictionary(vec![0; 1000]), None);
        assert!(!web.choose(0, "lattice"));
    }
}

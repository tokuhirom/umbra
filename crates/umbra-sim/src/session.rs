use std::path::{Path, PathBuf};

use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_sim::{App, Converters, Effect};

pub type SimApp = App<Box<dyn Converter>>;

/// アプリに、PC でのファイルの読み書きと変換器の切り替えを足したもの。
pub struct Session {
    pub app: SimApp,
    path: Option<PathBuf>,
    converters: Converters,
}

impl Session {
    pub fn new(path: Option<PathBuf>, converters: Converters) -> Result<Self, String> {
        let text = match &path {
            Some(p) => match std::fs::read_to_string(p) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(format!("{}: {e}", p.display())),
            },
            None => String::new(),
        };
        let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy());
        let app = App::new(name.as_deref().unwrap_or("(無題)"), &text, converters.build());
        // 辞書を開くときの読み出しは数えない
        converters.take_reads();
        Ok(Self { app, path, converters })
    }

    /// 終了するなら真を返す。
    pub fn handle(&mut self, event: KeyEvent) -> bool {
        // シミュレータだけの機能なので、アプリには渡さない
        match event.key {
            Key::F(2) => self.converters.next_method(),
            Key::F(3) => self.converters.next_dict(),
            _ => return self.app.handle(event).is_some_and(|e| self.perform(e)),
        }
        self.app.set_converter(self.converters.build());
        false
    }

    fn perform(&mut self, effect: Effect) -> bool {
        match effect {
            Effect::Quit => return true,
            Effect::Sync => self.app.notify("同期はまだ使えません"),
            Effect::Save => match &self.path {
                None => self.app.notify("保存先がありません (起動時にファイルを指定)"),
                Some(p) => match std::fs::write(p, self.app.editor().text()) {
                    Ok(()) => self.app.mark_saved(),
                    Err(e) => self.app.notify(&format!("保存失敗: {e}")),
                },
            },
        }
        false
    }

    /// 未保存の文章があれば、元のファイルとは別の名前で残し、その場所を返す。
    pub fn rescue(&self) -> std::io::Result<Option<PathBuf>> {
        if !self.app.editor().is_modified() {
            return Ok(None);
        }
        let base = self.path.as_deref().unwrap_or(Path::new("umbra")).as_os_str();
        // 前に残したものは上書きしない
        for i in 1.. {
            let mut name = base.to_owned();
            name.push(format!(".unsaved{i}"));
            let path = PathBuf::from(name);
            match std::fs::File::create_new(&path) {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(self.app.editor().text().as_bytes())?;
                    return Ok(Some(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    /// 選んでいる方式と辞書、描き直した量、前回からの SD の読み出し回数。
    pub fn describe(&self, dirty: &[Rect]) -> String {
        let area: u32 = dirty.iter().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
        let percent = f64::from(area) * 100.0 / f64::from(SCREEN_WIDTH) / f64::from(SCREEN_HEIGHT);
        let sd = match self.converters.take_reads() {
            0 => String::new(),
            n => format!("、SD {n} 回"),
        };
        let label = self.converters.label();
        format!("{label}、描き直し {} 個 / 画面の {percent:.1}%{sd}", dirty.len())
    }
}

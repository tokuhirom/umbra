use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Key, KeyEvent};
use umbra_ime::Converter;
use umbra_sim::{App, Converters, Desk, MeteredStorage, Pace, Time};

use crate::disk::DiskStorage;

pub type SimApp = App<Box<dyn Converter>>;

/// 保管フォルダをつないだアプリに、変換器の切り替えを足したもの。
pub struct Session {
    desk: Desk<Box<dyn Converter>, MeteredStorage<DiskStorage>>,
    converters: Converters,
    pace: Option<Pace>,
    started: Instant,
}

impl Session {
    /// `path` がフォルダなら保管フォルダとして開き、`resume` なら前回の続きから始める。
    /// ファイルなら、それがあるフォルダを保管フォルダにする。
    pub fn new(
        path: &Path,
        resume: bool,
        converters: Converters,
        pace: Option<Pace>,
    ) -> Result<Self, String> {
        let converter = converters.build();
        let folder =
            |root: PathBuf| MeteredStorage::new(DiskStorage::new(root), converters.meter().clone());
        let desk = if path.is_dir() {
            let storage = folder(path.into());
            if resume { Desk::resume(storage, converter) } else { Desk::blank(storage, converter) }
        } else {
            let fail = |e: &str| format!("{}: {e}", path.display());
            let name = path.file_name().and_then(|n| n.to_str());
            let name = name.ok_or_else(|| fail("ファイル名を読めません"))?;
            let dir = match path.parent() {
                Some(dir) if dir != Path::new("") => dir,
                _ => Path::new("."),
            };
            Desk::open(folder(dir.into()), converter, name).map_err(|e| fail(&e))?
        };
        // 起動するときの読み出しは数えない
        converters.meter().take();
        Ok(Self { desk, converters, pace, started: Instant::now() })
    }

    pub fn app(&mut self) -> &mut SimApp {
        &mut self.desk.app
    }

    /// 終了するなら真を返す。
    pub fn handle(&mut self, event: KeyEvent) -> bool {
        self.converters.meter().key();
        // シミュレータだけの機能なので、アプリには渡さない
        match event.key {
            Key::F(2) => self.converters.next_method(),
            Key::F(3) => self.converters.next_dict(),
            _ => return self.desk.handle(event),
        }
        self.desk.app.set_converter(self.converters.build());
        false
    }

    /// 打っていない間に呼ぶ。自動保存を試みたら真を返す。
    pub fn tick(&mut self) -> bool {
        self.desk.tick(self.started.elapsed())
    }

    /// 止められない終わり方をするときに、文章を残す。元のファイルに保存できなければ別の場所に書く。
    pub fn close(&mut self) -> Result<(), String> {
        if self.desk.close() {
            return Ok(());
        }
        let text = self.desk.app.editor().text();
        let path = self.desk.app.path();
        let name = if path.is_empty() { "umbra" } else { umbra_files::file_name(path) };
        match rescue(&std::env::temp_dir().join(name), &text) {
            Ok(path) => Err(format!("保存できなかった文章を {} に残しました", path.display())),
            Err(e) => Err(format!("文章を残せませんでした: {e}\n\n{text}")),
        }
    }

    /// 画面を組み立て直し、描き直す矩形と、前回からの仕事に実機でかかる時間を返す。
    pub fn refresh(&mut self) -> Update {
        let dirty = self.desk.app.refresh();
        let meter = self.converters.meter();
        meter.screen(self.desk.app.editor().take_wrapped(), &dirty);
        let work = meter.take();
        Update { dirty, sd_reads: work.sd_reads, time: self.pace.map(|pace| pace.time(&work)) }
    }

    /// 選んでいる方式と辞書、描き直した量、SD の読み出し回数、実機での時間。
    pub fn describe(&self, update: &Update) -> String {
        let dirty = &update.dirty;
        let area: u32 = dirty.iter().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
        let percent = f64::from(area) * 100.0 / f64::from(SCREEN_WIDTH) / f64::from(SCREEN_HEIGHT);
        let sd = match update.sd_reads {
            0 => String::new(),
            n => format!("、SD {n} 回"),
        };
        let label = self.converters.label();
        let time = update.time.map_or(String::new(), |time| format!("、{time}"));
        format!("{label}、描き直し {} 個 / 画面の {percent:.1}%{sd}{time}", dirty.len())
    }
}

/// 画面を組み立て直した結果。
pub struct Update {
    pub dirty: Vec<Rect>,
    sd_reads: u64,
    time: Option<Time>,
}

impl Update {
    /// 処理を始めた時刻 `start` から、実機と同じだけ時間がたつまで待つ。
    pub fn wait(&self, start: Instant) {
        let time = self.time.map_or(Duration::ZERO, |time| time.total());
        std::thread::sleep(time.saturating_sub(start.elapsed()));
    }
}

/// 前に残したものを上書きしない名前で書き、その場所を返す。
fn rescue(base: &Path, text: &str) -> std::io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let mut name = base.as_os_str().to_owned();
        name.push(format!(".unsaved{number}"));
        let path = PathBuf::from(name);
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(text.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    }
}

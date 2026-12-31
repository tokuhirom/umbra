//! 決まった操作での仕事量を記録と比べ、描き直しすぎや SD の読みすぎに気付けるようにする。
//!
//! 意図した変化なら `UMBRA_UPDATE=1 cargo test -p umbra-sim --test work` で記録を書き直し、
//! 差を確かめてからコミットする。

use std::fmt::Write;
use std::path::Path;
use std::time::Duration;

use umbra_files::MemoryStorage;
use umbra_hal::KeyEvent;
use umbra_ime::Converter;
use umbra_sim::{AUTOSAVE_AFTER, Desk, MeteredStorage, Options, Pace, Work, parse_script};

struct Device {
    desk: Desk<Box<dyn Converter>, MeteredStorage<MemoryStorage>>,
    meter: umbra_sim::Meter,
}

impl Device {
    fn new(text: &str) -> Self {
        let converters = Options::default().load().unwrap();
        let mut files = MemoryStorage::default();
        files.put("a.md", text);
        files.put("b.md", "別の文章。\n");
        files.put(".umbra/recent", "0\ta.md\n");
        let meter = converters.meter().clone();
        let desk = Desk::resume(MeteredStorage::new(files, meter.clone()), converters.build());
        let mut device = Self { desk, meter };
        device.work();
        device
    }

    fn work(&mut self) -> Work {
        let dirty = self.desk.app.refresh();
        self.meter.screen(self.desk.app.editor().take_wrapped(), &dirty);
        self.meter.take()
    }

    fn press(&mut self, event: KeyEvent) -> Work {
        self.meter.key();
        assert!(!self.desk.handle(event));
        self.work()
    }

    fn autosave(&mut self) -> Work {
        assert!(!self.desk.tick(Duration::ZERO));
        assert!(self.desk.tick(AUTOSAVE_AFTER));
        self.work()
    }
}

fn line(name: &str, work: &Work) -> String {
    format!(
        "{name}: 画素 {}、矩形 {}、命令 {} 千、SD 読み {} 書き {}\n",
        work.pixels,
        work.blits,
        work.instructions.div_ceil(1000),
        work.sd_reads,
        work.sd_writes
    )
}

fn milliseconds(work: &Work) -> u128 {
    Pace::TYPICAL.time(work).total().as_millis()
}

const TYPING: &str = "watashinonamaehanakanodesu";

#[test]
fn work_matches_the_record() {
    let mut device = Device::new(&"十六行より長い文章。\n".repeat(40));
    let mut record = String::new();
    let steps = [
        TYPING,
        "<space><right><space><enter>",
        "<enter><down><right><bs>",
        // 画面の下端を越えて送る
        "<down><down><down><down><down><down><down><down><down><down><down><down><down><down><down>",
        "<esc>s",
        "<esc>o<down><enter>",
        "<esc>fbetsu<enter><enter><esc>",
    ];
    for script in steps {
        writeln!(record, "# {script}").unwrap();
        for event in parse_script(script).unwrap() {
            let work = device.press(event);
            record += &line(&format!("{:?}", event.key), &work);
        }
    }
    device.press(parse_script("-").unwrap()[0]);
    device.press(parse_script("<enter>").unwrap()[0]);
    record += "# 自動保存\n";
    record += &line("5 秒後", &device.autosave());

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/work.txt");
    if std::env::var_os("UMBRA_UPDATE").is_some() {
        std::fs::write(&path, &record).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap();
    for (i, (new, old)) in record.lines().zip(expected.lines()).enumerate() {
        assert_eq!(new, old, "{} 行目。意図した変化なら UMBRA_UPDATE=1 で書き直す", i + 1);
    }
    assert_eq!(record.lines().count(), expected.lines().count());
}

/// 記録を書き直すだけでは越えられない上限。
#[test]
fn typing_stays_within_the_limits() {
    let mut device = Device::new(&"ふつうの長さの段落が続く文章。".repeat(8));
    for event in parse_script(TYPING).unwrap() {
        let work = device.press(event);
        // 読みを打つ間は、ドックの 1 文字ぶんだけを描き、SD には触らない
        assert!(work.pixels <= 16 * 22, "{event:?}: {work:?}");
        assert_eq!((work.sd_reads, work.sd_writes), (0, 0));
        assert!(milliseconds(&work) <= 40, "{event:?}: {work:?}");
    }
    for event in parse_script("<space><right><space><enter>").unwrap() {
        let work = device.press(event);
        assert!(milliseconds(&work) <= 100, "{event:?}: {work:?}");
    }
}

/// 改行のない長い段落でも、打鍵とカーソル移動の計算が段落の長さに比例しない。
#[test]
fn long_paragraphs_do_not_slow_down_typing() {
    let mut device = Device::new(&"改行を入れずに続けた、長い段落の文章。".repeat(500));
    let script = ["<down>".repeat(40), "a<enter>".repeat(20), "<up>".repeat(40)].concat();
    for event in parse_script(&script).unwrap() {
        let work = device.press(event);
        let pixels = 52 * work.pixels;
        assert!(work.instructions - pixels <= 600_000, "{event:?}: {work:?}");
    }
}

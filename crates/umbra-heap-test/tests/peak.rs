//! 上限の長さの文章を扱う間に、アプリが使うヒープの最大量。
//!
//! 数字を見るには `cargo test -p umbra-heap-test -- --nocapture`。64 ビットの PC で測るので、ポインタを
//! 多く持つものは実機より大きめに出る。確保し直しは、組み込み用のアロケータと同じく、新しい場所を
//! 取って写してから古いほうを返すものとして数える。
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use umbra_files::{MAX_LEN, MemoryStorage};
use umbra_gate::Gate;
use umbra_hal::{BleLink, Key, KeyEvent, Stat, Storage};
use umbra_ime::LatticeConverter;
use umbra_ime::mock::MockDictionary;
use umbra_sim::{Desk, parse_script};

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static COUNTING: AtomicBool = AtomicBool::new(false);

struct Counter;

// SAFETY: 確保と解放は System にそのまま任せる。realloc は既定の実装 (取って、写して、返す) を使う。
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            let used = USED.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(used, Relaxed);
        }
        // SAFETY: 呼び出し側の約束をそのまま渡す
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Relaxed) {
            USED.fetch_sub(layout.size(), Relaxed);
        }
        // SAFETY: 呼び出し側の約束をそのまま渡す
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// 相手のスマホ。スマホの分は RAM の使用量に数えない。
struct Phone {
    gate: Gate<MemoryStorage, MemoryStorage>,
    replies: VecDeque<Vec<u8>>,
}

impl Phone {
    fn uncounted<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let counting = COUNTING.swap(false, Relaxed);
        let result = f(self);
        COUNTING.store(counting, Relaxed);
        result
    }
}

impl BleLink for Phone {
    type Error = ();

    fn max_write_len(&self) -> usize {
        244
    }

    fn can_write(&mut self) -> bool {
        self.replies.len() < 4
    }

    fn write(&mut self, data: &[u8]) -> Result<(), ()> {
        self.uncounted(|phone| {
            let mut buf = [0; 512];
            if let Some(reply) = phone.gate.receive(data, 1_798_630_000, 540) {
                let len = reply.encode(&mut buf).unwrap();
                phone.replies.push_back(buf[..len].into());
            }
        });
        Ok(())
    }

    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, ()> {
        Ok(self.uncounted(|phone| {
            let reply = phone.replies.pop_front()?;
            buf[..reply.len()].copy_from_slice(&reply);
            Some(reply.len())
        }))
    }
}

#[global_allocator]
static COUNTER: Counter = Counter;

/// SD カードの代わり。中身の分は RAM の使用量に数えない。
struct Card(MemoryStorage);

type Broken = <MemoryStorage as Storage>::Error;

impl Card {
    fn uncounted<T>(&mut self, f: impl FnOnce(&mut MemoryStorage) -> T) -> T {
        let counting = COUNTING.swap(false, Relaxed);
        let result = f(&mut self.0);
        COUNTING.store(counting, Relaxed);
        result
    }
}

impl Storage for Card {
    type Error = Broken;

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Broken> {
        self.uncounted(|s| s.stat(path))
    }

    fn list(&mut self, dir: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Broken> {
        // 渡した先で確保するものだけを数える
        let counting = COUNTING.load(Relaxed);
        self.uncounted(|s| {
            s.list(dir, &mut |name, folder| {
                COUNTING.store(counting, Relaxed);
                each(name, folder);
                COUNTING.store(false, Relaxed);
            })
        })
    }

    fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Broken> {
        self.uncounted(|s| s.read(path, offset, buf))
    }

    fn create(&mut self, path: &str) -> Result<bool, Broken> {
        self.uncounted(|s| s.create(path))
    }

    fn append(&mut self, path: &str, data: &[u8]) -> Result<(), Broken> {
        self.uncounted(|s| s.append(path, data))
    }

    fn replace(&mut self, path: &str, data: &[&[u8]]) -> Result<(), Broken> {
        self.uncounted(|s| s.replace(path, data))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<bool, Broken> {
        self.uncounted(|s| s.rename(from, to))
    }

    fn replace_with(&mut self, from: &str, to: &str) -> Result<(), Broken> {
        self.uncounted(|s| s.replace_with(from, to))
    }
}

fn press(desk: &mut Desk<LatticeConverter<MockDictionary>, Card>, script: &str) {
    for event in parse_script(script).unwrap() {
        assert!(!desk.handle(event));
        desk.app.refresh();
    }
}

/// 上限の長さの原稿を開いたまま、同じ長さのものを受け取っても、本文の場所は増えない。
fn sync_with_the_longest_text(long: &str) -> usize {
    let mut folder = MemoryStorage::default();
    folder.put("a.md", long.replacen('あ', "い", 1));
    for i in 0..300 {
        folder.put(&format!("スマホで書いた長めの名前の原稿{i:03}.md"), "い");
    }
    let gate = Gate::new(folder, MemoryStorage::default()).unwrap();
    let mut phone = Phone { gate, replies: VecDeque::with_capacity(8) };
    let mut card = MemoryStorage::default();
    card.put("a.md", long);
    for i in 0..300 {
        card.put(&format!("カードにもとからある原稿{i:03}.md"), "い");
    }
    COUNTING.store(true, Relaxed);
    let mut desk = Desk::resume(Card(card), LatticeConverter::new(MockDictionary));
    desk.enable_sync();
    press(&mut desk, "<esc>o<enter>");
    assert_eq!(desk.app.path(), "a.md");
    report("同期の前");
    press(&mut desk, "<esc>y");
    let mut now = Duration::ZERO;
    while desk.wants_link() {
        desk.pump(now, &mut phone);
        now += Duration::from_millis(1);
    }
    let peak = report("同期");
    COUNTING.store(false, Relaxed);
    assert!(!desk.sync_failed());
    assert!(desk.app.editor().text().starts_with('い'));
    let card = &desk.storage().0;
    assert_eq!(card.paths().filter(|path| !path.starts_with('.')).count(), 602);
    drop(desk);
    PEAK.store(0, Relaxed);
    USED.store(0, Relaxed);
    peak
}

/// 直前から今までの最大量 (KiB) を出し、数え直す。
fn report(label: &str) -> usize {
    let peak = PEAK.swap(USED.load(Relaxed), Relaxed);
    COUNTING.store(false, Relaxed);
    println!("{label}: {:.1} KiB", peak as f64 / 1024.0);
    COUNTING.store(true, Relaxed);
    peak
}

#[test]
fn peak_heap_with_the_longest_texts() {
    let mut card = MemoryStorage::default();
    // 折り返しの計算も含むよう、段落に分ける
    let paragraph = "あ".repeat(199) + "\n";
    let long = paragraph.repeat(MAX_LEN / paragraph.len());
    let syncing = sync_with_the_longest_text(&long);
    card.put("a.md", long.as_str());
    card.put("b.md", long.as_str());
    // 長く同期していないときの、未送信の一覧
    let digest = "0123456789abcdef".repeat(4);
    let unsent = (0..300).map(|i| format!("{digest}\t日記/ある日の日記その{i:04}.md\n"));
    card.put(".umbra/unsent", unsent.collect::<String>());
    COUNTING.store(true, Relaxed);

    let mut desk = Desk::resume(Card(card), LatticeConverter::new(MockDictionary));
    let mut peak = report("起動");
    press(&mut desk, "<esc>o<enter>");
    peak = peak.max(report("開く"));
    assert_eq!(desk.app.path(), "a.md");
    // 開いた直後の場所はぴったりなので、確保し直しが起きるならここ
    press(&mut desk, "<esc>o<esc>- watashinonamae<space><enter>");
    peak = peak.max(report("打つ"));
    press(&mut desk, "<esc>s");
    peak = peak.max(report("保存"));
    press(&mut desk, "- <esc>o<down><enter>");
    peak = peak.max(report("切り替え"));
    assert_eq!(desk.app.path(), "b.md");
    // 上限まで打つ
    while desk.app.editor().buffer().len() < MAX_LEN {
        desk.handle(KeyEvent { key: Key::Char('-'), shift: false });
    }
    peak = peak.max(report("上限まで打つ"));
    press(&mut desk, "<esc>s");

    // 1 文字ずつ消し続ける。Undo の履歴は、操作の数でも増える
    for _ in 0..5000 {
        desk.handle(KeyEvent { key: Key::Backspace, shift: false });
    }
    peak = peak.max(report("消し続ける"));
    press(&mut desk, "<esc>s");

    // 全体の検索で、上限まで見つける
    COUNTING.store(false, Relaxed);
    for i in 0..300 {
        desk.storage().0.put(&format!("検索/{}{i:03}.md", "長".repeat(56)), "い\n".repeat(50));
    }
    COUNTING.store(true, Relaxed);
    press(&mut desk, "<esc>ofi<enter><enter>");
    while desk.is_searching() {
        desk.search();
        desk.app.refresh();
    }
    assert_eq!(desk.app.finder().unwrap().hits().len(), 100);
    peak = peak.max(report("全体を検索"));
    press(&mut desk, "<esc><esc>");

    desk.storage().uncounted(|s| {
        for i in 0..1200 {
            s.put(&format!("一覧に出す長めの名前のファイル{i:04}.md"), "");
        }
    });
    press(&mut desk, "<esc>o");
    peak = peak.max(report("大きなフォルダの一覧"));
    // 出し直すときに、前の一覧と並ばない
    press(&mut desk, "<end>dy");
    peak = peak.max(report("一覧から消す"));

    assert!(syncing < MAX_LEN + 40 * 1024, "{syncing}");
    // 本文の場所 1 つと、本文によらないもの (未送信の一覧、ファイルの一覧、Undo、画面の控えなど)
    assert!(peak < MAX_LEN + 144 * 1024, "{peak}");
}

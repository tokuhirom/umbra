//! 書いた文章が、保存と `Esc` `y` で相手に届くこと。

use std::collections::VecDeque;
use std::time::Duration;

use umbra_files::MemoryStorage;
use umbra_gate::Gate;
use umbra_hal::{BleLink, Time};
use umbra_ime::LatticeConverter;
use umbra_ime::mock::MockDictionary;
use umbra_sim::{AUTOSAVE_AFTER, Desk, parse_script};
use umbra_sync::SyncState;

type TestDesk = Desk<LatticeConverter<MockDictionary>, MemoryStorage>;

const NOW: Time = Time { unix: 1_798_630_000, utc_offset_minutes: 540 };

fn desk(storage: MemoryStorage) -> TestDesk {
    let mut desk = Desk::resume(storage, LatticeConverter::new(MockDictionary));
    desk.enable_sync();
    desk
}

fn press(desk: &mut TestDesk, script: &str) {
    for event in parse_script(script).unwrap() {
        assert!(!desk.handle(event));
    }
}

fn dock(desk: &mut TestDesk) -> String {
    desk.app.refresh();
    let row = desk.app.screen().dock.row(0);
    row.iter().map(|c| c.ch).filter(|&c| c != '\0').collect::<String>().trim_end().into()
}

fn state(desk: &TestDesk) -> SyncState {
    desk.app.status().sync
}

/// 相手の Android。
struct Phone {
    gate: Gate<MemoryStorage, MemoryStorage>,
    replies: VecDeque<Vec<u8>>,
    /// あと何回受け取れるか。使い切ると切れる。
    left: usize,
}

impl Phone {
    fn new() -> Self {
        let gate = Gate::new(MemoryStorage::default(), MemoryStorage::default()).unwrap();
        Self { gate, replies: VecDeque::new(), left: usize::MAX }
    }

    fn text(&mut self, path: &str) -> Option<&str> {
        self.gate.vault().get(path).map(|data| str::from_utf8(data).unwrap())
    }
}

impl BleLink for Phone {
    type Error = ();

    fn max_write_len(&self) -> usize {
        244
    }

    fn can_write(&mut self) -> bool {
        // 送りかけのところでも、いったん戻る
        self.replies.is_empty()
    }

    fn write(&mut self, data: &[u8]) -> Result<(), ()> {
        self.left = self.left.checked_sub(1).ok_or(())?;
        if let Some(reply) = self.gate.receive(data, NOW.unix, NOW.utc_offset_minutes) {
            let mut buf = [0; 512];
            let len = reply.encode(&mut buf).unwrap();
            self.replies.push_back(buf[..len].into());
        }
        Ok(())
    }

    fn poll_notification(&mut self, buf: &mut [u8]) -> Result<Option<usize>, ()> {
        let Some(reply) = self.replies.pop_front() else { return Ok(None) };
        buf[..reply.len()].copy_from_slice(&reply);
        Ok(Some(reply.len()))
    }
}

fn connect(desk: &mut TestDesk, phone: &mut Phone) {
    let mut now = Duration::ZERO;
    while desk.wants_link() {
        desk.pump(now, phone);
        now += Duration::from_millis(100);
        assert!(now < Duration::from_secs(60), "the sync never ends");
    }
}

#[test]
fn sends_what_was_written() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    assert_eq!(state(&d), SyncState::Done);
    press(&mut d, "watashinonamae<space><enter>");
    assert_eq!(state(&d), SyncState::Pending);
    press(&mut d, "<esc>y");
    assert_eq!((state(&d), dock(&mut d).as_str()), (SyncState::Sending, "スマホを探しています"));
    connect(&mut d, &mut phone);
    assert_eq!((state(&d), dock(&mut d).as_str()), (SyncState::Done, "同期しました"));
    assert_eq!(phone.text("無題.md"), Some("私の名前"));
    assert_eq!((d.take_time(), d.take_time()), (Some(NOW), None));

    // 書き足すと、同じファイルが新しくなる
    press(&mut d, "- ");
    assert_eq!(state(&d), SyncState::Pending);
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(phone.text("無題.md"), Some("私の名前- "));
    assert_eq!(phone.gate.vault().paths().count(), 1);
}

#[test]
fn remembers_autosaved_manuscripts_across_restarts() {
    let mut d = desk(MemoryStorage::default());
    press(&mut d, "- ");
    d.tick(Duration::ZERO);
    assert!(d.tick(AUTOSAVE_AFTER));
    press(&mut d, "<esc>n");
    press(&mut d, "- <enter>");
    press(&mut d, "- - ");
    assert!(d.close());

    let (mut d, mut phone) = (desk(d.storage().clone()), Phone::new());
    assert_eq!(state(&d), SyncState::Pending);
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(phone.text("無題.md"), Some("- "));
    assert_eq!(phone.gate.vault().paths().count(), 2);
    assert_eq!(state(&d), SyncState::Done);
}

#[test]
fn a_broken_connection_can_be_retried() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, &"- ".repeat(3000));
    press(&mut d, "<esc>y");
    d.link_lost();
    assert_eq!((state(&d), dock(&mut d).as_str()), (SyncState::Failed, "スマホが見つかりません"));
    phone.left = 10;
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!((state(&d), dock(&mut d).as_str()), (SyncState::Failed, "同期が途中で切れました"));
    assert_eq!(phone.text("無題.md"), None);
    phone.left = usize::MAX;
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(state(&d), SyncState::Done);
    assert_eq!(phone.text("無題.md"), Some("- ".repeat(3000).as_str()));
}

#[test]
fn text_written_while_sending_is_kept_for_the_next_sync() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, &"- ".repeat(6000));
    press(&mut d, "<esc>y");
    d.pump(Duration::ZERO, &mut phone);
    assert_eq!(state(&d), SyncState::Sending);
    press(&mut d, "- ");
    connect(&mut d, &mut phone);
    assert_eq!(state(&d), SyncState::Pending);
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(phone.text("無題.md"), Some("- ".repeat(6001).as_str()));
}

#[test]
fn keeps_what_was_written_on_the_phone() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, "- <esc>y");
    connect(&mut d, &mut phone);
    phone.gate.vault().put("無題.md", "スマホで書いた");
    press(&mut d, "- <esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(dock(&mut d), "両方で変わった原稿は、両方を残しました");
    assert_eq!(phone.text("無題.md"), Some("スマホで書いた"));
    assert_eq!(phone.text("無題 (PicoCalc).md"), Some("- - "));
    // PicoCalc でも同じ形になり、開いていた原稿の画面も変わる
    assert_eq!(d.app.editor().text(), "スマホで書いた");
    assert_eq!(d.storage().get("無題 (PicoCalc).md"), Some(&b"- - "[..]));
    assert_eq!(state(&d), SyncState::Done);
}

#[test]
fn changes_on_the_phone_show_up_in_the_open_manuscript() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, "- <esc>nb<enter><enter>- - - <esc>y");
    connect(&mut d, &mut phone);
    phone.gate.vault().put("b.md", "- - スマホで書いた");
    phone.gate.vault().put("c.md", "新しい");
    press(&mut d, "<left><esc>y");
    let cursor = d.app.editor().cursor();
    connect(&mut d, &mut phone);
    assert_eq!(dock(&mut d), "スマホの変更を受け取りました");
    assert_eq!(d.app.editor().text(), "- - スマホで書いた");
    assert!(d.app.editor().cursor() <= cursor && !d.app.editor().is_modified());
    assert_eq!(d.storage().get("c.md"), Some("新しい".as_bytes()));

    // 続きを書いて保存しても、ほかで書き換えられたことにはならない
    press(&mut d, "<end>- <esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(phone.text("b.md"), Some("- - スマホで書いた- "));
    assert_eq!(phone.gate.vault().paths().count(), 3);

    // 開いている原稿をスマホで消した
    phone.gate.vault().remove("b.md");
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("", ""));
    assert_eq!(d.storage().get(".trash/b.md"), Some("- - スマホで書いた- ".as_bytes()));
    assert_eq!(state(&d), SyncState::Done);
}

/// 書いている途中や変換の途中の原稿は、受け取っても入れ替えない。
#[test]
fn the_manuscript_being_written_is_not_replaced() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, "- <esc>y");
    connect(&mut d, &mut phone);
    phone.gate.vault().put("無題.md", "スマホで書いた");
    press(&mut d, "<esc>yka");
    connect(&mut d, &mut phone);
    assert_eq!((d.app.editor().text().as_str(), dock(&mut d).as_str()), ("- ", "か"));
    press(&mut d, "<enter>");
    press(&mut d, "<esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(phone.text("無題.md"), Some("スマホで書いた"));
    assert_eq!(phone.text("無題 (PicoCalc).md"), Some("- か"));
    assert_eq!(d.app.editor().text(), "スマホで書いた");
}

#[test]
fn renaming_and_deleting_reach_the_phone() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, "- <esc>nb<enter><enter>- - <esc>y");
    connect(&mut d, &mut phone);
    press(&mut d, "<esc>or<bs>c<enter><enter><down>dy");
    assert_eq!(state(&d), SyncState::Pending);
    phone.gate.vault().put("無題.md", "スマホで書いた");
    press(&mut d, "<esc><esc>y");
    connect(&mut d, &mut phone);
    assert_eq!(state(&d), SyncState::Done);
    assert_eq!(dock(&mut d), "スマホで書き換えた原稿は残しました");
    assert_eq!(phone.text("b.md"), None);
    assert_eq!(phone.text("c.md"), Some("- - "));
    assert_eq!(phone.text("無題.md"), Some("スマホで書いた"));
}

#[test]
fn the_result_does_not_hide_candidates() {
    let (mut d, mut phone) = (desk(MemoryStorage::default()), Phone::new());
    press(&mut d, "- <esc>yame<space>");
    let candidates = dock(&mut d);
    connect(&mut d, &mut phone);
    assert_eq!(dock(&mut d), candidates);
    press(&mut d, "<enter>");
    assert_eq!(dock(&mut d), "同期しました");
}

#[test]
fn asks_whether_the_numbers_match_without_disturbing_the_text() {
    let mut d = desk(MemoryStorage::default());
    press(&mut d, "- <esc>yka");
    d.ask_pairing(Some(12_345));
    assert_eq!(dock(&mut d), "スマホに 012 345 と出ていますか?");
    // 書いている途中に押したキーでは、答えたことにも、打ったことにもならない
    press(&mut d, "y<enter>");
    assert_eq!((d.take_pairing_answer(), dock(&mut d).contains("012")), (None, true));
    press(&mut d, "=");
    assert_eq!((d.take_pairing_answer(), d.take_pairing_answer()), (Some(true), None));
    assert_eq!(dock(&mut d), "か");
    d.ask_pairing(Some(0));
    press(&mut d, "<esc>");
    assert_eq!(d.take_pairing_answer(), Some(false));

    d.ask_pairing(Some(1));
    d.ask_pairing(None);
    d.link_failed("ペアリングできませんでした");
    assert_eq!(dock(&mut d), "か");
    press(&mut d, "<enter>");
    assert_eq!(
        (state(&d), dock(&mut d).as_str()),
        (SyncState::Failed, "ペアリングできませんでした")
    );
    // 終わった後に届いた失敗では、上書きしない
    d.link_failed("別の理由");
    assert_eq!(dock(&mut d), "ペアリングできませんでした");
    press(&mut d, "=");
    assert_eq!(d.app.editor().text(), "- か=");
}

#[test]
fn a_single_file_is_not_synced() {
    let storage = MemoryStorage::default();
    let mut d = Desk::open(storage, LatticeConverter::new(MockDictionary), "a.md").unwrap();
    d.enable_sync();
    press(&mut d, "- <esc>y");
    assert!(!d.wants_link());
    assert_eq!(dock(&mut d), "ここでは同期できません");
    press(&mut d, "<esc>s");
    assert_eq!(d.storage().paths().collect::<Vec<_>>(), ["a.md"]);
}

#[test]
fn a_card_that_cannot_be_read_does_not_look_synced() {
    let mut storage = MemoryStorage::default();
    storage.put(".umbra/unsent", "-\ta.md\n");
    storage.broken_reads = 0..usize::MAX;
    assert_eq!(state(&desk(storage)), SyncState::Failed);
}

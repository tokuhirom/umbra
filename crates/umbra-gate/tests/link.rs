//! PicoCalc 側と Android 側を仮想の通信路でつなぐ。
//!
//! 失敗したら、表示された種 (seed) を `UMBRA_SEED` に指定すると、同じことが起きる。

mod common;

use common::{Disk, PowerLoss, Trace, escape};
use umbra_gate::Gate;
use umbra_sync::{End, Event, Message, Session, Step, Unsent};

const NOW: u64 = 1_798_630_000;
const OFFSET: i16 = 540;

/// SplitMix64。同じ種からは同じ列が出る。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// 千分の `n` の確率で真。
    fn chance(&mut self, n: u64) -> bool {
        self.below(1000) < n
    }
}

/// 起きる確率 (千分率)。
#[derive(Clone, Copy, Default)]
struct Faults {
    drop: u64,
    duplicate: u64,
    corrupt: u64,
    /// 遅れて、後のものに追い越される。
    delay: u64,
    disconnect: u64,
    pico_edit: u64,
    vault_edit: u64,
    /// 接続ごとに、どちらかの電源が落ちる。
    power_loss: u64,
}

/// 片方向の通信路。(届く時刻, 送った順, 内容)。
#[derive(Default)]
struct Pipe {
    packets: Vec<(u64, u64, Vec<u8>)>,
    count: u64,
}

impl Pipe {
    fn send(&mut self, now: u64, data: &[u8], faults: &Faults, random: &mut Random) {
        let copies = if random.chance(faults.duplicate) { 2 } else { 1 };
        for _ in 0..copies {
            if random.chance(faults.drop) {
                continue;
            }
            let mut data = data.to_vec();
            if random.chance(faults.corrupt) {
                let at = random.below(data.len() as u64) as usize;
                if random.chance(500) {
                    data.truncate(at);
                } else {
                    data[at] ^= 1 << random.below(8);
                }
            }
            let delay = if random.chance(faults.delay) { random.below(3000) } else { 0 };
            self.count += 1;
            self.packets.push((now + 15 + delay, self.count, data));
        }
    }

    fn next_at(&self) -> Option<u64> {
        self.packets.iter().map(|p| p.0).min()
    }

    fn receive(&mut self, now: u64) -> Option<Vec<u8>> {
        let next = self.packets.iter().enumerate().filter(|(_, p)| p.0 <= now);
        let (i, _) = next.min_by_key(|(_, p)| (p.0, p.1))?;
        Some(self.packets.swap_remove(i).2)
    }
}

struct World {
    card: Disk,
    vault: Disk,
    private: Disk,
    unsent: Unsent,
    now: u64,
    texts: u64,
    trace: Trace,
    /// 保存していない変更がある原稿。
    editing: Option<String>,
}

/// 1 回の接続で起きたこと。
#[derive(Debug, Default, PartialEq)]
struct Report {
    end: Option<End>,
    events: Vec<Event>,
    /// PicoCalc から送ったバイト数。
    sent: usize,
}

impl World {
    fn new() -> Self {
        let (card, vault) = (Disk::default(), Disk::default());
        card.set_peer(&vault);
        vault.set_peer(&card);
        Self {
            card,
            vault,
            private: Disk::default(),
            unsent: Unsent::default(),
            now: 0,
            texts: 0,
            trace: Trace::default(),
            editing: None,
        }
    }

    /// PicoCalc で保存する。
    fn write(&mut self, path: &str, text: &[u8]) -> Result<(), PowerLoss> {
        use umbra_hal::Storage;
        self.unsent.mark(&mut self.card, path)?;
        self.card.replace(path, &[text])
    }

    /// PicoCalc で名前を変えるか、`.trash/` に移して消す。
    fn rename(&mut self, from: &str, to: &str) -> Result<(), PowerLoss> {
        use umbra_hal::Storage;
        self.unsent.rename(&mut self.card, from, to)?;
        assert!(self.card.rename(from, to)?);
        Ok(())
    }

    fn unique_text(&mut self, who: &str, random: &mut Random) -> Vec<u8> {
        self.texts += 1;
        let len = if random.chance(200) { random.below(400) } else { random.below(20) };
        format!("{who} {}\n{}", self.texts, "吾輩は猫である。\n".repeat(len as usize)).into_bytes()
    }

    /// PicoCalc で原稿のどれかを書き直す。ときどき消すか、名前を変える。
    fn edit_on_pico(&mut self, random: &mut Random) -> Result<(), PowerLoss> {
        const PATHS: [&str; 4] = ["無題.md", "日記/今日.md", "a.txt", "b.md"];
        let path = PATHS[random.below(3) as usize];
        if self.card.get(path).is_some() && random.chance(300) {
            let to = PATHS[random.below(4) as usize];
            if random.chance(500) {
                self.texts += 1;
                let to = format!(".trash/{} {path}", self.texts);
                return self.rename(path, &to);
            } else if self.card.get(to).is_none() {
                return self.rename(path, to);
            }
        }
        let text = self.unique_text("pico", random);
        self.write(path, &text)
    }

    /// ほかのアプリ で、いまあるファイルか新しいファイルを書き換える。ときどき消す。
    fn edit_in_vault(&mut self, random: &mut Random) {
        let mut paths: Vec<String> = self.vault.files().into_iter().map(|f| f.0).collect();
        paths.extend(["無題.md".into(), "無題 (PicoCalc).md".into()]);
        let path = paths.swap_remove(random.below(paths.len() as u64) as usize);
        if random.chance(200) {
            self.vault.delete(&path);
            self.trace.line(&format!("delete {path}"));
        } else {
            let text = self.unique_text("phone", random);
            self.vault.write_by_user(&path, &text);
            self.trace.line(&format!("write {path}\t{}", escape(&text)));
        }
    }

    fn reboot_pico(&mut self) {
        self.card.restore_power();
        self.unsent = Unsent::load(&mut self.card).unwrap();
    }

    fn open_gate(&self) -> Gate<Disk, Disk> {
        self.vault.restore_power();
        self.private.restore_power();
        Gate::new(self.vault.clone(), self.private.clone()).unwrap()
    }

    /// 送るものがないと言っている原稿は、相手に届いている。
    fn check_sent_means_saved(&self) {
        // カードにもとからある原稿を、まだ加え終えていない
        if self.card.get(".umbra/card").is_some_and(|card| card.contains(&b'\t')) {
            return;
        }
        let journal = self.card.get(".umbra/unsent").unwrap_or_default();
        let journal = String::from_utf8(journal).unwrap();
        for (path, text) in self.card.files() {
            let pending = journal.lines().any(|l| l.split_once('\t').unwrap().1 == path);
            assert!(pending || self.vault.has_seen(&text), "{path} is marked as sent but is not");
        }
    }

    fn connect(&mut self, faults: &Faults, max_len: usize, random: &mut Random) -> Report {
        let mut gate = self.open_gate();
        self.trace.line("restart");
        if random.chance(faults.power_loss) {
            let disk = [&self.card, &self.vault, &self.private][random.below(3) as usize];
            disk.cut_power_after(1 + random.below(8) as u32, random.chance(500));
        }
        let mut session = Session::new();
        let (mut up, mut down) = (Pipe::default(), Pipe::default());
        let mut report = Report::default();
        let mut out = vec![0; max_len];
        let started = self.now;
        loop {
            assert!(self.now - started < 3_600_000, "the connection never ends");
            if random.chance(faults.disconnect) {
                return report;
            }
            if random.chance(faults.pico_edit) && self.edit_on_pico(random).is_err() {
                self.reboot_pico();
                return report;
            }
            if random.chance(faults.vault_edit) {
                self.edit_in_vault(random);
            }
            if let Some(data) = up.receive(self.now) {
                let unix = NOW + self.now / 1000;
                let reply = gate.receive(&data, unix, OFFSET);
                self.trace.exchange(&data, unix, OFFSET, reply);
                if let Some(reply) = reply {
                    let mut buf = [0; 512];
                    let len = reply.encode(&mut buf).unwrap();
                    assert!(len <= max_len);
                    down.send(self.now, &buf[..len], faults, random);
                }
                // アプリが落ちたら接続も切れる
                if self.vault.is_dead() || self.private.is_dead() {
                    return report;
                }
                continue;
            }
            if let Some(data) = down.receive(self.now) {
                match session.receive(
                    self.now,
                    &data,
                    &mut self.unsent,
                    &mut self.card,
                    self.editing.as_deref(),
                ) {
                    Ok(event) => report.events.extend(event),
                    Err(PowerLoss) => {
                        self.reboot_pico();
                        return report;
                    }
                }
                self.check_sent_means_saved();
                continue;
            }
            match session.poll(self.now, &mut self.unsent, &mut self.card, &mut out) {
                Ok(Step::Send(len)) => {
                    report.sent += len;
                    up.send(self.now, &out[..len], faults, random);
                    self.now += 1;
                }
                Ok(Step::Wait(until)) => {
                    let next = [up.next_at(), down.next_at()].into_iter().flatten().min();
                    self.now = next.unwrap_or(until).min(until).max(self.now + 1);
                }
                Ok(Step::End(end)) => {
                    report.end = Some(end);
                    return report;
                }
                Err(PowerLoss) => {
                    self.reboot_pico();
                    return report;
                }
            }
        }
    }

    fn connect_cleanly(&mut self) -> Report {
        self.connect(&Faults::default(), 244, &mut Random(0))
    }
}

/// 種ごとに、失敗だらけの接続を何度か繰り返し、最後に 1 度だけ問題なくつなぐ。
fn storm(faults: Faults, check: impl Fn(&World)) {
    let seeds = match std::env::var("UMBRA_SEED") {
        Ok(seed) => {
            let seed = seed.parse().unwrap();
            seed..seed + 1
        }
        Err(_) => 0..std::env::var("UMBRA_SEEDS").map_or(1500, |n| n.parse().unwrap()),
    };
    for seed in seeds {
        let run = std::panic::AssertUnwindSafe(|| {
            let mut random = Random(seed);
            let mut world = World::new();
            for _ in 0..1 + random.below(8) {
                for _ in 0..random.below(3) {
                    world.edit_on_pico(&mut random).unwrap();
                }
                if faults.vault_edit > 0 && random.chance(300) {
                    world.edit_in_vault(&mut random);
                }
                let max_len = [20, 100, 182, 244, 509][random.below(5) as usize];
                world.connect(&faults, max_len, &mut random);
                world.now += random.below(10_000);
                if random.chance(200) {
                    world.reboot_pico();
                }
                world.card.restore_power();
            }
            let report = world.connect_cleanly();
            assert_eq!(report.end, Some(End::Finished));
            assert!(world.unsent.is_empty());
            world.check_sent_means_saved();
            check(&world);
        });
        if let Err(panic) = std::panic::catch_unwind(run) {
            eprintln!("failed with UMBRA_SEED={seed}");
            std::panic::resume_unwind(panic);
        }
    }
}

const NOISE: Faults = Faults {
    drop: 30,
    duplicate: 30,
    corrupt: 20,
    delay: 30,
    disconnect: 5,
    pico_edit: 3,
    vault_edit: 0,
    power_loss: 500,
};

/// Vault を触らなければ、どんな失敗の後でも、カードと同じファイルが 1 つずつできる。
#[test]
fn every_manuscript_arrives_exactly_once() {
    storm(NOISE, |world| assert_eq!(world.vault.files(), world.card.files()));
}

/// ほかのアプリ でも書き換えていると、別名が増えることはあるが、どちらの文章も消えない。
/// Vault 側の文章が上書きされていないことは `Disk` が確かめる。
#[test]
fn edits_on_both_sides_survive() {
    storm(Faults { vault_edit: 5, ..NOISE }, |world| {
        for (path, text) in world.card.files() {
            assert!(world.vault.has_seen(&text), "{path}");
        }
        // 直下が空になったときは、カードのほうを消さずに残す
        if !world.vault.top_files().is_empty() {
            assert_eq!(world.vault.top_files(), world.card.top_files());
        }
    });
}

/// 偶然に任せたやりとりを `UMBRA_TRACES` のファイルに書き出す。Android 側のテストが同じことを再生する。
#[test]
fn traces_for_the_android_side() {
    let Some(path) = std::env::var_os("UMBRA_TRACES") else { return };
    let mut text = String::new();
    for seed in 0..300 {
        let mut random = Random(seed);
        let mut world = World::new();
        world.trace.case(&format!("seed {seed}"));
        for _ in 0..4 {
            world.edit_on_pico(&mut random).unwrap();
            // 書き込みの途中で落ちた後の状態は実装で違うので、電源は落とさない
            let faults = Faults { vault_edit: 5, power_loss: 0, ..NOISE };
            world.connect(&faults, 244, &mut random);
        }
        world.connect_cleanly();
        world.trace.files(&world.vault);
        text += &world.trace.text;
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_connection_without_manuscripts_only_sets_the_clock() {
    let mut world = World::new();
    let report = world.connect_cleanly();
    let time = Event::Time { unix: NOW, utc_offset_minutes: OFFSET };
    assert_eq!(report, Report { end: Some(End::Finished), events: vec![time], sent: 43 });
    assert!(world.vault.files().is_empty());
}

/// 時刻は、原稿を送り始める前に届く。
#[test]
fn the_clock_comes_before_manuscripts() {
    let mut world = World::new();
    world.write("a.md", b"text").unwrap();
    let report = world.connect_cleanly();
    assert!(matches!(report.events[..], [Event::Time { .. }, Event::Saved { renamed: false }]));
}

#[test]
fn gives_up_when_nobody_answers() {
    let mut world = World::new();
    world.write("a.md", b"text").unwrap();
    let deaf = Faults { drop: 1000, ..Faults::default() };
    let report = world.connect(&deaf, 244, &mut Random(0));
    assert_eq!(report.end, Some(End::NoReply));
    assert!(world.now <= 20_000);
    assert!(!world.unsent.is_empty());
}

#[test]
fn continues_from_where_it_was_cut() {
    let mut world = World::new();
    let text = "長い原稿。".repeat(6000).into_bytes();
    world.write("a.md", &text).unwrap();
    let mut total = 0;
    let mut connections = 0;
    let mut random = Random(0);
    let cuts = Faults { disconnect: 5, ..Faults::default() };
    while !world.unsent.is_empty() {
        total += world.connect(&cuts, 244, &mut random).sent;
        world.reboot_pico();
        connections += 1;
    }
    assert!(connections > 2, "{connections}");
    assert!(total < text.len() * 5 / 4, "{total} bytes in {connections} connections");
    assert_eq!(world.vault.get("a.md").unwrap(), text);
}

/// 保存の知らせだけが届かず、その後に PicoCalc で書き足しても、別名にならない。
#[test]
fn a_lost_reply_is_not_a_conflict() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    // 保存の直後に、知らせを受け取る PicoCalc のカードが抜ける。先の 3 回は、カードの番号と `may_arrive` の記録
    world.card.cut_power_after(4, false);
    world.connect_cleanly();
    world.reboot_pico();
    assert_eq!(world.vault.get("a.md").unwrap(), b"one");
    assert!(!world.unsent.is_empty());

    world.write("a.md", b"one two").unwrap();
    let report = world.connect_cleanly();
    assert_eq!(report.events[1..], [Event::Saved { renamed: false }]);
    assert_eq!(world.vault.files(), [("a.md".into(), b"one two".to_vec())]);
}

/// 知らせだけが届かなかった原稿を ほかのアプリ で書き足しても、送り直しで別名を作らない。
#[test]
fn a_repeated_offer_does_not_make_a_copy() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.card.cut_power_after(4, false);
    world.connect_cleanly();
    world.reboot_pico();
    world.vault.write_by_user("a.md", b"one, edited");
    world.connect_cleanly();
    assert!(world.unsent.is_empty());
    assert_eq!(world.vault.files(), [("a.md".into(), b"one, edited".to_vec())]);
}

/// 別名にした後は、同じ別名に続きを書く。
#[test]
fn a_conflict_makes_one_copy_and_keeps_using_it() {
    let mut world = World::new();
    world.write("日記/a.md", b"one").unwrap();
    world.connect_cleanly();
    world.vault.write_by_user("日記/a.md", b"one, edited");
    for text in [&b"one two"[..], b"one two three"] {
        world.write("日記/a.md", text).unwrap();
        let report = world.connect_cleanly();
        assert_eq!(report.events[1..], [Event::Saved { renamed: true }]);
        assert_eq!(
            world.vault.files(),
            [
                ("日記/a (PicoCalc).md".into(), text.to_vec()),
                ("日記/a.md".into(), b"one, edited".to_vec()),
            ]
        );
    }
}

/// Vault からカードに写した原稿は、書き足して送っても別名にならない。
#[test]
fn a_manuscript_copied_from_the_vault_is_updated_in_place() {
    use umbra_hal::Storage;
    let mut world = World::new();
    world.vault.clone().replace("a.md", &[b"old"]).unwrap();
    world.card.clone().replace("a.md", &[b"old"]).unwrap();
    world.write("a.md", b"old and new").unwrap();
    world.connect_cleanly();
    assert_eq!(world.vault.files(), [("a.md".into(), b"old and new".to_vec())]);
}

/// カードを入れ替えて同じ名前で書き始めても、前のカードの原稿を消さない。
#[test]
fn a_new_card_does_not_replace_the_old_manuscript() {
    let mut world = World::new();
    world.write("無題.md", b"old card").unwrap();
    world.connect_cleanly();
    world.card = Disk::default();
    world.card.set_peer(&world.vault);
    world.vault.set_peer(&world.card);
    world.unsent = Unsent::default();
    world.write("無題.md", b"new card").unwrap();
    world.connect_cleanly();
    assert_eq!(world.vault.get("無題.md").unwrap(), b"old card");
    assert_eq!(world.vault.get("無題 (PicoCalc).md").unwrap(), b"new card");
}

/// 名前を変えると、相手側でも元の名前のファイルがなくなり、消したものは相手側のゴミ箱に移る。
#[test]
fn renames_and_deletions_reach_the_vault() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.write("b.md", b"two").unwrap();
    world.connect_cleanly();
    world.rename("a.md", "日記/c.md").unwrap();
    world.rename("b.md", ".trash/b.md").unwrap();
    world.reboot_pico();
    let report = world.connect_cleanly();
    let deleted = Event::Deleted { kept: false };
    assert_eq!(report.events[1..], [Event::Saved { renamed: false }, deleted.clone(), deleted]);
    assert!(world.unsent.is_empty());
    assert_eq!(
        world.vault.all_files(),
        [
            (".trash/a.md".into(), b"one".to_vec()),
            (".trash/b.md".into(), b"two".to_vec()),
            ("日記/c.md".into(), b"one".to_vec()),
        ]
    );

    // 同じ名前でまた書いて消しても、ゴミ箱の中のものを上書きしない
    world.write("b.md", b"two again").unwrap();
    world.connect_cleanly();
    world.rename("b.md", ".trash/b 2.md").unwrap();
    world.connect_cleanly();
    assert_eq!(world.vault.get(".trash/b.md").unwrap(), b"two");
    assert_eq!(world.vault.get(".trash/b 2.md").unwrap(), b"two again");
}

/// ほかのアプリ で書き換えたものは、PicoCalc で消しても残る。別名で届いたほうは消える。
#[test]
fn a_deletion_keeps_what_was_written_in_the_vault() {
    let mut world = World::new();
    world.write("日記/a.md", b"one").unwrap();
    world.connect_cleanly();
    world.vault.write_by_user("日記/a.md", b"edited");
    world.write("日記/a.md", b"one two").unwrap();
    world.connect_cleanly();
    world.rename("日記/a.md", ".trash/日記/a.md").unwrap();
    let report = world.connect_cleanly();
    assert_eq!(report.events[1..], [Event::Deleted { kept: true }]);
    assert_eq!(world.vault.files(), [("日記/a.md".into(), b"edited".to_vec())]);
}

/// 一度も送っていない原稿は、名前を変えても消しても、相手に知らせることがない。
#[test]
fn manuscripts_never_sent_leave_no_trace() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.rename("a.md", "b.md").unwrap();
    world.rename("b.md", ".trash/b.md").unwrap();
    assert_eq!(world.connect_cleanly().events.len(), 1);
    assert!(world.unsent.is_empty());

    // 名前を変えて戻したときも同じ
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    world.rename("a.md", "b.md").unwrap();
    world.rename("b.md", "a.md").unwrap();
    assert_eq!(world.connect_cleanly().events.len(), 1);
    assert!(world.unsent.is_empty());
}

/// 移す直前に電源が落ちたら、カードに残っている原稿を消さない。
#[test]
fn a_deletion_that_did_not_happen_is_not_sent() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    world.card.cut_power_after(2, false);
    assert_eq!(world.rename("a.md", ".trash/a.md"), Err(PowerLoss));
    world.reboot_pico();
    world.connect_cleanly();
    assert!(world.unsent.is_empty());
    assert_eq!(world.vault.files(), world.card.files());
}

/// スマホは大文字と小文字を区別しない。`a.md` を消してから `A.md` を書いても、書いたほうを消さない。
#[test]
fn a_name_that_differs_only_in_case_is_not_deleted() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    world.rename("a.md", "b.md").unwrap();
    world.rename("b.md", "A.md").unwrap();
    world.connect_cleanly();
    assert_eq!(world.vault.all_files(), [("a.md".into(), b"one".to_vec())]);
}

/// 移す直前に電源が落ちても、まだ送っていない原稿を忘れない。
#[test]
fn a_rename_that_did_not_happen_does_not_forget_the_manuscript() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.card.cut_power_after(2, false);
    assert_eq!(world.rename("a.md", "b.md"), Err(PowerLoss));
    world.reboot_pico();
    world.connect_cleanly();
    assert_eq!(world.vault.files(), [("a.md".into(), b"one".to_vec())]);
}

/// 保存できない原稿があっても、ほかの原稿は届く。
#[test]
fn a_refused_manuscript_does_not_block_others() {
    let mut world = World::new();
    let huge = vec![b'a'; umbra_gate::MAX_TOTAL as usize];
    world.write("huge.md", &huge).unwrap();
    world.write("a.md", b"text").unwrap();
    let report = world.connect_cleanly();
    assert!(matches!(report.events[1..], [Event::Refused(_), Event::Saved { .. }]));
    assert_eq!(world.unsent.len(), 1);
    assert_eq!(world.vault.files(), [("a.md".into(), b"text".to_vec())]);
}

/// 書いたものを相手に送らずに元へ戻したら、何も送らない。
#[test]
fn an_undone_edit_is_not_sent() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    world.write("a.md", b"two").unwrap();
    world.write("a.md", b"one").unwrap();
    let report = world.connect_cleanly();
    assert_eq!(report.events.len(), 1);
    assert!(world.unsent.is_empty());
}

#[test]
fn another_version_is_noticed_on_both_sides() {
    let mut other = [0; 32];
    let len = Message::Hello { card: 1 }.encode(&mut other).unwrap();
    other[0] = 1;
    let crc = umbra_sync::crc32(&[&other[..len - 4]]);
    other[len - 4..len].copy_from_slice(&crc.to_le_bytes());

    let mut world = World::new();
    let mut gate = world.open_gate();
    let reply = gate.receive(&other[..len], NOW, OFFSET);
    assert!(matches!(reply, Some(Message::Time { .. })));
    let mut session = Session::new();
    let (unsent, card) = (&mut world.unsent, &mut world.card);
    session.poll(0, unsent, card, &mut [0; 20]).unwrap();
    session.receive(0, &other[..len], unsent, card, None).unwrap();
    assert_eq!(session.poll(0, unsent, card, &mut [0; 20]), Ok(Step::End(End::Incompatible)));
}

#[test]
fn paths_outside_the_vault_are_refused() {
    let mut world = World::new();
    let mut gate = world.open_gate();
    for path in ["/etc/passwd", "../x.md", "a//b", "a\\b", ".obsidian/app.json", ""] {
        assert_eq!(world.unsent.mark(&mut world.card, path), Ok(false), "{path}");
        let head = umbra_sync::Head { path, digest: umbra_sync::sha256(b""), known: vec![] };
        let head = head.encode().unwrap();
        let id = u64::from_le_bytes(umbra_sync::sha256(&head)[..8].try_into().unwrap());
        let mut buf = [0; 256];
        let mut send = |m: Message| {
            let len = m.encode(&mut buf).unwrap();
            gate.receive(&buf[..len], NOW, OFFSET).map(|reply| match reply {
                Message::Refused { reason, .. } => Some(reason),
                _ => None,
            })
        };
        send(Message::Offer { id, total: head.len() as u32 });
        let reply = send(Message::Data { id, offset: 0, payload: &head });
        assert_eq!(reply, Some(Some(umbra_sync::Reason::Path)));
    }
    assert!(world.vault.files().is_empty());
}

fn text(path: &str, text: &str) -> (String, Vec<u8>) {
    (path.into(), text.into())
}

/// 初めての同期で、両側にもとからあるものがそろう。
#[test]
fn the_first_sync_merges_both_sides() {
    let mut world = World::new();
    world.card.write_by_user("same.md", b"same");
    world.card.write_by_user("both.md", b"card");
    world.card.write_by_user("card.txt", b"card only");
    world.vault.write_by_user("same.md", b"same");
    world.vault.write_by_user("both.md", b"phone");
    world.vault.write_by_user("phone.md", "長い原稿。".repeat(6000).as_bytes());
    let report = world.connect_cleanly();
    assert_eq!(report.end, Some(End::Finished));
    assert!(world.unsent.is_empty());
    assert_eq!(world.vault.files(), world.card.files());
    assert_eq!(world.card.get("both.md").unwrap(), b"phone");
    assert_eq!(world.card.get("both (PicoCalc).md").unwrap(), b"card");
    assert_eq!(world.card.files().len(), 5);

    // 変わっていなければ、何もやりとりしない
    let report = world.connect_cleanly();
    assert_eq!((report.events.len(), report.sent), (1, 29));
}

/// カードにもとからある原稿は、少しずつ加えて全部送る。
#[test]
fn many_old_manuscripts_are_all_sent() {
    let mut world = World::new();
    for i in 0..120 {
        world.card.write_by_user(&format!("{i}.md"), format!("card {i}").as_bytes());
        world.vault.write_by_user(&format!("p{i}.md"), format!("phone {i}").as_bytes());
    }
    world.connect_cleanly();
    assert_eq!(world.card.files().len(), 240);
    assert_eq!(world.vault.files(), world.card.files());
}

#[test]
fn edits_renames_and_deletions_on_the_phone_reach_the_card() {
    let mut world = World::new();
    for path in ["a.md", "b.md", "c.md"] {
        world.write(path, path.as_bytes()).unwrap();
    }
    world.connect_cleanly();
    world.vault.write_by_user("a.md", b"edited");
    world.vault.delete("b.md");
    world.vault.write_by_user("B2.md", b"b.md");
    let report = world.connect_cleanly();
    assert_eq!(
        report.events[1..],
        [
            Event::Received("B2.md".into()),
            Event::Received("a.md".into()),
            Event::Removed("b.md".into())
        ]
    );
    assert_eq!(
        world.card.files(),
        [text("B2.md", "b.md"), text("a.md", "edited"), text("c.md", "c.md")]
    );
    assert_eq!(world.card.get(".trash/b.md").unwrap(), b"b.md");

    // 受け取った原稿に書き足すと、同じファイルに戻る
    world.write("a.md", b"edited more").unwrap();
    world.connect_cleanly();
    assert_eq!(world.vault.files(), world.card.files());
}

/// 両側で書き換えたら、どちらの機器でも同じ 2 つのファイルになる。
#[test]
fn a_conflict_ends_with_the_same_files_on_both_sides() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    world.write("a.md", b"card").unwrap();
    world.vault.write_by_user("a.md", b"phone");
    world.connect_cleanly();
    let files = [text("a (PicoCalc).md", "card"), text("a.md", "phone")];
    assert_eq!((world.card.files(), world.vault.files()), (files.to_vec(), files.to_vec()));
}

/// 片方で消し、もう片方で書き換えたら、書き換えたほうを両側に残す。
#[test]
fn an_edit_wins_over_a_deletion() {
    let mut world = World::new();
    world.write("a.md", b"a").unwrap();
    world.write("b.md", b"b").unwrap();
    world.write("c.md", b"c").unwrap();
    world.connect_cleanly();
    world.vault.delete("a.md");
    world.write("a.md", b"card").unwrap();
    world.vault.write_by_user("b.md", b"phone");
    world.rename("b.md", ".trash/b.md").unwrap();
    world.connect_cleanly();
    let files = [text("a.md", "card"), text("b.md", "phone"), text("c.md", "c")];
    assert_eq!((world.card.files(), world.vault.files()), (files.to_vec(), files.to_vec()));
}

/// 保存先が見えなくなっただけかもしれないときは、カードの原稿を消さない。
#[test]
fn an_empty_folder_does_not_empty_the_card() {
    let mut world = World::new();
    world.write("a.md", b"a").unwrap();
    world.write("b.md", b"b").unwrap();
    world.connect_cleanly();
    world.vault.delete("a.md");
    world.vault.delete("b.md");
    assert_eq!(world.connect_cleanly().events.len(), 1);
    assert_eq!(world.card.files().len(), 2);
}

/// サブフォルダ、`.` で始まるもの、文章でないもの、大きすぎるものは受け取らない。
#[test]
fn only_texts_directly_in_the_folder_are_received() {
    let mut world = World::new();
    world.write("grown.md", b"small").unwrap();
    world.connect_cleanly();
    let huge = vec![b'a'; umbra_sync::MAX_BODY as usize + 1];
    world.vault.write_by_user("grown.md", &huge);
    world.vault.write_by_user("largest.md", &huge[1..]);
    for path in ["日記/a.md", ".hidden.md", "photo.jpg", "a:b.md", ".md"] {
        world.vault.write_by_user(path, path.as_bytes());
    }
    world.vault.write_by_user("sjis.txt", b"\x82\xa0");
    world.connect_cleanly();
    let files = [text("grown.md", "small"), ("largest.md".into(), huge[1..].to_vec())];
    assert_eq!(world.card.files(), files);
}

/// 保存していない変更がある原稿は書き換えない。次の同期で両方を残す。
#[test]
fn a_manuscript_being_edited_is_left_alone() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.write("b.md", b"two").unwrap();
    world.connect_cleanly();
    world.vault.write_by_user("a.md", b"phone");
    world.vault.write_by_user("b.md", b"phone b");
    world.editing = Some("a.md".into());
    let report = world.connect_cleanly();
    assert_eq!(report.events[1..], [Event::Received("b.md".into())]);
    world.editing = None;
    world.write("a.md", b"one more").unwrap();
    world.connect_cleanly();
    assert_eq!(world.card.get("a.md").unwrap(), b"phone");
    assert_eq!(world.card.get("a (PicoCalc).md").unwrap(), b"one more");
    assert_eq!(world.vault.files(), world.card.files());
}

/// カードを入れ替えても、もう 1 枚のカードの記録と混ざらない。
#[test]
fn two_cards_keep_their_own_records() {
    let mut world = World::new();
    world.write("a.md", b"one").unwrap();
    world.connect_cleanly();
    let (first, unsent) = (world.card.clone(), std::mem::take(&mut world.unsent));
    world.card = Disk::default();
    world.card.set_peer(&world.vault);
    world.now += 60_000;
    world.connect_cleanly();
    assert_eq!(world.card.files(), first.files());
    // 2 枚目で消しても、1 枚目には「消した」として届く
    world.write("b.md", b"two").unwrap();
    world.rename("a.md", ".trash/a.md").unwrap();
    world.connect_cleanly();
    (world.card, world.unsent) = (first, unsent);
    world.connect_cleanly();
    assert_eq!(world.card.files(), [text("b.md", "two")]);
}

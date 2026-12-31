//! Android 側の実装と共通のテストデータ (`testdata/sync/`) が、いまの Rust の実装と合うか。
//!
//! 形式や手順をわざと変えたときは `UMBRA_UPDATE=1 cargo test -p umbra-gate --test vectors` で作り直す。

mod common;

use common::{Disk, Trace, escape, hex};
use umbra_gate::{Gate, MAX_TOTAL};
use umbra_hal::Storage;
use umbra_sync::{DELETED, Error, Head, Message, Reason, Session, Step, Unsent, crc32, sha256};

fn check(name: &str, text: &str) {
    let path = format!("{}/../../testdata/sync/{name}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UMBRA_UPDATE").is_some() {
        std::fs::write(&path, text).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap();
    let differ = committed.lines().zip(text.lines()).position(|(a, b)| a != b);
    assert!(committed == text, "{name} is out of date, first at line {differ:?} (from 0)");
}

fn describe(message: &Message) -> String {
    match message {
        Message::Hello { card } => format!("hello {card:016x}"),
        Message::Time { card, unix, utc_offset_minutes } => {
            format!("time {card:08x} {unix} {utc_offset_minutes}")
        }
        Message::Next { card, restart } => format!("next {card:016x} {}", u8::from(*restart)),
        Message::Fetch { id, offset, len } => format!("fetch {id:016x} {offset} {len}"),
        Message::Took { id, stored } => format!("took {id:016x} {}", u8::from(*stored)),
        Message::Give { id, total } => format!("give {id:016x} {total}"),
        Message::Nothing => "nothing".into(),
        Message::Checking => "checking".into(),
        Message::Noted { id } => format!("noted {id:016x}"),
        Message::Offer { id, total } => format!("offer {id:016x} {total}"),
        Message::Data { id, offset, payload } => {
            format!("data {id:016x} {offset} {}", hex(payload))
        }
        Message::Want { id, offset } => format!("want {id:016x} {offset}"),
        Message::Saved { id, renamed } => format!("saved {id:016x} {}", u8::from(*renamed)),
        Message::Refused { id, reason } => format!(
            "refused {id:016x} {}",
            match reason {
                Reason::Path => "path",
                Reason::TooLarge => "too-large",
                Reason::Storage => "storage",
            }
        ),
    }
}

fn encode(message: &Message) -> Vec<u8> {
    let mut buf = [0; 512];
    let len = message.encode(&mut buf).unwrap();
    buf[..len].to_vec()
}

/// 中身を変えて、CRC は合わせる。
fn tampered(message: &Message, change: impl Fn(&mut Vec<u8>)) -> Vec<u8> {
    let mut data = encode(message);
    data.truncate(data.len() - 4);
    change(&mut data);
    data.extend(crc32(&[&data]).to_le_bytes());
    data
}

#[test]
fn messages() {
    let id = 0x0123_4567_89ab_cdef;
    let mut text =
        String::from("# 1 行に 1 件で、バイト列、タブ、読んだ結果の順。詳しくは README.md\n");
    let good = [
        Message::Hello { card: 0 },
        Message::Hello { card: id },
        Message::Time { card: 0x89ab_cdef, unix: 1_798_630_000, utc_offset_minutes: 540 },
        Message::Time {
            card: 0x89ab_cdef,
            unix: u64::from(u32::MAX) + 1,
            utc_offset_minutes: -210,
        },
        Message::Offer { id, total: 70_000 },
        Message::Offer { id: u64::MAX, total: u32::MAX },
        Message::Data { id, offset: 65_536, payload: b"\x00\x7f\x80\xff" },
        Message::Data { id, offset: 0, payload: b"" },
        Message::Want { id, offset: 2048 },
        Message::Saved { id, renamed: false },
        Message::Saved { id, renamed: true },
        Message::Refused { id, reason: Reason::Path },
        Message::Refused { id, reason: Reason::TooLarge },
        Message::Refused { id, reason: Reason::Storage },
        Message::Next { card: id, restart: true },
        Message::Next { card: id, restart: false },
        Message::Fetch { id, offset: 65_536, len: 494 },
        Message::Took { id, stored: true },
        Message::Took { id, stored: false },
        Message::Give { id, total: 70_000 },
        Message::Nothing,
        Message::Checking,
        Message::Noted { id },
    ];
    for message in good {
        let data = encode(&message);
        assert_eq!(Message::decode(&data), Ok(message));
        text += &format!("{}\t{}\n", hex(&data), describe(&message));
    }

    let offer = Message::Offer { id, total: 1 };
    let saved = Message::Saved { id, renamed: true };
    let time = Message::Time { card: 0x89ab_cdef, unix: 0, utc_offset_minutes: 0 };
    let mut flipped = encode(&offer);
    flipped[5] ^= 0x10;
    let bad = [
        (vec![], Error::Truncated),
        (vec![1, 1, 0], Error::Truncated),
        (encode(&offer)[..17].to_vec(), Error::BadCrc),
        (flipped, Error::BadCrc),
        (tampered(&Message::Nothing, |d| d[0] = 1), Error::UnsupportedVersion(1)),
        (tampered(&Message::Nothing, |d| d[1] = 9), Error::Malformed),
        (tampered(&Message::Nothing, |d| d.push(0)), Error::Malformed),
        (tampered(&offer, |d| d.truncate(13)), Error::Malformed),
        (tampered(&saved, |d| d[10] = 2), Error::Malformed),
        (tampered(&time, |d| d[14..16].copy_from_slice(&841i16.to_le_bytes())), Error::Malformed),
    ];
    for (data, error) in bad {
        assert_eq!(Message::decode(&data), Err(error));
        let name = match error {
            Error::Truncated => "truncated",
            Error::BadCrc => "bad-crc",
            Error::UnsupportedVersion(_) => "unsupported-version",
            Error::Malformed => "malformed",
            Error::TooLong => unreachable!(),
        };
        text += &format!("{}\terror {name}\n", hex(&data));
    }
    check("messages.tsv", &text);
}

/// 記録を取りながら進める。
struct Case<'a> {
    trace: &'a mut Trace,
    card: Disk,
    unsent: Unsent,
    vault: Disk,
    private: Disk,
    gate: Gate<Disk, Disk>,
}

impl<'a> Case<'a> {
    fn new(trace: &'a mut Trace, name: &str) -> Self {
        trace.case(name);
        let (vault, private) = (Disk::default(), Disk::default());
        let gate = Gate::new(vault.clone(), private.clone()).unwrap();
        let (card, unsent) = (Disk::default(), Unsent::default());
        card.set_peer(&vault);
        vault.set_peer(&card);
        Self { trace, card, unsent, vault, private, gate }
    }

    fn write(&mut self, path: &str, text: &str) {
        self.unsent.mark(&mut self.card, path).unwrap();
        self.card.replace(path, &[text.as_bytes()]).unwrap();
    }

    fn rename(&mut self, from: &str, to: &str) {
        self.unsent.rename(&mut self.card, from, to).unwrap();
        assert!(self.card.rename(from, to).unwrap());
    }

    fn vault_edit(&mut self, path: &str, text: &str) {
        self.vault.write_by_user(path, text.as_bytes());
        self.trace.line(&format!("write {path}\t{}", escape(text.as_bytes())));
    }

    fn send(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let reply = self.gate.receive(data, 1_798_630_000, 540);
        self.trace.exchange(data, 1_798_630_000, 540, reply);
        reply.map(|reply| encode(&reply))
    }

    fn restart(&mut self) {
        self.trace.line("restart");
        self.gate = Gate::new(self.vault.clone(), self.private.clone()).unwrap();
    }

    /// 本物の PicoCalc 側とつなぐ。`limit` 個送ったら切れ、最後の返事は届かない。
    fn connect(&mut self, limit: usize) {
        let mut session = Session::new();
        let mut out = [0; 244];
        for sent in 1.. {
            match session.poll(0, &mut self.unsent, &mut self.card, &mut out).unwrap() {
                Step::Send(len) => {
                    let reply = self.send(&out[..len]);
                    if sent == limit {
                        return;
                    }
                    if let Some(reply) = reply {
                        session.receive(0, &reply, &mut self.unsent, &mut self.card, None).unwrap();
                    }
                }
                Step::Wait(_) => panic!("the gate did not answer"),
                Step::End(_) => return,
            }
        }
    }

    fn end(self) {
        self.trace.files(&self.vault);
    }
}

/// 手で組み立てた転送。(id, 送るデータ)。
fn transfer(path: &str, body: &[u8], digest_of: &[u8]) -> (u64, Vec<u8>) {
    let head = Head { path, digest: sha256(digest_of), known: vec![] }.encode().unwrap();
    let id = u64::from_le_bytes(sha256(&head)[..8].try_into().unwrap());
    (id, [&head, body].concat())
}

#[test]
fn receiving() {
    const ALL: usize = usize::MAX;
    let mut trace = Trace::default();
    trace.line("# 受け取る側の振る舞い。読み方は README.md");
    let t = &mut trace;

    let mut c = Case::new(t, "原稿がなければ時刻だけを返す");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "長い原稿は、途中で位置を知らせながら受け取る");
    c.write("日記/長い.md", &"吾輩は猫である。\n".repeat(250));
    c.write("空.md", "");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "続きは同じファイルに書き、保存先で変わっていたら別名にする");
    c.write("a.md", "一");
    c.connect(ALL);
    c.write("a.md", "一二");
    c.connect(ALL);
    c.vault_edit("a.md", "ほかのアプリ で書いた");
    c.write("a.md", "一二三");
    c.connect(ALL);
    c.restart();
    c.write("a.md", "一二三四");
    c.connect(ALL);
    c.trace.line("delete a.md");
    c.vault.delete("a.md");
    c.write("a.md", "一二三四五");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "別名も使われていたら、番号を付ける");
    c.vault_edit("名前.v2.md", "元からある");
    c.vault_edit("名前.v2 (PicoCalc).md", "これも元からある");
    c.vault_edit("拡張子なし", "元からある");
    c.write("名前.v2.md", "新しい");
    c.write("拡張子なし", "新しい");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "途中で切れて再起動しても、続きから受け取る");
    c.write("a.md", &"あ".repeat(400));
    c.connect(5);
    c.restart();
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "知らせが届かず送り直されても、2 回は保存しない");
    c.write("a.md", "一");
    c.connect(3);
    c.vault_edit("a.md", "一と、ほかのアプリ で書いた続き");
    c.restart();
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "知らせが届かないまま書き足されても、別名にしない");
    c.write("a.md", "一");
    c.connect(3);
    c.write("a.md", "一二");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "重複、順番の入れ替わり、知らない転送、壊れたものは無視する");
    let (id, data) = transfer("a.md", b"0123456789", b"0123456789");
    let (first, rest) = data.split_at(20);
    let (second, third) = rest.split_at(20);
    let at = |offset, payload| encode(&Message::Data { id, offset, payload });
    c.send(&at(0, first));
    c.send(&encode(&Message::Offer { id, total: data.len() as u32 }));
    c.send(&at(20, second));
    c.send(&at(0, first));
    c.send(&at(0, first));
    c.send(&at(40, third));
    c.send(&at(20, b""));
    c.send(&at(20, &[0; 100]));
    c.send(&encode(&Message::Data { id: id + 1, offset: 20, payload: second }));
    let mut broken = at(20, second);
    broken[15] ^= 1;
    c.send(&broken);
    c.send(&encode(&Message::Want { id, offset: 0 }));
    c.send(&encode(&Message::Offer { id, total: data.len() as u32 }));
    c.send(&at(20, second));
    c.send(&at(40, third));
    c.send(&at(40, third));
    c.end();

    let mut c = Case::new(t, "本文がハッシュと合わなければ、最初からもらい直す");
    let (id, data) = transfer("a.md", b"broken", b"sound!");
    c.send(&encode(&Message::Offer { id, total: data.len() as u32 }));
    c.send(&encode(&Message::Data { id, offset: 0, payload: &data }));
    let (_, data) = transfer("a.md", b"sound!", b"sound!");
    c.send(&encode(&Message::Data { id, offset: 0, payload: &data }));
    c.end();

    let mut c = Case::new(t, "保存できないものは断る");
    c.send(&encode(&Message::Offer { id: 1, total: MAX_TOTAL + 1 }));
    for path in ["/a.md", "../a.md", "a//b.md", "a\\b.md", "a\tb.md", ".obsidian/app.json", ""] {
        let (id, data) = transfer(path, b"x", b"x");
        c.send(&encode(&Message::Offer { id, total: data.len() as u32 }));
        c.send(&encode(&Message::Data { id, offset: 0, payload: &data }));
    }
    c.end();

    let mut c = Case::new(t, "保存先に書けなければ断り、書けるようになったら保存する");
    c.write("a.md", "一");
    c.trace.line("vault-off");
    c.vault.cut_power_after(0, false);
    c.connect(ALL);
    c.trace.line("vault-on");
    c.vault.restore_power();
    c.restart();
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "消したものは .trash に移し、名前を変えたものは新しい名前で受け取る");
    c.write("日記/a.md", "一");
    c.write("b.md", "二");
    c.connect(ALL);
    c.rename("日記/a.md", ".trash/日記/a.md");
    c.rename("b.md", "c.md");
    c.connect(ALL);
    c.write("日記/a.md", "書き直し");
    c.connect(ALL);
    c.rename("日記/a.md", ".trash/日記/a 2.md");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "保存先で書き換えられていたら消さず、残っていると知らせる");
    c.write("a.md", "一");
    c.connect(ALL);
    c.vault_edit("a.md", "ほかのアプリ で書いた");
    c.rename("a.md", ".trash/a.md");
    c.connect(ALL);
    c.write("b.md", "二");
    c.connect(ALL);
    c.trace.line("delete b.md");
    c.vault.delete("b.md");
    c.rename("b.md", ".trash/b.md");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "消したという知らせに本文が付いていたら、受け取らない");
    let head = Head { path: "a.md", digest: DELETED, known: vec![] }.encode().unwrap();
    let id = u64::from_le_bytes(sha256(&head)[..8].try_into().unwrap());
    let data = [&head[..], b"x"].concat();
    c.send(&encode(&Message::Offer { id, total: data.len() as u32 }));
    c.send(&encode(&Message::Data { id, offset: 0, payload: &data }));
    c.end();

    let mut c = Case::new(t, "保存先で増えたもの、変わったもの、消えたものを、この順に渡す");
    for path in ["a.md", "b.md", "c.txt"] {
        c.write(path, path);
    }
    c.connect(ALL);
    c.vault_edit("a.md", "書き換えた");
    c.vault_edit("d.md", &"長い原稿。\n".repeat(200));
    c.trace.line("delete b.md");
    c.vault.delete("b.md");
    c.connect(ALL);
    c.restart();
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "渡しても受け取られなかったものは、もう一度渡す");
    c.vault_edit("a.md", "一");
    c.connect(5);
    c.restart();
    c.connect(ALL);
    c.trace.line("delete a.md");
    c.vault.delete("a.md");
    c.vault_edit("b.md", "二");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "渡さないもの: フォルダの中、`.` で始まるもの、文章でないもの");
    for path in ["日記/a.md", ".a.md", "a.jpg", "拡張子なし", "a?.md", ".md", "A.TXT"] {
        c.vault_edit(path, path);
    }
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "保存先が空になったら、消えたとは伝えない");
    c.write("a.md", "一");
    c.connect(ALL);
    c.trace.line("delete a.md");
    c.vault.delete("a.md");
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "多ければ、調べている途中だと答える");
    for i in 0..40 {
        c.write(&format!("{i}.md"), "x");
    }
    c.connect(ALL);
    c.connect(ALL);
    c.end();

    let mut c = Case::new(t, "知らない相手や知らないものへの問い合わせ");
    c.vault_edit("a.md", "一");
    c.send(&encode(&Message::Next { card: 0, restart: true }));
    c.send(&encode(&Message::Fetch { id: 1, offset: 0, len: 100 }));
    c.send(&encode(&Message::Took { id: 1, stored: true }));
    c.send(&encode(&Message::Next { card: 7, restart: false }));
    c.send(&encode(&Message::Next { card: 7, restart: false }));
    c.trace.line("vault-off");
    c.vault.cut_power_after(0, false);
    c.send(&encode(&Message::Next { card: 7, restart: true }));
    c.trace.line("vault-on");
    c.vault.restore_power();
    c.send(&encode(&Message::Next { card: 8, restart: false }));
    c.end();

    let mut c = Case::new(t, "版の違う相手にも時刻を返す");
    c.send(&tampered(&Message::Nothing, |d| d[0] = 1));
    c.end();

    check("receiving.txt", &trace.text);
}

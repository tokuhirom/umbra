//! 保存先で変わったものを、カードに渡す。

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::{Stat, Storage};
use umbra_sync::{
    DELETED, Digest, Head, MAX_BODY, Message, Reason, digest_file, is_receivable, is_same_name,
    sha256, transfer_id,
};

/// 1 回の問い合わせで内容を調べるファイルの数。相手が待ちきれなくなる前に返事をする。
const CHECKS: usize = 16;
/// 届いたか分からない内容を覚える数。
const MAX_UNSURE: usize = 7;

/// カードと保存先を最後にそろえたときの、ファイルの内容。
struct Agreed {
    /// カードの内容。まだ渡し終えたことがなければ `None`。
    base: Option<Digest>,
    /// 最後まで渡したが、カードに書けたか分からない内容。古い順。
    unsure: Vec<Digest>,
    /// 保存先のファイルがこの状態なら、内容は `base` のまま。まだ確かめていなければ `None`。
    stat: Option<Stat>,
    path: String,
}

impl Agreed {
    /// カードがいま持っているかもしれない内容。
    fn known(&self) -> impl Iterator<Item = &Digest> {
        self.base.iter().chain(&self.unsure)
    }
}

/// 渡すもの。小さいものから渡す。名前が変わったときに、新しい名前が先に届くようにする。
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    /// 保存先での名前。
    Added(String),
    /// カードでの名前と、保存先での名前。大文字と小文字だけが違うことがある。
    Edited(String, String),
    /// カードでの名前。
    Deleted(String),
}

struct Given {
    id: u64,
    path: String,
    digest: Digest,
    /// 本文より前の部分と、本文。
    data: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Outgoing {
    /// つないでいるカード。まだ番号がなければ 0。
    card: u64,
    agreed: Vec<Agreed>,
    /// まだ調べていない、保存先のファイル。後ろから調べる。
    unchecked: Vec<(String, Stat)>,
    /// 渡すもの。後ろから渡す。
    changes: Vec<Change>,
    given: Option<Given>,
}

fn record(card: u64) -> String {
    format!("card-{card:x}")
}

impl Outgoing {
    /// 相手のカードを覚える。番号のないカードなら、続けて番号を知らせてくるので何もしない。
    pub fn meet<P: Storage>(&mut self, private: &mut P, card: u64) -> Result<(), P::Error> {
        if card == 0 || card == self.card {
            return Ok(());
        }
        let text = crate::read(private, &record(card))?;
        let lines = text.split(|&b| b == b'\n');
        let agreed = lines.filter_map(|line| parse(core::str::from_utf8(line).ok()?)).collect();
        *self = Self { card, agreed, ..Self::default() };
        Ok(())
    }

    /// カードの `path` が `digest` の内容になっていて、相手がそれを失っても保存先に残っている。
    ///
    /// `digest` が [`DELETED`] なら、カードにない。
    pub fn agree<P: Storage>(
        &mut self,
        private: &mut P,
        path: &str,
        digest: Digest,
    ) -> Result<(), P::Error> {
        if self.card == 0 || !is_receivable(path) {
            return Ok(());
        }
        self.agreed.retain(|a| !is_same_name(&a.path, path));
        if digest != DELETED {
            let base = Some(digest);
            self.agreed.push(Agreed { base, unsure: Vec::new(), stat: None, path: path.into() });
        }
        self.write(private)
    }

    fn write<P: Storage>(&self, private: &mut P) -> Result<(), P::Error> {
        let line = |a: &Agreed| {
            let stat = a.stat.map_or("-\t-".into(), |s| format!("{}\t{}", s.len, s.modified));
            let base = a.base.as_ref().map_or("-".into(), hex);
            let unsure: String = a.unsure.iter().map(|d| format!(",{}", hex(d))).collect();
            format!("{base}{unsure}\t{stat}\t{}\n", a.path)
        };
        let lines: String = self.agreed.iter().map(line).collect();
        private.replace(&record(self.card), &[lines.as_bytes()])
    }

    pub fn next<V, P, E>(
        &mut self,
        vault: &mut V,
        private: &mut P,
        card: u64,
        restart: bool,
    ) -> Result<Message<'static>, E>
    where
        V: Storage<Error = E>,
        P: Storage<Error = E>,
    {
        let restart = restart || card != self.card;
        self.meet(private, card)?;
        if restart {
            self.start(vault)?;
        }
        if let Some(given) = &self.given {
            // 返事が届かなかった
            return Ok(Message::Give { id: given.id, total: given.data.len() as u32 });
        }
        if !self.unchecked.is_empty() {
            self.check(vault)?;
            if !self.unchecked.is_empty() {
                return Ok(Message::Checking);
            }
            self.write(private)?;
            self.changes.sort_unstable_by(|a, b| b.cmp(a));
        }
        while let Some(change) = self.changes.pop() {
            if let Some(given) = self.prepare(vault, change)? {
                let given = self.given.insert(given);
                return Ok(Message::Give { id: given.id, total: given.data.len() as u32 });
            }
        }
        Ok(Message::Nothing)
    }

    /// 保存先にあるものを調べ始める。
    fn start<V: Storage>(&mut self, vault: &mut V) -> Result<(), V::Error> {
        self.given = None;
        self.unchecked.clear();
        self.changes.clear();
        let mut names = Vec::new();
        vault.list("", &mut |name, folder| {
            if !folder && is_receivable(name) {
                names.push(String::from(name));
            }
        })?;
        // 保存先が見えなくなっただけのときに、カードの原稿をすべて消さない
        if !names.is_empty() {
            let gone =
                self.agreed.iter().filter(|a| !names.iter().any(|n| is_same_name(n, &a.path)));
            self.changes = gone.map(|a| Change::Deleted(a.path.clone())).collect();
        }
        names.sort_unstable_by(|a, b| b.cmp(a));
        for name in names {
            if let Some(stat) = vault.stat(&name)?
                && stat.len <= MAX_BODY.into()
            {
                self.unchecked.push((name, stat));
            }
        }
        self.changes.sort_unstable_by(|a, b| b.cmp(a));
        Ok(())
    }

    /// 前にそろえた内容から変わったものを探す。
    fn check<V: Storage>(&mut self, vault: &mut V) -> Result<(), V::Error> {
        let mut checks = 0;
        while checks < CHECKS
            && let Some((name, stat)) = self.unchecked.pop()
        {
            let agreed = self.agreed.iter_mut().find(|a| is_same_name(&a.path, &name));
            let Some(agreed) = agreed else {
                self.changes.push(Change::Added(name));
                continue;
            };
            if agreed.unsure.is_empty() && agreed.stat == Some(stat) {
                continue;
            }
            checks += 1;
            match digest_file(vault, &name)? {
                Some((digest, _)) if agreed.unsure.is_empty() && agreed.base == Some(digest) => {
                    agreed.stat = Some(stat);
                }
                _ => self.changes.push(Change::Edited(agreed.path.clone(), name)),
            }
        }
        Ok(())
    }

    /// 渡せるようにする。調べた後になくなったものや、文章でないものは渡さない。
    fn prepare<V: Storage>(
        &mut self,
        vault: &mut V,
        change: Change,
    ) -> Result<Option<Given>, V::Error> {
        let (path, name) = match change {
            Change::Added(name) => (name.clone(), Some(name)),
            Change::Edited(path, name) => (path, Some(name)),
            Change::Deleted(path) => (path, None),
        };
        let (digest, body) = match name {
            Some(name) if vault.stat(&name)?.is_some() => {
                let body = crate::read(vault, &name)?;
                if body.len() > MAX_BODY as usize || core::str::from_utf8(&body).is_err() {
                    return Ok(None);
                }
                (sha256(&body), body)
            }
            Some(_) => return Ok(None),
            None => (DELETED, Vec::new()),
        };
        let agreed = self.agreed.iter().find(|a| is_same_name(&a.path, &path));
        let known =
            agreed.iter().flat_map(|a| a.known()).filter(|&d| *d != digest).copied().collect();
        let Ok(head) = (Head { path: &path, digest, known }).encode() else { return Ok(None) };
        let id = transfer_id(&head);
        Ok(Some(Given { id, path, digest, data: [head, body].concat() }))
    }

    pub fn fetch<P: Storage>(
        &mut self,
        private: &mut P,
        id: u64,
        offset: u32,
        len: u16,
    ) -> Message<'_> {
        let refused = Message::Refused { id, reason: Reason::Storage };
        let given = self.given.as_ref().filter(|given| given.id == id);
        let Some(end) = given.map(|given| given.data.len().min(offset as usize + len as usize))
        else {
            return refused;
        };
        if given.is_some_and(|given| end == given.data.len()) && self.may_arrive(private).is_err() {
            return refused;
        }
        match self.given.as_ref().and_then(|given| given.data.get(offset as usize..end)) {
            Some(payload) => Message::Data { id, offset, payload },
            None => refused,
        }
    }

    /// 最後まで渡す直前に呼ぶ。知らせが届かなくても、カードはこの内容を持っているかもしれない。
    fn may_arrive<P: Storage>(&mut self, private: &mut P) -> Result<(), P::Error> {
        let Some(Given { path, digest, .. }) = &self.given else { return Ok(()) };
        if *digest == DELETED {
            return Ok(());
        }
        let index = match self.agreed.iter().position(|a| is_same_name(&a.path, path)) {
            Some(index) => index,
            None => {
                let path = path.clone();
                self.agreed.push(Agreed { base: None, unsure: Vec::new(), stat: None, path });
                self.agreed.len() - 1
            }
        };
        let agreed = &mut self.agreed[index];
        if agreed.known().any(|known| known == digest) {
            return Ok(());
        }
        if agreed.unsure.len() == MAX_UNSURE {
            agreed.unsure.remove(0);
        }
        agreed.unsure.push(*digest);
        self.write(private)
    }

    /// 相手が受け取り終えたもの。
    pub fn took(&mut self, id: u64) -> Option<(String, Digest)> {
        let given = self.given.take_if(|given| given.id == id)?;
        Some((given.path, given.digest))
    }
}

fn parse(line: &str) -> Option<Agreed> {
    let mut fields = line.splitn(4, '\t');
    let mut digests = fields.next()?.split(',').map(parse_digest);
    let base = digests.next()?;
    let unsure = digests.flatten().collect();
    let (len, modified) = (fields.next()?.parse(), fields.next()?.parse());
    let stat = len.ok().zip(modified.ok()).map(|(len, modified)| Stat { len, modified });
    Some(Agreed { base, unsure, stat, path: fields.next()?.into() })
}

pub(crate) fn hex(digest: &Digest) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn parse_digest(hex: &str) -> Option<Digest> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(digest)
}

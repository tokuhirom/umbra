use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::Storage;

use crate::head::is_receivable;
use crate::unsent::Unsent;

const PATH: &str = ".umbra/card";
/// カードにもとからある原稿を、一度に未送信の一覧へ加える数。一覧は全件を RAM に置くので小さくする。
const BATCH: usize = 50;

/// カードの番号と、もとからある原稿を相手に知らせ終えたところ。
///
/// スマホは、番号ごとに、カードと最後にそろえた内容を覚える。`.umbra/card` に 16 進の番号を置き、
/// 知らせている途中なら、タブと、最後に知らせた名前が続く。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Card {
    pub id: u64,
    /// 名前がこれより後ろの原稿は、まだ知らせていない。全部済んだら `None`。
    after: Option<String>,
}

impl Card {
    /// まだ番号がないか、読めなければ `None`。番号を付け直しても、文章は失われない。
    pub fn load<S: Storage>(storage: &mut S) -> Result<Option<Self>, S::Error> {
        if storage.stat(PATH)?.is_none() {
            return Ok(None);
        }
        let mut buf = [0; 1024];
        let len = storage.read(PATH, 0, &mut buf)?;
        Ok(core::str::from_utf8(&buf[..len]).ok().and_then(Self::parse))
    }

    fn parse(text: &str) -> Option<Self> {
        let (id, after) = match text.split_once('\t') {
            Some((id, after)) => (id, Some(after.into())),
            None => (text, None),
        };
        let id = u64::from_str_radix(id, 16).ok().filter(|&id| id != 0)?;
        Some(Self { id, after })
    }

    /// 受け取った時刻を番号にする。同じスマホから、2 枚のカードに同じ時刻は届かない。
    pub fn create<S: Storage>(storage: &mut S, unix: u64) -> Result<Self, S::Error> {
        let card = Self { id: unix.max(1), after: Some(String::new()) };
        card.save(storage)?;
        Ok(card)
    }

    fn save<S: Storage>(&self, storage: &mut S) -> Result<(), S::Error> {
        let text = match &self.after {
            Some(after) => format!("{:x}\t{after}", self.id),
            None => format!("{:x}", self.id),
        };
        storage.replace(PATH, &[text.as_bytes()])
    }

    /// まだ知らせていない原稿を、いくつか一覧に加える。加えるものがなければ偽を返す。
    pub fn announce<S: Storage>(
        &mut self,
        storage: &mut S,
        unsent: &mut Unsent,
    ) -> Result<bool, S::Error> {
        let Some(after) = &self.after else { return Ok(false) };
        let mut names: Vec<String> = Vec::with_capacity(BATCH);
        storage.list("", &mut |name, folder| {
            if folder || !is_receivable(name) || name <= after.as_str() {
                return;
            }
            // 名前の順に、前から `BATCH` 件だけを残す
            let at = names.partition_point(|other| other.as_str() < name);
            if at < BATCH {
                names.truncate(BATCH - 1);
                names.insert(at, name.into());
            }
        })?;
        let paths: Vec<&str> = names.iter().map(String::as_str).collect();
        unsent.announce(storage, &paths)?;
        self.after = names.pop();
        self.save(storage)?;
        Ok(self.after.is_some())
    }
}

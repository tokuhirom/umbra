use alloc::string::String;
use alloc::vec::Vec;

/// UTF-8 のギャップバッファ。位置はすべてギャップを除いたバイト位置で表す。
///
/// 位置が文字境界にない場合は panic する。
#[derive(Debug, Clone, Default)]
pub struct GapBuffer {
    data: Vec<u8>,
    gap_start: usize,
    gap_end: usize,
}

impl GapBuffer {
    const MIN_GAP: usize = 256;

    /// `String` を渡せば複製せずに使う。
    pub fn new(text: impl Into<String>) -> Self {
        let data = text.into().into_bytes();
        let end = data.len();
        Self { data, gap_start: end, gap_end: end }
    }

    /// 全部で `capacity` バイトまで入る場所を取っておく。それまでは確保し直さない。
    ///
    /// 確保し直すと、その間だけ新旧 2 つぶんのメモリを使う。
    pub fn reserve(&mut self, capacity: usize) {
        if self.data.len() < capacity {
            self.widen_gap(capacity - self.data.len());
        }
    }

    /// 今の内容を捨て、`fill` が書き込んだ `len` バイトに入れ替える。場所は使い回す。
    ///
    /// `fill` が失敗したときは空になる。書き込まれたものが UTF-8 でなければ、空にして偽を返す。
    pub fn load<E>(
        &mut self,
        len: usize,
        fill: impl FnOnce(&mut [u8]) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.gap_start = 0;
        self.gap_end = self.data.len();
        self.reserve(len);
        fill(&mut self.data[..len])?;
        let valid = core::str::from_utf8(&self.data[..len]).is_ok();
        if valid {
            self.gap_start = len;
        }
        Ok(valid)
    }

    pub fn len(&self) -> usize {
        self.data.len() - (self.gap_end - self.gap_start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn insert(&mut self, at: usize, text: &str) {
        self.move_gap(at);
        if self.gap_end - self.gap_start < text.len() {
            self.grow(text.len());
        }
        let end = self.gap_start + text.len();
        self.data[self.gap_start..end].copy_from_slice(text.as_bytes());
        self.gap_start = end;
    }

    pub fn remove(&mut self, start: usize, end: usize) -> String {
        assert!(start <= end && self.is_boundary(end));
        self.move_gap(start);
        let new_end = self.gap_end + (end - start);
        let removed = self.data[self.gap_end..new_end].to_vec();
        self.gap_end = new_end;
        String::from_utf8(removed).expect("text between boundaries is UTF-8")
    }

    pub fn is_boundary(&self, at: usize) -> bool {
        at == self.len() || (at < self.len() && !is_continuation(self.byte(at)))
    }

    /// `at` から始まる文字。末尾なら `None`。
    pub fn char_at(&self, at: usize) -> Option<char> {
        if at >= self.len() {
            return None;
        }
        let first = self.byte(at);
        let len = match first {
            0..0x80 => return Some(char::from(first)),
            0x80..0xe0 => 2,
            0xe0..0xf0 => 3,
            _ => 4,
        };
        let mut bytes = [0; 4];
        for (i, b) in bytes[..len].iter_mut().enumerate() {
            *b = self.byte(at + i);
        }
        let s = core::str::from_utf8(&bytes[..len]).expect("position is on a char boundary");
        s.chars().next()
    }

    /// `at` の直前の文字。
    pub fn char_before(&self, at: usize) -> Option<char> {
        let start = (0..at).rev().find(|&i| !is_continuation(self.byte(i)))?;
        self.char_at(start)
    }

    /// `at` 以降の (位置, 文字)。
    pub fn chars_from(&self, at: usize) -> impl Iterator<Item = (usize, char)> + '_ {
        let mut pos = at;
        core::iter::from_fn(move || {
            let c = self.char_at(pos)?;
            let item = (pos, c);
            pos += c.len_utf8();
            Some(item)
        })
    }

    /// `pos` を含む行 (改行から改行まで) の先頭。`from` より前にあるときは `from`。
    pub fn line_start(&self, from: usize, pos: usize) -> usize {
        (from..pos).rev().find(|&i| self.byte(i) == b'\n').map_or(from, |i| i + 1)
    }

    /// 全体を前後 2 つの断片で返す。連結せずにファイルへ書き出せる。
    pub fn as_slices(&self) -> (&[u8], &[u8]) {
        (&self.data[..self.gap_start], &self.data[self.gap_end..])
    }

    /// `query` が現れる位置。重なるものは先頭側だけを数え、ASCII の大文字と小文字は区別しない。
    pub fn matches<'a>(&'a self, query: &'a str) -> impl Iterator<Item = usize> + 'a {
        let query = query.as_bytes();
        let mut at = 0;
        core::iter::from_fn(move || {
            while !query.is_empty() && at + query.len() <= self.len() {
                let start = at;
                if query.iter().zip(at..).all(|(b, i)| b.eq_ignore_ascii_case(&self.byte(i))) {
                    at += query.len();
                    return Some(start);
                }
                at += 1;
            }
            None
        })
    }

    fn byte(&self, at: usize) -> u8 {
        let gap = self.gap_end - self.gap_start;
        self.data[if at < self.gap_start { at } else { at + gap }]
    }

    fn move_gap(&mut self, at: usize) {
        assert!(self.is_boundary(at), "{at} is not a char boundary");
        if at < self.gap_start {
            let n = self.gap_start - at;
            self.data.copy_within(at..self.gap_start, self.gap_end - n);
            self.gap_start -= n;
            self.gap_end -= n;
        } else {
            let n = at - self.gap_start;
            self.data.copy_within(self.gap_end..self.gap_end + n, self.gap_start);
            self.gap_start += n;
            self.gap_end += n;
        }
    }

    /// 空きが `needed` 以上になるようギャップを広げる。
    fn grow(&mut self, needed: usize) {
        self.widen_gap(needed.max(Self::MIN_GAP).max(self.len() / 8));
    }

    fn widen_gap(&mut self, extra: usize) {
        let old_len = self.data.len();
        self.data.reserve_exact(extra);
        self.data.resize(old_len + extra, 0);
        self.data.copy_within(self.gap_end..old_len, self.gap_end + extra);
        self.gap_end += extra;
    }
}

fn is_continuation(b: u8) -> bool {
    b & 0xc0 == 0x80
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(b: &GapBuffer) -> String {
        b.chars_from(0).map(|(_, c)| c).collect()
    }

    #[test]
    fn edits_across_the_gap() {
        let mut b = GapBuffer::new("私の名前");
        b.insert(3, "たち");
        b.insert(0, "a𠮷");
        assert_eq!(text(&b), "a𠮷私たちの名前");
        assert_eq!(b.remove(1, 8), "𠮷私");
        assert_eq!(text(&b), "aたちの名前");
        assert_eq!(b.char_before(4), Some('た'));
        assert_eq!(b.char_before(0), None);
        let (head, tail) = b.as_slices();
        assert_eq!([head, tail].concat(), "aたちの名前".as_bytes());
    }

    #[test]
    fn grows_with_text_on_both_sides() {
        let mut b = GapBuffer::new("始終");
        for _ in 0..1000 {
            b.insert(3, "あ");
        }
        assert_eq!(text(&b), ["始", &"あ".repeat(1000), "終"].concat());
    }

    #[test]
    fn finds_matches_across_the_gap() {
        let mut b = GapBuffer::new("猫とNekoと子猫");
        b.insert(9, "");
        let find = |q: &str| b.matches(q).collect::<Vec<_>>();
        assert_eq!(find("猫"), [0, 16]);
        assert_eq!(find("nEKO"), [6]);
        assert_eq!(find("子猫"), [13]);
        assert_eq!(find(""), []);
        assert_eq!(find("猫とNekoと子猫。"), []);
        assert_eq!(GapBuffer::new("ああああ").matches("ああ").collect::<Vec<_>>(), [0, 6]);
    }

    #[test]
    fn loads_into_the_same_place() {
        let mut b = GapBuffer::new("前の文章");
        b.reserve(100);
        b.insert(3, "x");
        let place = b.data.as_ptr();
        let fill = |text: &'static [u8]| {
            move |to: &mut [u8]| {
                to.copy_from_slice(text);
                Ok::<_, ()>(())
            }
        };
        assert_eq!(b.load(6, fill("次の".as_bytes())), Ok(true));
        b.insert(6, &"あ".repeat(31));
        assert_eq!(text(&b), ["次の", &"あ".repeat(31)].concat());
        assert_eq!((b.data.as_ptr(), b.data.len()), (place, 100));

        assert_eq!(b.load(2, fill(&[0x82, 0xa0])), Ok(false));
        assert!(b.is_empty());
        assert_eq!(b.load(50, |_| Err("読めない")), Err("読めない"));
        assert!(b.is_empty());
    }

    #[test]
    #[should_panic(expected = "not a char boundary")]
    fn rejects_positions_inside_a_char() {
        GapBuffer::new("あ").insert(1, "x");
    }
}

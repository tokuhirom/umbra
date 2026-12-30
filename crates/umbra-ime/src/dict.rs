use alloc::string::String;

/// 辞書の 1 語。表記は大きいので持たず、必要になったら [`Dictionary::push_surface`] で取り出す。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    /// 辞書の中での番号。意味は辞書ごとに違う。
    pub id: u32,
    pub cost: i16,
    pub left_id: u16,
    pub right_id: u16,
    /// 助詞・助動詞など、前の語にくっついて同じ文節になる語。
    pub functional: bool,
}

pub trait Dictionary {
    /// 文頭・文末の文脈 ID。
    const BOUNDARY_ID: u16 = 0;

    /// `input` の先頭に一致する語をすべて列挙する。
    /// `found` の第 1 引数は一致した読みのバイト長。
    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word));

    /// 語の表記を `out` に足す。`reading` は [`Dictionary::common_prefixes`] で一致した読み。
    fn push_surface(&self, id: u32, reading: &str, out: &mut String);

    /// `input` の先頭に一致する、利用者が選んだことのある語の (読みのバイト長, 表記)。
    fn learned_prefixes(&self, _input: &str, _found: &mut dyn FnMut(usize, &str)) {}

    /// 直前の語の `right_id` と次の語の `left_id` の連接コスト。
    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16;

    /// 辞書にない文字 1 文字ぶんの (文脈 ID, コスト)。
    fn unknown(&self) -> (u16, i16);

    /// 文脈 ID (`left_id`) そのものの珍しさ。連接コストの大小を使わない方式が、
    /// 品詞の違う語の単語コストを比べるために足す。
    fn rarity(&self, _left_id: u16) -> i16 {
        0
    }
}

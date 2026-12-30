/// 辞書の 1 語。`surface` は辞書の領域を直接指す。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word<'d> {
    pub surface: &'d str,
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
    fn common_prefixes<'d>(&'d self, input: &str, found: &mut dyn FnMut(usize, Word<'d>));

    /// 直前の語の `right_id` と次の語の `left_id` の連接コスト。
    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16;

    /// 辞書にない文字 1 文字ぶんの (文脈 ID, コスト)。
    fn unknown(&self) -> (u16, i16);
}

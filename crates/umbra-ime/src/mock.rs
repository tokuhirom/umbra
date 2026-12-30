//! 動作確認用の小さな辞書。コストは手で決めた仮の値。

use alloc::string::String;

use crate::dict::{Dictionary, Word};

const NOUN: u16 = 1;
const PARTICLE: u16 = 2;
const PREDICATE: u16 = 3;
const AUX: u16 = 4;
const UNKNOWN: u16 = 5;

/// `CONNECTION[直前の語][次の語]`
#[rustfmt::skip]
const CONNECTION: [[i16; 6]; 6] = [
    //  境界  名詞  助詞  用言 助動詞 未知
    [    0,    0, 3000,  200, 3000,    0], // 境界
    [  300, 1200,    0,  900,  100,  800], // 名詞
    [  600,    0,  500,    0, 1500,  300], // 助詞
    [    0,  500,  600, 1200,  200,  800], // 用言
    [    0,  700,  400,  900,  300,  800], // 助動詞
    [    0,  800,  300,  800,  600,    0], // 未知語
];

/// (読み, 表記, 品詞, コスト)
const WORDS: &[(&str, &str, u16, i16)] = &[
    ("が", "が", PARTICLE, 200),
    ("で", "で", PARTICLE, 200),
    ("と", "と", PARTICLE, 250),
    ("に", "に", PARTICLE, 200),
    ("の", "の", PARTICLE, 100),
    ("は", "は", PARTICLE, 150),
    ("へ", "へ", PARTICLE, 300),
    ("も", "も", PARTICLE, 250),
    ("を", "を", PARTICLE, 50),
    ("です", "です", AUX, 100),
    ("でした", "でした", AUX, 200),
    ("ます", "ます", AUX, 300),
    ("、", "、", AUX, 0),
    ("。", "。", AUX, 0),
    ("あめ", "雨", NOUN, 1000),
    ("あめ", "飴", NOUN, 1400),
    ("かく", "書く", PREDICATE, 1000),
    ("かく", "描く", PREDICATE, 1300),
    ("かく", "各", NOUN, 1800),
    ("かく", "核", NOUN, 1900),
    ("かきます", "書きます", PREDICATE, 1000),
    ("かきます", "描きます", PREDICATE, 1300),
    ("きもの", "着物", NOUN, 1300),
    ("きょう", "今日", NOUN, 900),
    ("きょう", "京", NOUN, 1800),
    ("ここ", "ここ", NOUN, 800),
    ("しずか", "静か", NOUN, 1000),
    ("なかの", "中野", NOUN, 1300),
    ("なまえ", "名前", NOUN, 1000),
    ("にほんご", "日本語", NOUN, 1000),
    ("にゅうりょく", "入力", NOUN, 1000),
    ("ぬぐ", "脱ぐ", PREDICATE, 1100),
    ("は", "歯", NOUN, 1700),
    ("は", "葉", NOUN, 1800),
    ("はきもの", "履物", NOUN, 1200),
    ("ぶんしょう", "文章", NOUN, 1000),
    ("へんかん", "変換", NOUN, 1000),
    ("へんかん", "返還", NOUN, 1400),
    ("わたし", "私", NOUN, 800),
];

#[derive(Debug, Clone, Copy, Default)]
pub struct MockDictionary;

impl Dictionary for MockDictionary {
    fn common_prefixes(&self, input: &str, found: &mut dyn FnMut(usize, Word)) {
        for (i, &(reading, _, id, cost)) in WORDS.iter().enumerate() {
            if input.starts_with(reading) {
                let functional = matches!(id, PARTICLE | AUX);
                let word = Word { id: i as u32, cost, left_id: id, right_id: id, functional };
                found(reading.len(), word);
            }
        }
    }

    fn push_surface(&self, id: u32, _reading: &str, out: &mut String) {
        out.push_str(WORDS[id as usize].1);
    }

    fn connection_cost(&self, right_id: u16, left_id: u16) -> i16 {
        CONNECTION[right_id as usize][left_id as usize]
    }

    fn unknown(&self) -> (u16, i16) {
        (UNKNOWN, 3000)
    }
}

//! ローマ字かな変換。

use alloc::string::String;

#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    ("a", "あ"), ("i", "い"), ("u", "う"), ("e", "え"), ("o", "お"),
    ("ka", "か"), ("ki", "き"), ("ku", "く"), ("ke", "け"), ("ko", "こ"),
    ("sa", "さ"), ("si", "し"), ("shi", "し"), ("su", "す"), ("se", "せ"), ("so", "そ"),
    ("ta", "た"), ("ti", "ち"), ("chi", "ち"), ("tu", "つ"), ("tsu", "つ"), ("te", "て"), ("to", "と"),
    ("na", "な"), ("ni", "に"), ("nu", "ぬ"), ("ne", "ね"), ("no", "の"), ("nn", "ん"),
    ("ha", "は"), ("hi", "ひ"), ("hu", "ふ"), ("fu", "ふ"), ("he", "へ"), ("ho", "ほ"),
    ("ma", "ま"), ("mi", "み"), ("mu", "む"), ("me", "め"), ("mo", "も"),
    ("ya", "や"), ("yu", "ゆ"), ("yo", "よ"),
    ("ra", "ら"), ("ri", "り"), ("ru", "る"), ("re", "れ"), ("ro", "ろ"),
    ("wa", "わ"), ("wi", "うぃ"), ("we", "うぇ"), ("wo", "を"),
    ("ga", "が"), ("gi", "ぎ"), ("gu", "ぐ"), ("ge", "げ"), ("go", "ご"),
    ("za", "ざ"), ("zi", "じ"), ("ji", "じ"), ("zu", "ず"), ("ze", "ぜ"), ("zo", "ぞ"),
    ("da", "だ"), ("di", "ぢ"), ("du", "づ"), ("de", "で"), ("do", "ど"),
    ("ba", "ば"), ("bi", "び"), ("bu", "ぶ"), ("be", "べ"), ("bo", "ぼ"),
    ("pa", "ぱ"), ("pi", "ぴ"), ("pu", "ぷ"), ("pe", "ぺ"), ("po", "ぽ"),
    ("va", "ゔぁ"), ("vi", "ゔぃ"), ("vu", "ゔ"), ("ve", "ゔぇ"), ("vo", "ゔぉ"),
    ("kya", "きゃ"), ("kyu", "きゅ"), ("kyo", "きょ"),
    ("sya", "しゃ"), ("syu", "しゅ"), ("sye", "しぇ"), ("syo", "しょ"),
    ("sha", "しゃ"), ("shu", "しゅ"), ("she", "しぇ"), ("sho", "しょ"),
    ("tya", "ちゃ"), ("tyu", "ちゅ"), ("tye", "ちぇ"), ("tyo", "ちょ"),
    ("cha", "ちゃ"), ("chu", "ちゅ"), ("che", "ちぇ"), ("cho", "ちょ"),
    ("tcha", "っちゃ"), ("tchi", "っち"), ("tchu", "っちゅ"), ("tcho", "っちょ"),
    ("nya", "にゃ"), ("nyu", "にゅ"), ("nyo", "にょ"),
    ("hya", "ひゃ"), ("hyu", "ひゅ"), ("hyo", "ひょ"),
    ("mya", "みゃ"), ("myu", "みゅ"), ("myo", "みょ"),
    ("rya", "りゃ"), ("ryu", "りゅ"), ("ryo", "りょ"),
    ("gya", "ぎゃ"), ("gyu", "ぎゅ"), ("gyo", "ぎょ"),
    ("zya", "じゃ"), ("zyu", "じゅ"), ("zye", "じぇ"), ("zyo", "じょ"),
    ("ja", "じゃ"), ("ju", "じゅ"), ("je", "じぇ"), ("jo", "じょ"),
    ("jya", "じゃ"), ("jyu", "じゅ"), ("jyo", "じょ"),
    ("dya", "ぢゃ"), ("dyu", "ぢゅ"), ("dyo", "ぢょ"),
    ("bya", "びゃ"), ("byu", "びゅ"), ("byo", "びょ"),
    ("pya", "ぴゃ"), ("pyu", "ぴゅ"), ("pyo", "ぴょ"),
    ("fa", "ふぁ"), ("fi", "ふぃ"), ("fe", "ふぇ"), ("fo", "ふぉ"),
    ("tha", "てゃ"), ("thi", "てぃ"), ("thu", "てゅ"),
    ("dha", "でゃ"), ("dhi", "でぃ"), ("dhu", "でゅ"),
    ("twu", "とぅ"), ("dwu", "どぅ"),
    ("xa", "ぁ"), ("xi", "ぃ"), ("xu", "ぅ"), ("xe", "ぇ"), ("xo", "ぉ"),
    ("xya", "ゃ"), ("xyu", "ゅ"), ("xyo", "ょ"), ("xtu", "っ"), ("xtsu", "っ"), ("xwa", "ゎ"),
    ("la", "ぁ"), ("li", "ぃ"), ("lu", "ぅ"), ("le", "ぇ"), ("lo", "ぉ"),
    ("lya", "ゃ"), ("lyu", "ゅ"), ("lyo", "ょ"), ("ltu", "っ"), ("ltsu", "っ"), ("lwa", "ゎ"),
    ("-", "ー"), (",", "、"), (".", "。"), ("[", "「"), ("]", "」"),
    ("!", "！"), ("?", "？"), ("~", "〜"),
];

/// 未入力の状態でこの文字が来たら読みの入力を始めるか。
///
/// `-` や `#` などは Markdown の記法として行頭でそのまま打てるように除いてある。
pub fn starts_reading(c: char) -> bool {
    c.is_ascii_lowercase() || matches!(c, ',' | '.' | '[' | ']' | '!' | '?')
}

/// `pending` (未確定のローマ字) に 1 文字加え、確定したかなを `out` に追記する。
pub fn feed(pending: &mut String, out: &mut String, c: char) {
    pending.push(c);
    while let Some(first) = pending.chars().next() {
        if let Some(&(_, kana)) = TABLE.iter().find(|(r, _)| *r == pending.as_str()) {
            out.push_str(kana);
            pending.clear();
            return;
        }
        if TABLE.iter().any(|(r, _)| r.starts_with(pending.as_str())) {
            return;
        }
        // 先頭 1 文字はもう表に当てはまらない。撥音・促音か、そのままの文字として出す。
        let second = pending[first.len_utf8()..].chars().next();
        if first == 'n' {
            out.push('ん');
        } else if first.is_ascii_lowercase() && second == Some(first) {
            out.push('っ');
        } else {
            out.push(first);
        }
        pending.remove(0);
    }
}

/// 残ったローマ字を確定させる。末尾の `n` は「ん」にする。
pub fn flush(pending: &mut String, out: &mut String) {
    out.push_str(if pending == "n" { "ん" } else { pending });
    pending.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kana(input: &str) -> String {
        let (mut pending, mut out) = (String::new(), String::new());
        for c in input.chars() {
            feed(&mut pending, &mut out, c);
        }
        flush(&mut pending, &mut out);
        out
    }

    #[test]
    fn converts_romaji() {
        for (input, expected) in [
            ("nihongonyuuryoku", "にほんごにゅうりょく"),
            ("gakkou", "がっこう"),
            ("matcha", "まっちゃ"),
            ("kan", "かん"),
            ("kannji", "かんじ"),
            ("kanji", "かんじ"),
            ("kon'nichi", "こん'にち"),
            ("ra-men,desu.", "らーめん、です。"),
            ("qa", "qあ"),
            ("USB3ga", "USB3が"),
        ] {
            assert_eq!(kana(input), expected, "{input}");
        }
    }
}

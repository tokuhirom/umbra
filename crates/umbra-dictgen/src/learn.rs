//! 学習しながら書き進めたときの変換の質。
//!
//! 評価文を先頭から順に変換し、違っていれば候補選びと文節伸縮で正解に直してから確定する人を模擬する。

use std::collections::VecDeque;

use umbra_ime::{Converter, MAX_CONVERT_CHARS, Personal, Segment};

use crate::eval::{Case, Miss, miss};

/// 今の区切りからこの文字数まで伸ばして、正解になる区切りを探す。
const MAX_EXTEND: usize = 6;

pub struct Outcome<'a> {
    pub case: &'a Case,
    /// 直す前の変換結果。
    pub output: String,
    pub miss: Option<Miss>,
    /// 直した文節の数。最後まで直せなければ `None`。
    pub fixes: Option<usize>,
}

/// 一度に変換できる長さの件を順に処理する。`learn` が偽なら覚えない。
pub fn replay<'a>(
    converter: &impl Converter,
    cases: &'a [Case],
    personal: &mut Personal,
    learn: bool,
) -> Vec<Outcome<'a>> {
    let short = cases.iter().filter(|c| c.reading.chars().count() <= MAX_CONVERT_CHARS);
    let mut outcomes = Vec::new();
    for case in short {
        let segments = converter.convert(&case.reading, personal);
        let output: String = segments.iter().map(Segment::surface).collect();
        let miss = case.expected.iter().map(|e| miss(&output, e)).min().flatten();
        let fixed = case
            .expected
            .iter()
            .find_map(|e| correct(converter, personal, &case.reading, segments.clone(), e));
        if let Some(segments) = fixed.as_ref().filter(|_| learn) {
            personal.learn(converter, segments);
        }
        let fixes = fixed.map(|s| s.iter().filter(|s| s.is_corrected()).count());
        outcomes.push(Outcome { case, output, miss, fixes });
    }
    outcomes
}

/// 前の文節から順に、候補にあれば選び、なければ区切りを変えて `expected` に直す。
fn correct(
    converter: &impl Converter,
    personal: &Personal,
    reading: &str,
    segments: Vec<Segment>,
    expected: &str,
) -> Option<Vec<Segment>> {
    let mut queue = VecDeque::from(segments);
    let (mut reading, mut expected) = (reading, expected);
    let mut done = Vec::new();
    while let Some(mut segment) = queue.pop_front() {
        // 最初の結果のままでよければ変えない。そうでなければ、最も長く一致する候補を選ぶ
        let pick = |segment: &Segment| {
            let fits = |c: &str| {
                expected
                    .strip_prefix(c)
                    .is_some_and(|rest| rest.is_empty() == (segment.reading.len() == reading.len()))
            };
            let all = segment.candidates.iter().enumerate().filter(|(_, c)| fits(c));
            if fits(segment.surface()) {
                Some(segment.selected)
            } else {
                all.max_by_key(|(_, c)| c.len()).map(|(i, _)| i)
            }
        };
        if let Some(i) = pick(&segment) {
            segment.selected = i;
        } else {
            let now = segment.reading.chars().count();
            let longest = reading.chars().count().min(now + MAX_EXTEND);
            let mut lengths: Vec<usize> = (1..=longest).filter(|&n| n != now).collect();
            lengths.sort_by_key(|n| n.abs_diff(now));
            segment = lengths.into_iter().find_map(|n| {
                let end = reading.char_indices().nth(n).map_or(reading.len(), |(i, _)| i);
                let mut segment = converter.convert_as_one(&reading[..end], personal);
                segment.selected = pick(&segment)?;
                segment.resized = true;
                Some(segment)
            })?;
            queue = converter.convert(&reading[segment.reading.len()..], personal).into();
        }
        reading = &reading[segment.reading.len()..];
        expected = &expected[segment.surface().len()..];
        done.push(segment);
    }
    expected.is_empty().then_some(done)
}

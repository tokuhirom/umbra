use umbra_dictgen::classes::cluster;
use umbra_dictgen::eval::{Miss, convert, miss};
use umbra_dictgen::heuristic::{Unigram, longest_match};
use umbra_dictgen::image::{Image, build};
use umbra_dictgen::open;
use umbra_dictgen::select::{composable, rank};
use umbra_dictgen::source::{Entry, Matrix, Source};
use umbra_ime::Dictionary;

const NOUN: u16 = 1;
const PARTICLE: u16 = 2;
const VERB: u16 = 3;

/// 文脈 ID は、文頭・文末、名詞、助詞、動詞、名詞と同じつながり方の 5 種類。
fn source() -> Source {
    let words = [
        ("わたし", "私", NOUN, 3000),
        ("わたし", "渡し", NOUN, 6000),
        ("わたしは", "渡しは", NOUN, 9000),
        ("は", "は", PARTICLE, 500),
        ("は", "歯", NOUN, 5000),
        ("を", "を", PARTICLE, 300),
        ("こーひー", "コーヒー", NOUN, 4000),
        ("のむ", "飲む", VERB, 3500),
        ("のむ", "呑む", VERB, 3600),
        ("こくさいれんごうあんぜんほしょうりじかい", "国際連合安全保障理事会", NOUN, 7000),
    ];
    let entries = words
        .iter()
        .map(|&(reading, surface, id, cost)| Entry {
            reading: reading.into(),
            surface: surface.into(),
            left: id,
            right: id,
            cost,
        })
        .collect();
    #[rustfmt::skip]
    let costs = vec![
        0,    100, 9000,  900,  100,
        900, 6000,  100, 6000, 6000,
        900,  200, 5000,  200,  200,
        100, 6000, 1000, 8000, 6000,
        900, 6000,  100, 6000, 6000,
    ];
    let functional = vec![false, false, true, false, false];
    Source::new(entries, Matrix { lefts: 5, costs }, functional, NOUN)
}

fn image(source: &Source) -> Image {
    let all: Vec<usize> = (0..source.entries.len()).collect();
    Image::new(build(source, &cluster(&source.matrix, 4, NOUN), &all)).unwrap()
}

fn found<D: Dictionary>(dict: &D, input: &str) -> Vec<(usize, String, bool, i32)> {
    let mut words = Vec::new();
    dict.common_prefixes(input, &mut |len, w| {
        // コストは 64 刻みに丸められる
        words.push((len, w.surface.to_string(), w.functional, (i32::from(w.cost) + 32) / 64));
    });
    words.sort();
    words
}

#[test]
fn image_returns_every_word_of_the_source() {
    let source = source();
    let image = image(&source);
    for input in source.entries.iter().map(|e| e.reading.as_str()).chain(["わたしはのむ", "ん", ""])
    {
        assert_eq!(found(&image, input), found(&source, input), "{input}");
    }
}

#[test]
fn clustering_merges_ids_that_connect_alike() {
    let classes = cluster(&source().matrix, 4, NOUN);
    assert_eq!((classes.matrix.lefts, classes.matrix.rights()), (4, 4));
    assert_eq!((classes.left[0], classes.right[0]), (0, 0));
    assert_eq!((classes.left[1], classes.right[1]), (1, 1));
    assert_eq!((classes.left[4], classes.right[4]), (1, 1));
}

#[test]
fn every_method_converts_with_the_image() {
    let source = source();
    let image = image(&source);
    let (input, expected) = ("わたしはこーひーをのむ", "私はコーヒーを飲む");
    assert_eq!(convert(&source, input), expected);
    assert_eq!(convert(&image, input), expected);
    assert_eq!(open::convert(&image, input, 0), expected);
    // 「飲む」と「呑む」はコストの差が小さい
    assert_eq!(open::convert(&image, input, 500), "私はコーヒーをのむ");
    let matrix = image.matrix();
    let light = Unigram::new(image, &matrix, 0);
    assert_eq!(convert(&light, input), expected);
    assert_eq!(longest_match(&light, input, 2), expected);
    assert_eq!(longest_match(&light, "", 2), "");
}

#[test]
fn rejects_broken_images() {
    let mut bytes = image(&source()).bytes().to_vec();
    bytes.pop();
    assert!(Image::new(bytes).is_none());
    assert!(Image::new(Vec::new()).is_none());
}

#[test]
fn composable_words_are_kept_last() {
    let mut source = source();
    source.entries.push(Entry {
        reading: "わたしは".into(),
        surface: "私は".into(),
        left: NOUN,
        right: NOUN,
        cost: 3000,
    });
    let source = Source::new(source.entries, source.matrix, source.functional, NOUN);
    let composable = composable(&source);
    let made: Vec<&str> = (0..composable.len())
        .filter(|&i| composable[i])
        .map(|i| source.entries[i].surface.as_str())
        .collect();
    assert_eq!(made, ["私は"]);
    let order = rank(&source, &composable);
    let place = |s: &str| order.iter().position(|&i| source.entries[i].surface == s);
    assert!(place("私") < place("私は"));
}

#[test]
fn misses_are_graded_by_the_worst_difference() {
    for (output, expected, grade) in [
        ("火に油", "火に油", None),
        ("れっぐ", "レッグ", Some(Miss::Kana)),
        ("ひしょちに行く", "避暑地に行く", Some(Miss::Left)),
        ("もので有る", "ものである", Some(Miss::Extra)),
        ("日に油", "火に油", Some(Miss::Wrong)),
        ("ひしょちで有る日", "避暑地である火", Some(Miss::Wrong)),
    ] {
        assert_eq!(miss(output, expected), grade, "{output}");
    }
}

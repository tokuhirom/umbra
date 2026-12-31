use std::cell::Cell;
use std::rc::Rc;

use umbra_dictgen::classes::cluster;
use umbra_dictgen::eval::{Method, Miss, convert, miss};
use umbra_dictgen::image::build;
use umbra_dictgen::select::{composable, rank};
use umbra_dictgen::source::{Entry, Matrix, Source};
use umbra_ime::image::{BLOCK_LEN, BlockCache, BlockReader, ImageDictionary, WordStore, index_len};
use umbra_ime::{Converter, Dictionary, LatticeConverter, Personal};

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
            keep: false,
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

fn image(source: &Source) -> Vec<u8> {
    let all: Vec<usize> = (0..source.entries.len()).collect();
    build(source, &cluster(&source.matrix, 4, NOUN, &[]), &all)
}

fn found<D: Dictionary>(dict: &D, input: &str) -> Vec<(usize, String, bool, i32)> {
    let mut words = Vec::new();
    dict.common_prefixes(input, &mut |len, w| {
        let mut surface = String::new();
        dict.push_surface(w.id, &input[..len], &mut surface);
        // コストは 64 刻みに丸められる
        words.push((len, surface, w.functional, (i32::from(w.cost) + 32) / 64));
    });
    words.sort();
    words
}

#[test]
fn image_returns_every_word_of_the_source() {
    let source = source();
    let bytes = image(&source);
    let image = ImageDictionary::from_bytes(&bytes).unwrap();
    for input in source.entries.iter().map(|e| e.reading.as_str()).chain(["わたしはのむ", "ん", ""])
    {
        assert_eq!(found(&image, input), found(&source, input), "{input}");
    }
}

#[test]
fn clustering_merges_ids_that_connect_alike() {
    let classes = cluster(&source().matrix, 4, NOUN, &[]);
    assert_eq!((classes.matrix.lefts, classes.matrix.rights()), (4, 4));
    assert_eq!((classes.left[0], classes.right[0]), (0, 0));
    assert_eq!((classes.left[1], classes.right[1]), (1, 1));
    assert_eq!((classes.left[4], classes.right[4]), (1, 1));

    let classes = cluster(&source().matrix, 4, NOUN, &[4]);
    assert_eq!((classes.matrix.lefts, classes.matrix.rights()), (5, 5));
    assert_eq!((classes.left[4], classes.right[4]), (4, 4));
}

#[test]
fn every_method_converts_with_the_image() {
    let source = source();
    let bytes = image(&source);
    let image = ImageDictionary::from_bytes(&bytes).unwrap();
    let (input, expected) = ("わたしはこーひーをのむ", "私はコーヒーを飲む");
    assert_eq!(convert(&source, input, Method::Lattice(0)), expected);
    for method in [Method::Lattice(0), Method::Longest(1), Method::Longest(4)] {
        assert_eq!(convert(&image, input, method), expected, "{method:?}");
        assert_eq!(convert(&image, "", method), "");
    }
}

#[test]
fn doubtful_words_stay_in_kana_and_offer_the_kanji_next() {
    let bytes = image(&source());
    let image = ImageDictionary::from_bytes(&bytes).unwrap();
    let segments = LatticeConverter::new(image)
        .with_open_margin(500)
        .convert("わたしはこーひーをのむ", &Personal::default());
    let surfaces: Vec<&str> = segments.iter().map(|s| s.surface()).collect();
    // 「飲む」と「呑む」はコストの差が小さい
    assert_eq!(surfaces, ["私は", "コーヒーを", "のむ"]);
    assert_eq!(segments[2].candidates, ["のむ", "飲む", "呑む", "ノム"]);
}

struct Card {
    words: Vec<u8>,
    broken: Rc<Cell<bool>>,
}

impl BlockReader for Card {
    fn read(&mut self, block: u32, buf: &mut [u8; BLOCK_LEN]) -> bool {
        let from = block as usize * BLOCK_LEN;
        let end = self.words.len().min(from + BLOCK_LEN);
        buf[..end - from].copy_from_slice(&self.words[from..end]);
        !self.broken.get()
    }
}

#[test]
fn words_can_be_read_from_a_card() {
    let bytes = image(&source());
    let (index, words) = bytes.split_at(index_len(&bytes).unwrap());
    let input = "わたしはこーひーをのむ";
    let broken = Rc::new(Cell::new(false));
    let card = Card { words: words.to_vec(), broken: broken.clone() };
    let dict = ImageDictionary::new(index, BlockCache::<_, 1>::new(card)).unwrap();
    assert_eq!(convert(&dict, input, Method::Lattice(0)), "私はコーヒーを飲む");

    // 別の版のカードは受け付けない
    let mut other = words.to_vec();
    other[0] ^= 1;
    let card = Card { words: other, broken: broken.clone() };
    assert!(ImageDictionary::new(index, BlockCache::<_, 1>::new(card)).is_none());
}

#[test]
fn a_removed_card_leaves_the_reading_unconverted() {
    let mut source = source();
    // 残っているブロックだけでは済まない大きさにする
    for i in 0..400 {
        let kana: String =
            [i / 20, i % 20].map(|n| char::from_u32(0x3042 + n).unwrap()).iter().collect();
        let word = source.entries[0].clone();
        source.entries.push(Entry { reading: kana.clone() + "ん", surface: kana + "語", ..word });
    }
    let source = Source::new(source.entries, source.matrix, source.functional, NOUN);
    let bytes = image(&source);
    let (index, words) = bytes.split_at(index_len(&bytes).unwrap());
    assert!(words.len() > 2 * BLOCK_LEN);
    let broken = Rc::new(Cell::new(false));
    let card = Card { words: words.to_vec(), broken: broken.clone() };
    let dict = ImageDictionary::new(index, BlockCache::<_, 1>::new(card)).unwrap();
    broken.set(true);
    let input = "わたしはこーひーをのむ";
    // 1 ブロックだけの RAM を、読めない場所を読もうとして空にする
    assert_eq!(dict.word_store().byte(words.len() - 1), None);
    assert_eq!(convert(&dict, input, Method::Lattice(0)), input);
}

#[test]
fn rejects_broken_images() {
    let mut bytes = image(&source());
    bytes.pop();
    assert!(ImageDictionary::from_bytes(&bytes).is_none());
    assert!(ImageDictionary::from_bytes(&bytes[..10]).is_none());
    assert!(ImageDictionary::from_bytes(&[]).is_none());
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
        keep: false,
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

    let mut source = source;
    source.entries.iter_mut().find(|e| e.surface == "私は").unwrap().keep = true;
    assert_eq!(source.entries[rank(&source, &composable)[0]].surface, "私は");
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

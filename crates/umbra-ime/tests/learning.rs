use umbra_ime::mock::MockDictionary;
use umbra_ime::{
    Action, Converter, Ime, LEARNED_LIMIT, LatticeConverter, LongestMatchConverter, WORDS_LIMIT,
};

type TestIme = Ime<Box<dyn Converter>>;

fn ime() -> TestIme {
    Ime::new(Box::new(LatticeConverter::new(MockDictionary)))
}

/// `romaji` を打って変換し、`actions` のあとの表記を返して確定する。
fn write(ime: &mut TestIme, romaji: &str, actions: &[Action]) -> String {
    romaji.chars().for_each(|c| assert!(ime.handle(Action::Input(c)).consumed));
    ime.handle(Action::Convert);
    actions.iter().for_each(|&a| assert!(ime.handle(a).consumed));
    ime.handle(Action::Commit).commit.unwrap()
}

#[test]
fn a_corrected_word_comes_first_next_time() {
    let mut ime = ime();
    assert_eq!(write(&mut ime, "kaku", &[Action::Convert]), "描く");
    assert_eq!(ime.personal().learned(), "かく\t描く\t1\n");
    assert_eq!(write(&mut ime, "kaku", &[]), "描く");
    // 別の表記に直したら、そちらに入れ替わる
    assert_eq!(write(&mut ime, "kaku", &[Action::Convert]), "書く");
    assert_eq!(ime.personal().learned(), "かく\t書く\t1\n");
}

#[test]
fn particles_are_not_part_of_the_learned_word() {
    let mut ime = ime();
    write(&mut ime, "watashino", &[Action::Convert]);
    assert_eq!(ime.personal().learned(), "");
    write(&mut ime, "henkanwo", &[Action::Convert]);
    assert_eq!(ime.personal().learned(), "へんかん\t返還\t1\n");
}

#[test]
fn distant_words_need_repeated_corrections_but_are_offered_next() {
    let mut ime = ime();
    // 「京」は「今日」より 900 高い
    assert_eq!(write(&mut ime, "kyou", &[Action::Convert]), "京");
    assert_eq!(write(&mut ime, "kyou", &[]), "今日");
    assert_eq!(write(&mut ime, "kyou", &[Action::Convert]), "京");
    assert_eq!(write(&mut ime, "kyou", &[Action::Convert]), "京");
    assert_eq!(write(&mut ime, "kyou", &[]), "京");
    assert_eq!(ime.personal().learned(), "きょう\t京\t3\n");
}

#[test]
fn accepting_the_first_result_is_not_worth_saving() {
    let mut ime = ime();
    write(&mut ime, "amehenkan", &[]);
    assert!(!ime.personal().is_changed());
    write(&mut ime, "kaku", &[Action::Convert]);
    assert!(ime.personal().is_changed());
    ime.personal_mut().mark_saved();
    write(&mut ime, "kaku", &[]);
    assert!(!ime.personal().is_changed());
}

#[test]
fn canceled_choices_are_not_learned() {
    let mut ime = ime();
    "kaku".chars().for_each(|c| drop(ime.handle(Action::Input(c))));
    for action in [Action::Convert, Action::Convert, Action::Cancel, Action::Commit] {
        ime.handle(action);
    }
    assert_eq!(ime.personal().learned(), "");
}

#[test]
fn katakana_words_missing_from_the_dictionary_are_learned() {
    let mut ime = ime();
    assert_eq!(write(&mut ime, "pikoserupuwo", &[Action::Kana]), "ピコセルプを");
    assert_eq!(write(&mut ime, "pikoserupudekaku", &[]), "ピコセルプで書く");
}

#[test]
fn user_words_are_converted_with_any_method() {
    for converter in [
        Box::new(LatticeConverter::new(MockDictionary)) as Box<dyn Converter>,
        Box::new(LongestMatchConverter::new(MockDictionary, 4)),
    ] {
        let mut ime = Ime::new(converter);
        let words = "\u{feff}# 登場人物\nアカツキ\t暁美\t人名\t主人公\r\nこわれた行\n\t\n";
        assert!(words.lines().all(|line| ime.personal_mut().load_word(line)));
        assert_eq!(write(&mut ime, "akatsukihakakimasu", &[]), "暁美は書きます");
        assert_eq!(ime.personal().learned(), "");
    }
}

#[test]
fn learned_words_survive_saving_and_loading() {
    let mut before = ime();
    write(&mut before, "kaku", &[Action::Convert]);
    write(&mut before, "henkan", &[Action::Convert]);
    let saved = before.personal().learned().to_string();
    let mut after = ime();
    // 手で書き換えたり、途中で切れたりしていてもよい
    for line in (saved.clone() + "\nかな\n\t\t\n").lines() {
        after.personal_mut().load_learned(line);
    }
    assert_eq!(after.personal().learned(), saved);
    assert_eq!(write(&mut after, "kaku", &[]), "描く");
    let mut odd = ime();
    odd.personal_mut().load_learned("かく\t描く\t99999");
    odd.personal_mut().load_learned("きょう\t京\t-1");
    assert_eq!(odd.personal().learned(), "かく\t描く\t1\nきょう\t京\t1\n");
}

#[test]
fn sizes_are_limited_and_the_oldest_learned_word_goes_first() {
    let mut ime = ime();
    let line = |i: usize| {
        format!("よみ{}\t表記{i}\n", "あいうえお".repeat(i / 100 + 1) + &"か".repeat(i % 100))
    };
    let all: String = (0..400).map(line).collect();
    all.lines().for_each(|line| ime.personal_mut().load_learned(line));
    let learned = ime.personal().learned();
    assert!(learned.len() <= LEARNED_LIMIT);
    assert!(!learned.contains("表記0\t") && learned.contains("表記399\t"));

    let skipped = all.lines().filter(|line| !ime.personal_mut().load_word(line)).count();
    assert!(skipped > 0 && skipped < 400);
    assert!(!ime.personal_mut().add_word(&"あ".repeat(WORDS_LIMIT), "亜"));
}

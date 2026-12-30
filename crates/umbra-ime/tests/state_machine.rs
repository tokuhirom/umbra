use umbra_ime::mock::MockDictionary;
use umbra_ime::{Action, Ime, LatticeConverter, MAX_CONVERT_CHARS, Mode, State};

type TestIme = Ime<LatticeConverter<MockDictionary>>;

fn typed(romaji: &str) -> TestIme {
    let mut ime = Ime::new(LatticeConverter::new(MockDictionary));
    for c in romaji.chars() {
        assert!(ime.handle(Action::Input(c)).consumed);
    }
    ime
}

fn converted(romaji: &str) -> TestIme {
    let mut ime = typed(romaji);
    ime.handle(Action::Convert);
    assert_eq!(ime.state(), State::Converting);
    ime
}

fn surfaces(ime: &TestIme) -> Vec<&str> {
    ime.segments().iter().map(|s| s.surface()).collect()
}

#[test]
fn converts_and_commits_multiple_segments() {
    let mut ime = converted("watashinonamaehanakanodesu");
    assert_eq!(surfaces(&ime), ["私の", "名前は", "中野です"]);
    let r = ime.handle(Action::Commit);
    assert_eq!(r.commit.as_deref(), Some("私の名前は中野です"));
    assert_eq!(ime.state(), State::Idle);
}

#[test]
fn idle_passes_editing_keys_through() {
    let mut ime = typed("");
    for a in [
        Action::Convert,
        Action::Commit,
        Action::Cancel,
        Action::Backspace,
        Action::FocusPrev,
        Action::Input('#'),
        Action::Input('-'),
    ] {
        assert!(!ime.handle(a).consumed, "{a:?}");
        assert_eq!(ime.state(), State::Idle);
    }
}

#[test]
fn candidates_cycle_on_focused_segment_only() {
    let mut ime = converted("amehenkan");
    assert_eq!(surfaces(&ime), ["雨", "変換"]);
    ime.handle(Action::FocusNext);
    ime.handle(Action::FocusNext); // 右端で止まる
    assert_eq!(ime.focus(), 1);
    ime.handle(Action::Convert);
    assert_eq!(surfaces(&ime), ["雨", "返還"]);
    assert_eq!(ime.segments()[1].candidates, ["変換", "返還", "へんかん", "ヘンカン"]);
    ime.handle(Action::PrevCandidate);
    ime.handle(Action::PrevCandidate); // 先頭から末尾へ回る
    assert_eq!(surfaces(&ime), ["雨", "ヘンカン"]);
}

#[test]
fn resizing_reconverts_following_segments() {
    let mut ime = converted("kokodehakimonowonugu");
    assert_eq!(surfaces(&ime), ["ここで", "履物を", "脱ぐ"]);
    ime.handle(Action::ExtendSegment);
    assert_eq!(surfaces(&ime), ["ここでは", "着物を", "脱ぐ"]);
    ime.handle(Action::ShrinkSegment);
    assert_eq!(surfaces(&ime), ["ここで", "履物を", "脱ぐ"]);
}

#[test]
fn resizing_keeps_earlier_choices_and_stops_at_limits() {
    let mut ime = converted("amehenkan");
    ime.handle(Action::Convert);
    ime.handle(Action::FocusNext);
    for _ in 0..10 {
        ime.handle(Action::ShrinkSegment);
    }
    assert_eq!(ime.segments()[0].surface(), "飴");
    assert_eq!(ime.segments()[1].reading, "へ");
    for _ in 0..10 {
        ime.handle(Action::ExtendSegment);
    }
    assert_eq!(surfaces(&ime), ["飴", "変換"]);
}

#[test]
fn cancel_steps_back_one_state_at_a_time() {
    let mut ime = converted("ame");
    assert!(ime.handle(Action::Cancel).consumed);
    assert_eq!((ime.state(), ime.preedit().as_str()), (State::Preedit, "あめ"));
    assert!(ime.handle(Action::Cancel).consumed);
    assert_eq!((ime.state(), ime.preedit().as_str()), (State::Idle, ""));
    assert!(!ime.handle(Action::Cancel).consumed);
}

#[test]
fn typing_while_converting_commits_and_continues() {
    let mut ime = converted("ame");
    let r = ime.handle(Action::Input('g'));
    assert_eq!(r.commit.as_deref(), Some("雨"));
    assert_eq!((ime.state(), ime.preedit().as_str()), (State::Preedit, "g"));
}

#[test]
fn backspace_removes_romaji_then_kana() {
    let mut ime = typed("amek");
    ime.handle(Action::Backspace);
    assert_eq!(ime.preedit(), "あめ");
    ime.handle(Action::Backspace);
    ime.handle(Action::Backspace);
    assert_eq!(ime.state(), State::Idle);
}

#[test]
fn toggling_mode_commits_reading_and_enters_direct_input() {
    let mut ime = typed("hon");
    assert_eq!(ime.handle(Action::ToggleMode).commit.as_deref(), Some("ほん"));
    assert_eq!(ime.mode(), Mode::Direct);
    assert!(!ime.handle(Action::Input('a')).consumed);
}

#[test]
fn unknown_words_stay_in_one_segment() {
    let ime = converted("pikoserupu");
    assert_eq!(surfaces(&ime), ["ぴこせるぷ"]);
    assert_eq!(ime.segments()[0].candidates, ["ぴこせるぷ", "ピコセルプ"]);
}

#[test]
fn katakana_key_converts_the_whole_reading() {
    let mut ime = typed("pasokon");
    let mut forms = Vec::new();
    for _ in 0..3 {
        ime.handle(Action::Kana);
        forms.push(surfaces(&ime).concat());
    }
    assert_eq!(forms, ["パソコン", "ぱそこん", "パソコン"]);
    ime.handle(Action::Cancel);
    assert_eq!((ime.state(), ime.preedit().as_str()), (State::Preedit, "ぱそこん"));
}

#[test]
fn katakana_key_keeps_particles_in_a_segment() {
    let mut ime = converted("watashinonamae");
    let mut forms = Vec::new();
    for _ in 0..4 {
        ime.handle(Action::Kana);
        forms.push(surfaces(&ime).join(" "));
    }
    assert_eq!(forms, ["ワタシの 名前", "ワタシノ 名前", "わたしの 名前", "ワタシの 名前"]);
}

#[test]
fn katakana_key_never_loses_a_long_reading() {
    let mut ime = typed(&"kyouha".repeat(15));
    ime.handle(Action::Kana);
    let expected = "キョウハ".repeat(MAX_CONVERT_CHARS / 4);
    assert_eq!(ime.handle(Action::Commit).commit, Some(expected));
    assert_eq!(ime.preedit(), "きょうは".repeat(15 - MAX_CONVERT_CHARS / 4));
}

/// 「きょうは」15 回、60 文字。
fn converted_long() -> TestIme {
    let ime = converted(&"kyouha".repeat(15));
    let converted: String = ime.segments().iter().map(|s| s.reading.as_str()).collect();
    assert!(converted.chars().count() <= MAX_CONVERT_CHARS);
    assert!(!ime.rest().is_empty());
    assert_eq!(converted + ime.rest(), "きょうは".repeat(15));
    ime
}

#[test]
fn long_reading_is_converted_in_parts() {
    let mut ime = converted_long();
    let mut text = ime.handle(Action::Commit).commit.unwrap();
    assert_eq!(ime.state(), State::Preedit);
    ime.handle(Action::Convert);
    assert_eq!(ime.rest(), "");
    text += &ime.handle(Action::Commit).commit.unwrap();
    assert_eq!(text, "今日は".repeat(15));
    assert_eq!(ime.state(), State::Idle);
}

#[test]
fn long_reading_is_never_lost() {
    let mut ime = converted_long();
    ime.handle(Action::ExtendSegment);
    ime.handle(Action::Cancel);
    assert_eq!(ime.preedit(), "きょうは".repeat(15));

    // 変換中に続きを打つと、残った読みの後ろに付く
    for (key, kana) in [('a', "あ"), ('#', "#")] {
        let mut ime = converted_long();
        let rest = ime.rest().to_string();
        assert!(ime.handle(Action::Input(key)).commit.is_some());
        assert_eq!(ime.preedit(), rest + kana);
    }

    let mut ime = converted_long();
    let expected = surfaces(&ime).concat() + ime.rest();
    assert_eq!(ime.handle(Action::ToggleMode).commit, Some(expected));
    assert_eq!(ime.state(), State::Idle);
}

#[test]
fn switching_the_converter_keeps_the_limit() {
    let mut ime = converted_long();
    let rest = ime.rest().to_string();
    ime.set_converter(LatticeConverter::new(MockDictionary));
    assert_eq!(ime.rest(), rest);
}

use std::time::Duration;

use umbra_ime::Converter;
use umbra_sim::{Method, Options};

#[test]
fn parses_methods() {
    for (text, method) in [
        ("lattice", Some(Method::Lattice(0))),
        ("open300", Some(Method::Lattice(300))),
        ("longest4", Some(Method::Longest(4))),
        ("longest0", None),
        ("open", None),
        ("fewest", None),
    ] {
        assert_eq!(Method::parse(text), method, "{text}");
    }
}

#[test]
fn every_method_runs_with_the_mock_dictionary() {
    for method in [Method::Lattice(0), Method::Lattice(1), Method::Longest(4)] {
        let (converter, reads) = Options { method, ..Options::default() }.converter().unwrap();
        let segments = converter.convert("わたしのなまえ");
        assert_eq!(segments.iter().map(|s| s.surface()).collect::<String>(), "私の名前");
        assert_eq!(reads.get(), 0);
    }
}

#[test]
fn rejects_unusable_dictionaries() {
    let error = |options: Options| options.converter().err().unwrap();
    let sd_delay = Some(Duration::ZERO);
    assert!(error(Options { sd_delay, ..Options::default() }).contains("--dict"));
    // 辞書ではないファイル
    let dict = Some(env!("CARGO_MANIFEST_PATH").into());
    assert!(error(Options { dict: dict.clone(), ..Options::default() }).contains("形式"));
    assert!(error(Options { dict, sd_delay, ..Options::default() }).contains("形式"));
}

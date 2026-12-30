use std::time::Duration;

use umbra_ime::{Converter, Personal};
use umbra_sim::{Converters, Method, Options};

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

fn convert(converters: &Converters, reading: &str) -> String {
    converters.build().convert(reading, &Personal::default()).iter().map(|s| s.surface()).collect()
}

#[test]
fn switches_between_methods() {
    let methods = vec![Method::Lattice(0), Method::Lattice(1), Method::Longest(4)];
    let mut converters = Options { methods, ..Options::default() }.load().unwrap();
    for label in ["lattice", "open1", "longest4", "lattice"] {
        assert_eq!(converters.label(), format!("{label} / モック"));
        assert_eq!(convert(&converters, "わたしのなまえ"), "私の名前");
        converters.next_method();
    }
    assert_eq!(converters.take_reads(), 0);
}

#[test]
fn rejects_unusable_dictionaries() {
    let error = |options: Options| options.load().err().unwrap();
    let sd_delay = Some(Duration::ZERO);
    assert!(error(Options { sd_delay, ..Options::default() }).contains("--dict"));
    // 辞書ではないファイル
    let dicts = vec![env!("CARGO_MANIFEST_PATH").into()];
    assert!(error(Options { dicts: dicts.clone(), ..Options::default() }).contains("形式"));
    assert!(error(Options { dicts, sd_delay, ..Options::default() }).contains("形式"));
}

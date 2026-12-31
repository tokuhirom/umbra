use umbra_ime::{Converter, Personal};
use umbra_sim::{Converters, Method, Options, Pace, Work};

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
    let work = converters.meter().take();
    assert!(work.instructions > 0);
    assert_eq!((work.sd_reads, converters.meter().take()), (0, Work::default()));
}

#[test]
fn rejects_unusable_dictionaries() {
    let error = |options: Options| options.load().err().unwrap();
    assert!(error(Options { on_card: true, ..Options::default() }).contains("--dict"));
    // 辞書ではないファイル
    let dicts = vec![env!("CARGO_MANIFEST_PATH").into()];
    assert!(error(Options { dicts: dicts.clone(), ..Options::default() }).contains("形式"));
    assert!(error(Options { dicts, on_card: true, ..Options::default() }).contains("形式"));
}

#[test]
fn estimates_the_time_on_the_device() {
    for text in ["", "fast", "typical,sd=", "slow,sd=-1", "slow,sd=NaN"] {
        assert_eq!(Pace::parse(text), None, "{text}");
    }
    let work = Work { keys: 2, instructions: 1_000_000, sd_reads: 10, ..Work::default() };
    let ms = |text: &str| Pace::parse(text).unwrap().time(&work).total().as_secs_f64() * 1000.0;
    assert!((ms("typical") - (15.0 + 2.0 * 1.3 + 12.5 + 5.4)).abs() < 0.01);
    assert!((ms("typical") - ms("typical,sd=0") - 5.4).abs() < 0.01);
    assert!(ms("slow") > ms("typical"));
}

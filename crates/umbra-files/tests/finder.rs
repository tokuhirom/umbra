use umbra_files::{Finder, MemoryStorage};

fn storage(files: &[(&str, &str)]) -> MemoryStorage {
    let mut storage = MemoryStorage::default();
    for (path, text) in files {
        storage.put(path, *text);
    }
    storage
}

fn search(storage: &mut MemoryStorage, query: &str) -> Vec<(String, String)> {
    let mut finder = Finder::new(query);
    for _ in 0..100_000 {
        if finder.is_done() {
            return finder.hits().iter().map(|h| (h.path.clone(), h.snippet.clone())).collect();
        }
        finder.step(storage);
    }
    panic!("the search never ends");
}

fn paths(storage: &mut MemoryStorage, query: &str) -> Vec<String> {
    search(storage, query).into_iter().map(|hit| hit.0).collect()
}

#[test]
fn visits_every_folder_once() {
    let mut s = storage(&[
        ("b.md", "猫"),
        ("a.txt", "猫"),
        ("c.md", "犬"),
        ("絵.png", "猫"),
        (".trash/x.md", "猫"),
        (".umbra/words.tsv", "猫"),
        ("い/ろ/は.md", "猫"),
        ("い/z.md", "猫"),
        ("い/に/ほ.md", "猫"),
        ("空/絵.png", ""),
        ("あ/x.md", "猫"),
    ]);
    let expected = ["a.txt", "b.md", "あ/x.md", "い/z.md", "い/に/ほ.md", "い/ろ/は.md"];
    assert_eq!(paths(&mut s, "猫"), expected);
    assert_eq!(paths(&mut s, "鳥"), Vec::<String>::new());
}

/// 覚えておける数より多くても、順番を変えずに全部調べる。
#[test]
fn searches_folders_larger_than_its_memory() {
    let mut s = MemoryStorage::default();
    for i in 0..2000 {
        s.put(&format!("ながいなまえのファイル{i:04}.md"), if i % 50 == 49 { "猫" } else { "犬" });
    }
    let found = paths(&mut s, "猫");
    let expected: Vec<_> =
        (0..40).map(|i| format!("ながいなまえのファイル{:04}.md", i * 50 + 49)).collect();
    assert_eq!(found, expected);
    assert_eq!(paths(&mut s, "犬").len(), 100);
}

/// 読む区切りのどこにあっても見つけ、行の中の前後を見せる。
#[test]
fn finds_words_across_reads() {
    for before in 4080..4100 {
        let text = "a".repeat(before) + "Nekoと子猫" + &"b".repeat(5000);
        let mut s = storage(&[("a.md", &text)]);
        let [(_, snippet)] = &search(&mut s, "nEKOと子")[..] else { panic!("{before}") };
        assert!(snippet.starts_with(&("a".repeat(30) + "Nekoと子猫bb")), "{snippet}");
    }
}

#[test]
fn snippets_stay_in_the_line() {
    let long = "あ".repeat(100);
    let text = format!("前の行\r\nここに\t雨が降る。\r\n次の行\n{long}雪{long}");
    let mut s = storage(&[("a.md", &text)]);
    assert_eq!(search(&mut s, "雨")[0].1, "ここに 雨が降る。");
    let snippet = search(&mut s, "雪").remove(0).1;
    assert!(snippet.starts_with(&("あ".repeat(10) + "雪あ")), "{snippet}");
    assert!(!snippet.contains('\u{fffd}'));
}

#[test]
fn goes_on_after_a_file_it_cannot_read() {
    let mut s = storage(&[("a.md", "猫"), ("b.md", "猫")]);
    s.broken_reads = 1..2;
    assert_eq!(paths(&mut s, "猫"), ["b.md"]);
}

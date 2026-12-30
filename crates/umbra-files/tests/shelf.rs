use umbra_ed::GapBuffer;
use umbra_files::{CreateError, MAX_LEN, MemoryStorage, NameError, OpenError, Picked, Shelf};
use umbra_hal::{Key, KeyEvent};

fn shelf(files: &[(&str, &str)]) -> Shelf<MemoryStorage> {
    let mut storage = MemoryStorage::default();
    for (path, text) in files {
        storage.put(path, *text);
    }
    Shelf::new(storage)
}

fn text(shelf: &mut Shelf<MemoryStorage>, path: &str) -> String {
    String::from_utf8(shelf.storage().get(path).unwrap().to_vec()).unwrap()
}

#[test]
fn saves_to_the_open_file() {
    let mut s = shelf(&[("日記/今日.md", "雨")]);
    let document = s.open("日記/今日.md").unwrap();
    assert_eq!(document.text, "雨");
    s.save(&GapBuffer::new("晴れ")).unwrap();
    s.save(&GapBuffer::new("曇り")).unwrap();
    assert_eq!(text(&mut s, "日記/今日.md"), "曇り");
    assert_eq!(s.storage().paths().count(), 1);
}

#[test]
fn keeps_both_texts_when_the_file_changed_elsewhere() {
    let mut s = shelf(&[("memo.md", "元"), ("memo 2.md", "無関係")]);
    s.open("memo.md").unwrap();
    s.storage().put("memo.md", "PC で編集");
    s.save(&GapBuffer::new("端末で編集")).unwrap();
    assert_eq!(s.path(), "memo 3.md");
    s.save(&GapBuffer::new("続き")).unwrap();
    assert_eq!(text(&mut s, "memo.md"), "PC で編集");
    assert_eq!(text(&mut s, "memo 2.md"), "無関係");
    assert_eq!(text(&mut s, "memo 3.md"), "続き");

    // 消されただけなら、同じ名前で書き直す
    s.storage().remove("memo 3.md");
    s.save(&GapBuffer::new("続き")).unwrap();
    assert_eq!(s.path(), "memo 3.md");
}

#[test]
fn a_file_created_elsewhere_is_not_overwritten() {
    let mut s = shelf(&[]);
    s.open_new("memo.md");
    s.storage().put("memo.md", "先客");
    s.save(&GapBuffer::new("こちら")).unwrap();
    assert_eq!(s.path(), "memo 2.md");
    assert_eq!(text(&mut s, "memo.md"), "先客");
}

#[test]
fn names_an_untitled_text_only_once() {
    let mut s = shelf(&[("無題.md", "前")]);
    s.storage().broken = true;
    assert!(s.save(&GapBuffer::new("文章")).is_err());
    assert_eq!(s.path(), "");
    s.storage().broken = false;
    s.save(&GapBuffer::new("文章")).unwrap();
    s.save(&GapBuffer::new("文章。")).unwrap();
    assert_eq!(s.path(), "無題 2.md");
    assert_eq!(s.storage().paths().collect::<Vec<_>>(), ["無題 2.md", "無題.md"]);
}

#[test]
fn refuses_files_it_could_damage() {
    let mut s = shelf(&[("ok.md", "本文")]);
    s.storage().put("sjis.txt", vec![0x82, 0xa0]);
    s.storage().put("big.md", vec![b'a'; MAX_LEN + 1]);
    s.open("ok.md").unwrap();
    assert_eq!(s.open("sjis.txt").err(), Some(OpenError::NotText));
    assert_eq!(s.open("big.md").err(), Some(OpenError::TooLarge));
    assert_eq!(s.open("none.md").err(), Some(OpenError::Missing));
    assert_eq!(s.path(), "ok.md");
}

#[test]
fn checks_new_names() {
    let mut s = shelf(&[("a.md", "")]);
    assert_eq!(s.create("", "a"), Err(CreateError::Exists));
    assert_eq!(s.create("", "a/b"), Err(CreateError::Name(NameError::Forbidden('/'))));
    assert_eq!(s.create("", ".x"), Err(CreateError::Name(NameError::LeadingDot)));
    assert_eq!(s.create("", &"あ".repeat(61)), Err(CreateError::Name(NameError::TooLong)));
    assert_eq!(s.create("日記", " 第1.5章 ").unwrap(), "日記/第1.5章.md");
    assert_eq!(s.create("", "b.TXT").unwrap(), "b.TXT");
    assert_eq!(s.create("", "").unwrap(), "無題.md");
    assert_eq!(s.create("", " ").unwrap(), "無題 2.md");
}

#[test]
fn resumes_the_last_file_at_the_cursor() {
    let mut s = shelf(&[("a.md", "あいう"), ("b.md", "かきく")]);
    assert!(s.resume().is_none());
    s.open("a.md").unwrap();
    s.remember(3);
    s.open("b.md").unwrap();
    s.remember(6);
    assert_eq!(s.open("a.md").unwrap().cursor, 3);

    let mut next = Shelf::new(s.storage().clone());
    let document = next.resume().unwrap();
    assert_eq!((document.path.as_str(), document.cursor), ("b.md", 6));

    // 記録が壊れていても、文章は開ける
    next.storage().put(".umbra/recent", vec![0xff]);
    let mut broken = Shelf::new(next.storage().clone());
    assert!(broken.resume().is_none());
    assert!(broken.open("b.md").is_ok());
}

#[test]
fn lists_folders_first_and_hides_the_rest() {
    let mut s = shelf(&[
        ("b.md", ""),
        ("a.TXT", ""),
        ("写真.png", ""),
        (".obsidian/app.json", ""),
        (".隠し.md", ""),
        ("日記/夏/海.md", ""),
        ("日記/冬.md", ""),
        ("日記帳.md", ""),
    ]);
    let names = |p: &umbra_files::Picker| {
        p.entries().iter().map(|e| (e.name.clone(), e.folder)).collect::<Vec<_>>()
    };
    s.open("b.md").unwrap();
    let mut picker = s.list("", "b.md").unwrap();
    let expected = [("日記", true), ("a.TXT", false), ("b.md", false), ("日記帳.md", false)];
    assert_eq!(names(&picker), expected.map(|(n, f)| (n.to_string(), f)));
    assert_eq!(picker.selected().unwrap().name, "b.md");

    let press = |p: &mut umbra_files::Picker, key| p.handle(KeyEvent { key, shift: false });
    assert_eq!(press(&mut picker, Key::Up), None);
    assert_eq!(press(&mut picker, Key::Enter), Some(Picked::File("a.TXT".into())));
    press(&mut picker, Key::Up);
    press(&mut picker, Key::Up);
    assert_eq!(press(&mut picker, Key::Right), Some(Picked::Folder("日記".into())));
    assert_eq!(press(&mut picker, Key::Left), None);

    let mut picker = s.list("日記", "").unwrap();
    assert_eq!(names(&picker), [("夏".into(), true), ("冬.md".into(), false)]);
    assert_eq!(press(&mut picker, Key::Left), Some(Picked::Folder("".into())));
    // 上に戻ると、出てきたフォルダを選んでいる
    assert_eq!(s.list("", "日記").unwrap().selected().unwrap().name, "日記");
    assert!(s.list("空", "").unwrap().selected().is_none());
}

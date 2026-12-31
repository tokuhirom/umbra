use umbra_ed::{Editor, GapBuffer};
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
    let mut ed = Editor::new("");
    s.open("日記/今日.md", &mut ed).unwrap();
    assert_eq!(ed.text(), "雨");
    s.save(&GapBuffer::new("晴れ")).unwrap();
    s.save(&GapBuffer::new("曇り")).unwrap();
    assert_eq!(text(&mut s, "日記/今日.md"), "曇り");
    assert_eq!(s.storage().paths().count(), 1);
}

#[test]
fn keeps_both_texts_when_the_file_changed_elsewhere() {
    let mut s = shelf(&[("memo.md", "元"), ("memo 2.md", "無関係")]);
    s.open("memo.md", &mut Editor::new("")).unwrap();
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
    s.storage().put("cut.md", "あ".as_bytes()[..2].to_vec());
    let mut ed = Editor::new("");
    s.open("ok.md", &mut ed).unwrap();
    ed.right();
    for (path, error) in [
        ("sjis.txt", OpenError::NotText),
        ("cut.md", OpenError::NotText),
        ("big.md", OpenError::TooLarge(MAX_LEN as u64 + 1)),
        ("none.md", OpenError::Missing),
    ] {
        assert_eq!(s.open(path, &mut ed), Err(error));
        // 手放す前に気付くので、カーソルもそのまま
        assert_eq!((s.path(), ed.text().as_str(), ed.cursor()), ("ok.md", "本文", 3));
    }
    // 確かめるときの読み方の区切りに文字がまたがっても開ける
    let long = "a".to_string() + &"あ".repeat(1000);
    s.storage().put("long.md", long.as_str());
    s.open("long.md", &mut ed).unwrap();
    assert_eq!(ed.text(), long);
}

/// 切り替えの間に何回目の読み出しが失敗しても、文章は画面かファイルに残り、画面と違う名前には保存しない。
#[test]
fn survives_any_failed_read_while_switching() {
    let mut lost = 0;
    let mut returned = 0;
    for first in 1..=8 {
        for count in 1..=8 {
            let mut s = shelf(&[("a.md", ""), ("b.md", "いろは")]);
            let mut ed = Editor::new("");
            s.open("a.md", &mut ed).unwrap();
            ed.insert("書いた文章");
            s.save(ed.buffer()).unwrap();
            ed.mark_saved();
            let start = s.storage().reads + first;
            s.storage().broken_reads = start..start + count;
            let result = s.open("b.md", &mut ed);
            let expected = match (&result, s.path()) {
                (Ok(()), "b.md") => "いろは",
                (Err(OpenError::Lost), "") => {
                    lost += 1;
                    ""
                }
                (Err(_), "a.md") => {
                    returned += 1;
                    "書いた文章"
                }
                other => panic!("{first} {count} {other:?}"),
            };
            assert_eq!(ed.text(), expected);
            assert_eq!(text(&mut s, "a.md"), "書いた文章");
            assert_eq!(text(&mut s, "b.md"), "いろは");
        }
    }
    assert!(lost > 0 && returned > 0);
}

#[test]
fn does_not_let_go_of_a_text_that_is_not_in_the_file() {
    let mut s = shelf(&[("a.md", "あ"), ("b.md", "い")]);
    let mut ed = Editor::new("");
    s.open("a.md", &mut ed).unwrap();
    // 大きさも日時も変わらずに、中身だけ壊れた
    s.storage().corrupt("a.md");
    assert_eq!(s.open("b.md", &mut ed), Err(OpenError::NotKept));
    assert_eq!((s.path(), ed.text().as_str()), ("a.md", "あ"));

    // 消えていたら書き直してから切り替える
    s.storage().remove("a.md");
    s.open("b.md", &mut ed).unwrap();
    assert_eq!(text(&mut s, "a.md"), "あ");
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
fn renames_the_open_file_and_keeps_saving_to_it() {
    let mut shelf = shelf(&[("日記/a.txt", "あ"), ("日記/b.md", "い")]);
    let mut editor = Editor::new("");
    shelf.open("日記/a.txt", &mut editor).unwrap();
    assert_eq!(shelf.rename("日記/a.txt", "夏").as_deref(), Ok("日記/夏.txt"));
    assert_eq!(shelf.path(), "日記/夏.txt");
    editor.insert("海");
    shelf.save(editor.buffer()).unwrap();
    assert_eq!(text(&mut shelf, "日記/夏.txt"), "海あ");
    assert_eq!(shelf.rename("日記/夏.txt", "").as_deref(), Ok("日記/夏.txt"));
    assert_eq!(shelf.rename("日記/夏.txt", "秋.md").as_deref(), Ok("日記/秋.md"));

    for name in ["b", "秋.MD"] {
        assert_eq!(shelf.rename("日記/秋.md", name), Err(CreateError::Exists), "{name}");
    }
    assert!(matches!(shelf.rename("日記/秋.md", "x/y"), Err(CreateError::Name(_))));
    shelf.storage().broken = true;
    assert!(matches!(shelf.rename("日記/秋.md", "c"), Err(CreateError::Storage(_))));
    assert_eq!(shelf.path(), "日記/秋.md");
}

#[test]
fn trashed_files_are_kept_apart() {
    let mut shelf = shelf(&[("日記/a.md", "一")]);
    let mut editor = Editor::new("");
    shelf.open("日記/a.md", &mut editor).unwrap();
    shelf.trash("日記/a.md").unwrap();
    assert_eq!(shelf.path(), "");
    shelf.storage().put("日記/a.md", "二");
    shelf.trash("日記/a.md").unwrap();
    assert_eq!(text(&mut shelf, ".trash/日記/a.md"), "一");
    assert_eq!(text(&mut shelf, ".trash/日記/a 2.md"), "二");
    assert!(shelf.trash("日記/a.md").is_err());
}

#[test]
fn resumes_the_last_file_at_the_cursor() {
    let mut s = shelf(&[("a.md", "あいう"), ("b.md", "かきく")]);
    let mut ed = Editor::new("");
    assert!(!s.resume(&mut ed));
    s.open("a.md", &mut ed).unwrap();
    s.remember(3);
    s.open("b.md", &mut ed).unwrap();
    s.remember(6);
    s.open("a.md", &mut ed).unwrap();
    assert_eq!(ed.cursor(), 3);

    let mut next = Shelf::new(s.storage().clone());
    assert!(next.resume(&mut ed));
    assert_eq!((next.path(), ed.text().as_str(), ed.cursor()), ("b.md", "かきく", 6));

    // 記録が壊れていても、文章は開ける
    next.storage().put(".umbra/recent", vec![0xff]);
    let mut broken = Shelf::new(next.storage().clone());
    let mut ed = Editor::new("");
    assert!(!broken.resume(&mut ed));
    assert!(broken.open("b.md", &mut ed).is_ok());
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
    s.open("b.md", &mut Editor::new("")).unwrap();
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

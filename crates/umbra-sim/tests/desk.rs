//! 切り替えや終了で文章を失わないこと。

use umbra_files::MemoryStorage;
use umbra_ime::LatticeConverter;
use umbra_ime::mock::MockDictionary;
use umbra_sim::{AUTOSAVE_AFTER, Desk, parse_script};

type TestDesk = Desk<LatticeConverter<MockDictionary>, MemoryStorage>;

fn desk(files: &[(&str, &str)]) -> TestDesk {
    let mut storage = MemoryStorage::default();
    for (path, text) in files {
        storage.put(path, *text);
    }
    Desk::resume(storage, LatticeConverter::new(MockDictionary))
}

/// キー列を流し、最後のキーで終了したかを返す。
fn press(desk: &mut TestDesk, script: &str) -> bool {
    desk.app.refresh();
    let mut quit = false;
    for event in parse_script(script).unwrap() {
        assert!(!quit);
        quit = desk.handle(event);
        desk.app.refresh();
    }
    quit
}

fn saved(desk: &mut TestDesk, path: &str) -> Option<String> {
    desk.storage().get(path).map(|b| String::from_utf8(b.to_vec()).unwrap())
}

fn rows(desk: &TestDesk) -> [String; 4] {
    let s = desk.app.screen();
    [s.status.row(0), s.editor.row(0), s.dock.row(0), s.dock.row(1)].map(|row| {
        let text: String = row.iter().map(|c| c.ch).filter(|&c| c != '\0').collect();
        text.trim_end().into()
    })
}

#[test]
fn switching_saves_and_returns_to_the_same_place() {
    let mut d = desk(&[("a.md", "あ"), ("b.md", "い")]);
    press(&mut d, "ame<space><enter>kaku<enter><left>");
    // 名前のない文章も、切り替えるときに残る
    press(&mut d, "<esc>o<enter>");
    assert_eq!(saved(&mut d, "無題.md").as_deref(), Some("雨かく"));
    assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("a.md", "あ"));
    press(&mut d, "- <esc>o<down><enter>");
    assert_eq!(saved(&mut d, "a.md").as_deref(), Some("- あ"));
    assert_eq!(d.app.path(), "b.md");
    press(&mut d, "<esc>o<down><enter>");
    assert_eq!((d.app.path(), d.app.editor().cursor()), ("無題.md", 6));

    // 次に起動したときも続きから
    assert!(press(&mut d, "<left><esc>q"));
    let d = Desk::resume(d.storage().clone(), LatticeConverter::new(MockDictionary));
    assert_eq!((d.app.path(), d.app.editor().cursor()), ("無題.md", 3));
}

#[test]
fn unsaved_text_stays_open_while_saving_fails() {
    let mut d = desk(&[("a.md", "あ")]);
    press(&mut d, "- ");
    d.storage().broken = true;
    for script in ["<esc>o<enter>", "<esc>", "<esc>nneko<enter><enter>", "<esc>", "<esc>s"] {
        press(&mut d, script);
        assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("", "- "), "{script}");
    }
    assert!(!press(&mut d, "<esc>q"));
    assert!(rows(&d)[2].starts_with("保存できません"));
    press(&mut d, "<esc>");
    assert!(d.app.editor().is_modified());

    d.storage().broken = false;
    assert!(press(&mut d, "<esc>q"));
    assert_eq!(saved(&mut d, "無題.md").as_deref(), Some("- "));
}

#[test]
fn creates_a_file_with_a_converted_name() {
    let mut d = desk(&[]);
    press(&mut d, "- <esc>nnihongo<space><enter>");
    assert!(rows(&d)[0].starts_with("新規: 日本語"));
    press(&mut d, "<enter>");
    assert_eq!(d.app.path(), "日本語.md");
    assert_eq!(d.app.editor().text(), "");
    assert_eq!(saved(&mut d, "無題.md").as_deref(), Some("- "));

    // 同じ名前なら、打ち直せるように入力欄を残す
    press(&mut d, "<esc>nnihongo<space><enter><enter>");
    let [status, _, dock, _] = rows(&d);
    assert!(status.starts_with("新規: 日本語"));
    assert_eq!(dock, "同じ名前のファイルがあります");
    press(&mut d, "2<enter>");
    assert_eq!(d.app.path(), "日本語2.md");
}

#[test]
fn autosaves_a_while_after_the_first_change() {
    let mut d = desk(&[]);
    let start = AUTOSAVE_AFTER;
    assert!(!d.tick(start));
    press(&mut d, "- ");
    assert!(!d.tick(start));
    press(&mut d, "- ");
    // 打ち続けていても、最初の変更から数える
    assert!(d.tick(start + AUTOSAVE_AFTER));
    assert_eq!(saved(&mut d, "無題.md").as_deref(), Some("- - "));
    assert!(!d.tick(start + AUTOSAVE_AFTER * 3));
}

#[test]
fn tells_when_the_text_moved_to_another_name() {
    let mut d = desk(&[("a.md", "あ")]);
    press(&mut d, "<esc>o<enter>- ");
    d.storage().put("a.md", "PC で編集");
    press(&mut d, "<esc>s");
    let [status, _, dock, _] = rows(&d);
    assert!(status.starts_with("a 2.md "));
    assert_eq!(dock, "ほかで変更あり。別の名前で保存しました");
    assert_eq!(saved(&mut d, "a.md").as_deref(), Some("PC で編集"));
    assert_eq!(saved(&mut d, "a 2.md").as_deref(), Some("- あ"));
}

#[test]
fn shows_the_list_in_place_of_the_text() {
    let mut d = desk(&[("日記/夏.md", "海"), ("a.md", "")]);
    press(&mut d, "<esc>o<enter>");
    let [status, first, help, count] = rows(&d);
    assert!(status.starts_with("ファイル: 日記"));
    assert_eq!(first, "夏.md");
    assert_eq!(help, "↑↓:選ぶ Enter:開く n:新規 Esc:戻る");
    assert_eq!(count, "1/1 ←:上のフォルダ");
    press(&mut d, "<enter>");
    assert!(rows(&d)[0].starts_with("夏.md "));
    assert_eq!(rows(&d)[1], "海");
    // 新規は、開いているファイルと同じフォルダに作る
    press(&mut d, "<esc>n<enter>");
    assert_eq!(d.app.path(), "日記/無題.md");
    press(&mut d, "<esc>o<esc>- ");
    assert_eq!(d.app.editor().text(), "- ");
}

#[test]
fn stops_at_the_length_it_can_reopen() {
    let long = "a".repeat(umbra_files::MAX_LEN);
    let mut d = desk(&[("a.md", &long)]);
    press(&mut d, "<esc>o<enter>-");
    assert_eq!(d.app.editor().text(), long);
    press(&mut d, "<del>-");
    assert_eq!(d.app.editor().buffer().len(), umbra_files::MAX_LEN);
}

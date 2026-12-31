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
    assert_eq!(count, "1/1 r:名前 d:消す f:全検索 ←:上");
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
fn renames_from_the_list() {
    let mut d = desk(&[("a.md", "あ"), ("b.md", "い")]);
    press(&mut d, "<esc>o<enter>- <esc>or");
    assert!(rows(&d)[0].starts_with("名前: a "));
    press(&mut d, "<bs>nihongo<space><enter><enter>");
    let [status, _, _, count] = rows(&d);
    assert!(status.starts_with("ファイル: "));
    assert!(count.starts_with("2/2 "), "{count}");
    assert_eq!(saved(&mut d, "日本語.md").as_deref(), Some("- あ"));
    assert_eq!(saved(&mut d, "a.md"), None);
    // 開いているファイルなら、続きも新しい名前に書く
    press(&mut d, "<esc>- <esc>s");
    assert_eq!(saved(&mut d, "日本語.md").as_deref(), Some("- - あ"));

    press(&mut d, "<esc>or<bs><bs><bs>b<enter><enter>");
    assert_eq!(rows(&d)[2], "同じ名前のファイルがあります");
    assert!(rows(&d)[0].starts_with("名前: b "));
}

#[test]
fn searches_every_file_and_opens_the_place() {
    let mut d =
        desk(&[("a.md", "い\nrust と雨"), ("日記/夏.md", "海と Rust\nRUST"), ("c.md", "う")]);
    press(&mut d, "<esc>o<down><enter>- <esc>of<f1>rust<f1><enter>");
    assert!(rows(&d)[0].starts_with("全検索: rust "));
    assert!(d.is_searching());
    while d.is_searching() {
        assert!(d.tick(AUTOSAVE_AFTER));
    }
    // 書きかけの分も、保存してから探す
    assert_eq!(saved(&mut d, "a.md").as_deref(), Some("- い\nrust と雨"));
    press(&mut d, "<down>");
    assert_eq!(rows(&d)[1..], ["a.md", "↑↓:選ぶ Enter:開く Esc:戻る", "2/2件 3個中"]);
    press(&mut d, "<enter>");
    assert_eq!((d.app.path(), d.app.editor().cursor()), ("日記/夏.md", "海と ".len()));
    assert_eq!(rows(&d)[2], "1/2 rust");
    press(&mut d, "<down><enter>- ");
    assert_eq!(d.app.editor().text(), "海と Rust\n- RUST");

    // 開いているファイルの中でも、見つかった場所に移る。空なら前と同じ語
    press(&mut d, "<esc>of<enter>");
    while d.is_searching() {
        d.search();
    }
    press(&mut d, "<down><enter><enter>");
    assert_eq!((d.app.path(), d.app.editor().cursor()), ("日記/夏.md", "海と ".len()));

    // 途中でやめると一覧に戻る
    press(&mut d, "<esc>of<enter><esc>");
    assert!(!d.is_searching());
    assert!(rows(&d)[0].starts_with("ファイル: 日記"));
}

#[test]
fn deletes_only_after_a_confirmation() {
    let mut d = desk(&[("a.md", "あ"), ("b.md", "い"), ("日記/夏.md", "")]);
    press(&mut d, "<esc>od");
    assert_eq!(rows(&d)[2], "フォルダは消せず、名前も変えられません");
    press(&mut d, "<down><enter>- <esc>od");
    assert_eq!(rows(&d)[2], "「a.md」を消しますか?");
    press(&mut d, "<enter>");
    assert!(saved(&mut d, "a.md").is_some());

    press(&mut d, "dy");
    assert_eq!(rows(&d)[2], "ゴミ箱 (.trash) に移しました");
    // 書きかけの分もゴミ箱に残り、開いていた文章は名前のない空のものになる
    assert_eq!(saved(&mut d, ".trash/a.md").as_deref(), Some("- あ"));
    assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("", ""));
    press(&mut d, "<enter>");
    assert_eq!(d.app.path(), "b.md");
    assert_eq!(saved(&mut d, "無題.md"), None);

    d.storage().broken = true;
    press(&mut d, "<esc>ody");
    assert_eq!(rows(&d)[2], "消せません");
    assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("b.md", "い"));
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

#[test]
fn learning_is_saved_with_the_text_and_survives_a_restart() {
    let mut d = desk(&[("a.md", "")]);
    press(&mut d, "kaku<space><space><enter>");
    assert_eq!(saved(&mut d, ".umbra/learned.tsv"), None);
    d.save();
    assert_eq!(saved(&mut d, ".umbra/learned.tsv").as_deref(), Some("かく\t描く\t1\n"));

    let mut d = Desk::resume(d.storage().clone(), LatticeConverter::new(MockDictionary));
    press(&mut d, "kaku<space><enter>");
    assert_eq!(d.app.editor().text(), "描く");
}

#[test]
fn a_failed_save_of_the_learning_is_retried() {
    let mut d = desk(&[]);
    press(&mut d, "kaku<space><space><enter>");
    d.storage().broken = true;
    assert!(!d.save());
    d.storage().broken = false;
    assert!(d.save());
    assert_eq!(saved(&mut d, ".umbra/learned.tsv").as_deref(), Some("かく\t描く\t1\n"));
}

#[test]
fn opening_a_single_file_leaves_no_learning_beside_it() {
    let converter = LatticeConverter::new(MockDictionary);
    let mut d = Desk::open(MemoryStorage::default(), converter, "a.md").unwrap();
    press(&mut d, "kaku<space><space><enter>");
    d.save();
    assert_eq!(saved(&mut d, "a.md").as_deref(), Some("描く"));
    assert_eq!(saved(&mut d, ".umbra/learned.tsv"), None);
}

#[test]
fn registers_a_word_and_uses_it() {
    let mut d = desk(&[("a.md", ""), (".umbra/words.tsv", "# 人名\nあかり\t朱里\t人名")]);
    press(&mut d, "<esc>wkaku<space><space><enter>");
    assert_eq!(rows(&d)[0].split("  ").next(), Some("単語: 描く"));
    // 読みは空にできない
    press(&mut d, "<enter><enter>");
    assert_eq!(rows(&d)[2], "読みをひらがなで打ってください");
    press(&mut d, "emoji<enter><enter>");
    assert_eq!(rows(&d)[2], "登録しました");
    let words = saved(&mut d, ".umbra/words.tsv");
    assert_eq!(words.as_deref(), Some("# 人名\nあかり\t朱里\t人名\nえもじ\t描く\n"));

    // 表記を打つために選んだ候補は覚えない
    press(&mut d, "akaritoemojitokaku<space><enter>");
    assert_eq!(d.app.editor().text(), "朱里と描くと書く");

    press(&mut d, "<esc>wkaku<space><space><enter><enter>emoji<enter><enter>");
    assert_eq!(rows(&d)[2], "登録済みです");
    assert_eq!(saved(&mut d, ".umbra/words.tsv"), words);
}

#[test]
fn registered_words_can_be_edited_like_a_text() {
    let mut d = desk(&[("a.md", "")]);
    press(&mut d, "<esc>w<enter>");
    assert_eq!(d.app.path(), ".umbra/words.tsv");
    press(&mut d, "ruri<enter><tab><f1>LL<f1>");
    // 開いている間に登録しても、書きかけは残る
    press(&mut d, "<esc>wame<space><enter><enter>shizuku<enter><enter>");
    assert_eq!(d.app.editor().text(), "るり\tLL\nしずく\t雨\n");
    press(&mut d, "<esc>o<left><down><enter>");
    assert_eq!(d.app.path(), "a.md");
    press(&mut d, "ruritoshizuku<space><enter>");
    assert_eq!(d.app.editor().text(), "LLと雨");
}

#[test]
fn a_failed_switch_keeps_the_list_and_the_text() {
    let mut d = desk(&[("a.md", "あ")]);
    d.storage().put("b.md", vec![0x82, 0xa0]);
    d.storage().put("c.md", vec![b'a'; umbra_files::MAX_LEN + 1]);
    press(&mut d, "<esc>o<enter>- <esc>o<down><enter>");
    let [status, first, dock, _] = rows(&d);
    assert!(status.starts_with("ファイル: "));
    assert_eq!((first.as_str(), dock.as_str()), ("a.md", "UTF-8 の文章ではないので開けません"));
    press(&mut d, "<down><enter>");
    assert_eq!(rows(&d)[2], "129KB は大きすぎます (128KB まで)");
    press(&mut d, "<esc>");
    assert_eq!((d.app.path(), d.app.editor().text().as_str()), ("a.md", "- あ"));
    // 手放していないので、元に戻すこともできる
    press(&mut d, "<esc>u<esc>");
    assert_eq!(d.app.editor().text(), "あ");
}

#[test]
fn unreadable_learning_is_not_overwritten() {
    let mut storage = MemoryStorage::default();
    storage.put(".umbra/learned.tsv", "あめ\t飴\n");
    storage.broken_reads = 1..2;
    let mut d = Desk::resume(storage, LatticeConverter::new(MockDictionary));
    press(&mut d, "watashinonamae<space><space><enter><esc>s");
    assert_eq!(saved(&mut d, ".umbra/learned.tsv").as_deref(), Some("あめ\t飴\n"));
}

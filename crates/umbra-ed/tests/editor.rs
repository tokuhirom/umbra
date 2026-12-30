use umbra_ed::{EDITOR_ROWS, Editor, GapBuffer, Grid, Rect, Screen, Style, wrap_paragraph};

fn wrap(text: &str, cols: usize) -> Vec<&str> {
    wrap_paragraph(&GapBuffer::new(text), 0, cols).iter().map(|r| &text[r.start..r.end]).collect()
}

fn screen(ed: &mut Editor) -> Screen {
    let mut s = Screen::default();
    ed.render(&mut s.editor);
    s
}

/// 操作の前後で描き直す矩形。
fn dirty(ed: &mut Editor, f: impl FnOnce(&mut Editor)) -> Vec<Rect> {
    let before = screen(ed);
    f(ed);
    screen(ed).diff(&before)
}

fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect { x, y, width, height }
}

#[test]
fn wraps_with_kinsoku() {
    assert_eq!(wrap("", 8), [""]);
    assert_eq!(wrap("あいうえお", 8), ["あいうえ", "お"]);
    assert_eq!(wrap("あいうえ。お", 8), ["あいう", "え。お"]);
    assert_eq!(wrap("あいう「え」", 8), ["あいう", "「え」"]);
    assert_eq!(wrap("あい hello", 8), ["あい ", "hello"]);
    assert_eq!(wrap("abcdefghij", 8), ["abcdefgh", "ij"]);
    assert_eq!(wrap("。。。。。", 8), ["。。。。", "。"]);
    assert_eq!(wrap("aあいうえ", 8), ["aあいう", "え"]);
    assert_eq!(wrap("a（（（b）", 8), ["a", "（（（b", "）"]);
}

#[test]
fn typing_redraws_only_the_changed_cells() {
    let mut ed = Editor::new("");
    // 文字 (2 セル) と移動後のカーソル (1 セル)
    assert_eq!(dirty(&mut ed, |ed| ed.insert("あ")), [rect(0, 20, 24, 16)]);
    assert_eq!(dirty(&mut ed, |ed| ed.insert("b")), [rect(16, 20, 16, 16)]);
    assert_eq!(dirty(&mut ed, |_| {}), []);
}

#[test]
fn cursor_movement_redraws_old_and_new_caret() {
    let mut ed = Editor::new("あいう");
    assert_eq!(dirty(&mut ed, Editor::end), [rect(0, 20, 8, 16), rect(48, 20, 8, 16)]);
}

#[test]
fn replacing_a_wide_char_redraws_both_halves() {
    let mut a = Screen::default();
    a.dock.put_str(1, 0, "あい", Style::Normal);
    let mut b = Screen::default();
    b.dock.put_str(1, 0, "あう", Style::Normal);
    assert_eq!(b.diff(&a), [rect(16, 298, 16, 22)]);
    // 全角の右半分だけに半角文字が重なる場合
    let mut c = Screen::default();
    c.dock.put_str(1, 0, "あ xい", Style::Normal);
    assert_eq!(c.diff(&b), [rect(16, 298, 32, 22)]);
}

#[test]
fn caret_stays_on_screen_at_the_end_of_a_full_row() {
    let mut ed = Editor::new("");
    ed.insert(&"あ".repeat(20));
    assert_eq!(screen(&mut ed).editor.caret(), Some((0, 40)));
    assert_eq!(dirty(&mut ed, Editor::left), [rect(304, 20, 16, 16)]);
}

#[test]
fn moves_vertically_over_wrapped_rows_keeping_the_column() {
    let text = ["あ".repeat(25).as_str(), "い", &"う".repeat(10)].join("\n");
    let mut ed = Editor::new(&text);
    for _ in 0..4 {
        ed.right();
    }
    let mut positions = Vec::new();
    for _ in 0..3 {
        ed.down();
        positions.push(screen(&mut ed).editor.caret().unwrap());
    }
    assert_eq!(positions, [(1, 8), (2, 2), (3, 8)]);
    for _ in 0..5 {
        ed.up();
    }
    assert_eq!(screen(&mut ed).editor.caret(), Some((0, 8)));
}

#[test]
fn end_stays_on_the_wrapped_row() {
    let mut ed = Editor::new(&"あ".repeat(25));
    ed.end();
    assert_eq!(screen(&mut ed).editor.caret(), Some((0, 38)));
    ed.home();
    assert_eq!(ed.cursor(), 0);
}

#[test]
fn scrolls_only_as_needed() {
    let text: String = (0..30).map(|i| format!("{i}\n")).collect();
    let mut ed = Editor::new(&text);
    let first_row = |ed: &mut Editor| -> String {
        let s = screen(ed);
        s.editor.row(0).iter().map(|c| c.ch).collect::<String>().trim().into()
    };
    for _ in 0..EDITOR_ROWS - 1 {
        ed.down();
    }
    assert_eq!(first_row(&mut ed), "0");
    ed.down();
    assert_eq!(first_row(&mut ed), "1");
    ed.up();
    assert_eq!(first_row(&mut ed), "1");
    for _ in 0..40 {
        ed.down();
    }
    // 末尾の空行まで含めて 31 行
    assert_eq!(first_row(&mut ed), "15");
}

#[test]
fn undo_and_redo() {
    let mut ed = Editor::new("");
    for c in ["a", "b", "c"] {
        ed.insert(c);
    }
    ed.insert("日本語");
    ed.backspace();
    assert_eq!(ed.text(), "abc日本");
    assert!(ed.undo());
    assert_eq!(ed.text(), "abc日本語");
    assert!(ed.undo());
    assert_eq!(ed.text(), "abc");
    assert!(ed.undo());
    assert_eq!(ed.text(), "");
    assert!(!ed.undo());
    assert!(ed.redo() && ed.redo());
    assert_eq!(ed.text(), "abc日本語");
    ed.insert("!");
    assert!(!ed.redo());
}

#[test]
fn undo_after_shrinking_text_above_the_viewport_is_safe() {
    let mut ed = Editor::new("");
    ed.insert(&"あ\n".repeat(50));
    let _: Grid<EDITOR_ROWS> = screen(&mut ed).editor;
    ed.undo();
    assert_eq!(screen(&mut ed).editor.caret(), Some((0, 0)));
}

#[test]
fn render_draws_a_grid_matching_the_text() {
    let mut ed = Editor::new("# 見出し\n\t本文");
    let s = screen(&mut ed);
    let row = |i: usize| -> String {
        s.editor.row(i).iter().map(|c| c.ch).filter(|&c| c != '\0').collect()
    };
    assert_eq!(row(0).trim_end(), "# 見出し");
    assert_eq!(row(1).trim_end(), "    本文");
}

#[test]
fn undo_history_is_bounded() {
    let mut ed = Editor::new("");
    ed.set_undo_limit(9);
    for text in ["一二", "三", "四五"] {
        ed.insert(text);
    }
    assert!(ed.undo() && ed.undo());
    assert!(!ed.undo());
    assert_eq!(ed.text(), "一二");
}

#[test]
fn finds_forward_and_backward_and_wraps() {
    let mut ed = Editor::new("猫と犬と猫と鳥");
    let mut find = |from, backward| {
        let f = ed.find("猫", from, backward).unwrap();
        assert_eq!(ed.cursor(), f.at);
        (f.at, f.number, f.total, f.wrapped)
    };
    assert_eq!(find(0, false), (0, 1, 2, false));
    assert_eq!(find(1, false), (12, 2, 2, false));
    assert_eq!(find(13, false), (0, 1, 2, true));
    assert_eq!(find(0, true), (12, 2, 2, true));
    assert_eq!(find(12, true), (0, 1, 2, false));
    assert_eq!(ed.find("魚", 0, false), None);

    // 見つけた語は、カーソルが動くまで反転する
    ed.find("犬", 0, false);
    let reversed = |ed: &mut Editor| {
        let s = screen(ed);
        s.editor.row(0).iter().filter(|c| c.style == Style::Reverse).count()
    };
    assert_eq!(reversed(&mut ed), 2);
    ed.right();
    assert_eq!(reversed(&mut ed), 0);
    ed.set_cursor(100);
    assert_eq!(ed.cursor(), 21);
    ed.set_cursor(4);
    assert_eq!(ed.cursor(), 3);
}

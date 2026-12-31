use std::time::Duration;

use umbra_ed::{Rect, SCREEN_HEIGHT, SCREEN_WIDTH};
use umbra_hal::{Battery, Charge, Clock, Time};
use umbra_ime::mock::MockDictionary;
use umbra_ime::{Converter, LatticeConverter, LongestMatchConverter, State};
use umbra_sim::{App, Effect, Meters, Status, parse_script};
use umbra_sync::SyncState;

type TestApp = App<LatticeConverter<MockDictionary>>;

const EDITOR_TOP: u16 = 20;
const DOCK_TOP: u16 = 276;

fn app(text: &str) -> TestApp {
    let mut app = App::new("test.md", text, LatticeConverter::new(MockDictionary));
    app.refresh();
    app
}

/// キー列を流し、最後のキーで描き直した矩形を返す。
fn press(app: &mut TestApp, script: &str) -> Vec<Rect> {
    let mut dirty = Vec::new();
    for event in parse_script(script).unwrap() {
        assert_eq!(app.handle(event), None);
        dirty = app.refresh();
        for r in &dirty {
            assert!(r.x + r.width <= SCREEN_WIDTH && r.y + r.height <= SCREEN_HEIGHT);
        }
    }
    dirty
}

fn dock(app: &TestApp, row: usize) -> String {
    let cells = app.screen().dock.row(row).iter().map(|c| c.ch).filter(|&c| c != '\0');
    cells.collect::<String>().trim_end().into()
}

fn status(app: &TestApp) -> String {
    app.screen().status.row(0).iter().map(|c| c.ch).filter(|&c| c != '\0').collect()
}

#[test]
fn types_converts_and_commits_a_sentence() {
    let mut app = app("");

    // 入力と変換の間はドックだけが描き直される
    for script in ["watashinonamaehanakanodesu", "<space>", "<right>", "<space>", "<left>"] {
        let dirty = press(&mut app, script);
        assert!(!dirty.is_empty() && dirty.iter().all(|r| r.y >= DOCK_TOP), "{script}: {dirty:?}");
        assert_eq!(app.editor().text(), "");
    }
    assert_eq!(app.ime().state(), State::Converting);
    assert_eq!(dock(&app, 0), "私の なまえは 中野です");
    assert_eq!(dock(&app, 1), "私の わたしの ワタシの ワタシノ");

    // 確定で本文 1 行ぶんとドック、ステータスの未保存マークが変わる
    let dirty = press(&mut app, "<enter>");
    assert_eq!(app.ime().state(), State::Idle);
    assert_eq!(app.editor().text(), "私のなまえは中野です");
    let body: Vec<_> =
        dirty.iter().filter(|r| r.y >= EDITOR_TOP && r.y < DOCK_TOP).copied().collect();
    // 全角 10 文字と、その右のカーソル
    assert_eq!(body, [Rect { x: 0, y: EDITOR_TOP, width: 168, height: 16 }]);
    assert!(status(&app).starts_with("test.md*"));
    assert_eq!((dock(&app, 0), dock(&app, 1)), (String::new(), String::new()));
}

#[test]
fn f4_switches_to_katakana() {
    let mut app = app("");
    press(&mut app, "<f4>watashi<f4>no<space><enter>");
    assert_eq!(app.editor().text(), "ワタシの");
    press(&mut app, "amehenkan<space><right><f4><enter>");
    assert_eq!(app.editor().text(), "ワタシの雨ヘンカン");
}

#[test]
fn resizes_segments_with_or_without_chords() {
    for extend in ["<s-right>", "<tab><right>"] {
        let mut app = app("");
        press(&mut app, "kokodehakimonowonugu<space>");
        assert_eq!(dock(&app, 0), "ここで 履物を 脱ぐ");
        press(&mut app, extend);
        assert_eq!(dock(&app, 0), "ここでは 着物を 脱ぐ");
        press(&mut app, "<enter>");
        assert_eq!(app.editor().text(), "ここでは着物を脱ぐ");
    }
}

#[test]
fn resize_mode_is_visible_and_ends_with_the_conversion() {
    let mut app = app("");
    press(&mut app, "amehenkan<space><tab>");
    assert!(status(&app).contains("伸縮"));
    press(&mut app, "<tab><right>");
    assert_eq!(app.ime().focus(), 1);
    press(&mut app, "<tab><enter>amehenkan<space><right>");
    assert!(!status(&app).contains("伸縮"));
    assert_eq!(app.ime().focus(), 1);
}

#[test]
fn keys_unused_while_composing_do_not_touch_the_text() {
    let mut app = app("本文");
    press(&mut app, "ame<tab><home><del><left><up>");
    press(&mut app, "<space><del><end>");
    assert_eq!((app.editor().text().as_str(), app.editor().cursor()), ("本文", 0));
}

#[test]
fn mixes_markdown_ascii_and_japanese() {
    let mut app = app("");
    press(&mut app, "# nihongo<space><enter><enter>- <f1>Rust de<f1>kaku<space>.<enter>");
    assert_eq!(app.editor().text(), "# 日本語\n- Rust de書く。");
}

#[test]
fn escape_cancels_step_by_step_then_opens_the_command_bar() {
    let mut app = app("");
    press(&mut app, "ame<space><esc>");
    assert_eq!((app.ime().state(), dock(&app, 0).as_str()), (State::Preedit, "あめ"));
    press(&mut app, "<esc>");
    assert_eq!(app.ime().state(), State::Idle);
    press(&mut app, "<esc>");
    assert!(dock(&app, 0).starts_with("s:保存"));
    press(&mut app, "<esc>");
    assert_eq!(dock(&app, 0), "");
}

#[test]
fn command_bar_runs_undo_redo_save_and_quit() {
    let last = |app: &mut TestApp, script: &str| {
        parse_script(script).unwrap().into_iter().map(|e| app.handle(e)).last().unwrap()
    };
    let mut app = app("");
    press(&mut app, "ame<space><enter>kaku<space><enter>");
    press(&mut app, "<esc>uu");
    assert_eq!(app.editor().text(), "");
    press(&mut app, "r<esc>");
    assert_eq!(app.editor().text(), "雨");

    assert_eq!(last(&mut app, "<esc>s"), Some(Effect::Save));
    assert_eq!(last(&mut app, "<esc>q"), Some(Effect::Quit));
    // 保存できずに終われなかったときだけ、捨てて終われる
    app.warn_unsaved();
    assert_eq!(last(&mut app, "<esc><esc>q"), Some(Effect::Quit));
    app.warn_unsaved();
    assert_eq!(last(&mut app, "q"), Some(Effect::QuitWithoutSaving));
}

#[test]
fn focused_items_stay_visible_when_the_dock_overflows() {
    let mut app = app("");
    press(&mut app, &"nihongowo".repeat(8));
    assert!(dock(&app, 0).ends_with("にほんごを"));
    press(&mut app, "<space>");
    assert!(dock(&app, 0).starts_with("日本語を"));
    for _ in 0..7 {
        press(&mut app, "<right>");
        let row = app.screen().dock.row(0);
        assert!(row.iter().any(|c| c.style == umbra_ed::Style::Reverse && c.ch == '語'));
    }
}

/// 変換中に方式を切り替えると、同じ読みを変換し直して比べられる。
#[test]
fn switching_the_converter_reconverts_the_same_reading() {
    let mut app: App<Box<dyn Converter>> =
        App::new("test.md", "", Box::new(LatticeConverter::new(MockDictionary)));
    for event in parse_script("watashinonamae<space><right><space>").unwrap() {
        app.handle(event);
    }
    app.set_converter(Box::new(LongestMatchConverter::new(MockDictionary, 4)));
    assert_eq!((app.ime().state(), app.ime().focus()), (State::Converting, 0));
    let surfaces: String = app.ime().segments().iter().map(|s| s.surface()).collect();
    assert_eq!(surfaces, "私の名前");

    // 読みの入力中は、読みに触らない
    for event in parse_script("<esc>").unwrap() {
        app.handle(event);
    }
    app.set_converter(Box::new(LatticeConverter::new(MockDictionary)));
    assert_eq!(app.ime().preedit(), "わたしのなまえ");
}

#[test]
fn rest_of_a_long_reading_can_be_converted_next() {
    let mut app = app("");
    press(&mut app, &("kyouha".repeat(15) + "<space><enter>"));
    let rest = dock(&app, 0);
    assert!(!rest.is_empty() && "きょうは".repeat(15).ends_with(&rest), "{rest}");
    press(&mut app, "<space><enter>");
    assert_eq!(app.editor().text(), "今日は".repeat(15));
}

#[test]
fn searches_for_converted_words() {
    let text = "雨の日。\n私の名前。\n雨の音。";
    let mut app = app(text);
    press(&mut app, "<esc>fame<space>");
    // 変換中の候補はドックに、確定した語は入力欄に出る
    assert_eq!(dock(&app, 0), "雨");
    press(&mut app, "<enter>");
    assert!(status(&app).starts_with("検索: 雨"));
    assert_eq!(app.screen().editor.caret(), None);
    press(&mut app, "<enter>");
    assert_eq!((app.editor().cursor(), dock(&app, 0).as_str()), (0, "1/2 雨"));
    press(&mut app, "<down>");
    let last = text.rfind('雨').unwrap();
    assert_eq!((app.editor().cursor(), dock(&app, 0).as_str()), (last, "2/2 雨"));
    press(&mut app, "<down>");
    assert_eq!(dock(&app, 0), "1/2 端から続けて 雨");

    // Enter はその場に残り、Esc は探す前の場所に戻る
    press(&mut app, "<up><enter>");
    assert_eq!((app.editor().cursor(), dock(&app, 0).as_str()), (last, ""));
    press(&mut app, "<home><esc>f<enter><down>");
    assert_eq!(app.editor().cursor(), 0);
    press(&mut app, "<esc>");
    assert_eq!(app.editor().cursor(), last);
    assert_eq!(app.editor().text(), text);
    assert!(!app.editor().is_modified());

    // 見ている途中で打ち始めた文字は、その場所に入る
    press(&mut app, "<esc>f<enter>- ");
    assert_eq!(app.editor().text(), "雨の日。\n私の名前。\n- 雨の音。");
}

#[test]
fn search_prompt_stays_open_when_nothing_is_found() {
    let mut app = app("本文");
    press(&mut app, "<esc>f<enter>");
    assert!(status(&app).starts_with("検索: "));
    press(&mut app, "ame<enter><enter>");
    assert_eq!(dock(&app, 0), "見つかりません: あめ");
    assert!(status(&app).starts_with("検索: "));
    press(&mut app, "<esc>");
    assert!(status(&app).starts_with("test.md "));
    assert_eq!(app.editor().text(), "本文");
}

/// 読んだ回数を数え、壊れたふりもできる計器。
struct Gauge<T> {
    value: Option<T>,
    broken: bool,
    reads: usize,
}

impl<T: Copy> Gauge<T> {
    fn new(value: Option<T>) -> Self {
        Self { value, broken: false, reads: 0 }
    }

    fn read(&mut self) -> Result<Option<T>, ()> {
        self.reads += 1;
        if self.broken { Err(()) } else { Ok(self.value) }
    }
}

impl Battery for &mut Gauge<Charge> {
    type Error = ();
    fn charge(&mut self) -> Result<Option<Charge>, ()> {
        self.read()
    }
}

impl Clock for Gauge<Time> {
    type Error = ();
    fn now(&mut self) -> Result<Option<Time>, ()> {
        self.read()
    }
}

#[test]
fn long_names_do_not_push_out_the_status() {
    let name = format!("{}.md", "長い名前".repeat(20));
    let mut app = App::new(&name, "", LatticeConverter::new(MockDictionary));
    let charge = |percent, charging| Some(Charge { percent, charging });
    for (sync, battery, time, expected) in [
        (SyncState::Unpaired, None, None, " あ 送--  --% --:--"),
        (SyncState::Pending, charge(85, false), Some((21, 9)), " あ 未送  85% 21:09"),
        (SyncState::Sending, charge(9, true), Some((0, 0)), " あ 送中  +9% 00:00"),
        (SyncState::Done, charge(85, true), Some((9, 30)), " あ 送済 +85% 09:30"),
        (SyncState::Failed, charge(100, true), Some((23, 59)), " あ 送× 100% 23:59"),
    ] {
        app.set_status(Status { sync, battery, time });
        press(&mut app, "a<enter>");
        let status = status(&app);
        assert!(
            status.starts_with("長い名前長い名前長い*") && status.ends_with(expected),
            "{status}"
        );
    }
}

#[test]
fn the_clock_and_battery_redraw_once_a_minute() {
    let mut app = app("");
    let mut battery = Gauge::new(Some(Charge { percent: 50, charging: false }));
    let mut meters = Meters::new(&mut battery, Gauge::<Time>::new(None));
    let mut redraws = 0;
    // 時計が合っていない間も、電池は 1 分ごとに読む
    for second in 0..120 {
        redraws += usize::from(meters.update(&mut app, Duration::from_secs(second)));
    }
    assert_eq!(redraws, 1);
    app.refresh();
    assert!(status(&app).ends_with("50% --:--"));
    for second in 120..300 {
        meters.clock_mut().value = Some(Time { unix: second, utc_offset_minutes: 540 });
        redraws += usize::from(meters.update(&mut app, Duration::from_secs(second)));
        // 描き直すのは最上部だけ
        assert!(app.refresh().iter().all(|r| r.y < EDITOR_TOP));
    }
    assert!(status(&app).ends_with("50% 09:04"));
    assert_eq!(redraws, 4);
    // 読めなくなったら、止まった時刻を出し続けない
    meters.clock_mut().broken = true;
    assert!(meters.update(&mut app, Duration::from_secs(300)));
    app.refresh();
    assert!(status(&app).ends_with("--:--"));
    assert_eq!(battery.reads, 6);
}

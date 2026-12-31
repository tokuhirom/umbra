use std::collections::BTreeMap;

use umbra_fat::{Error, Fat, JOURNAL_PATH};
use umbra_hal::{Storage, Time};

mod common;

use common::{Card, PowerOff, START};

fn read_all(fat: &mut Fat<Card>, path: &str) -> Vec<u8> {
    let len = fat.stat(path).unwrap().unwrap().len as usize;
    let mut data = vec![0; len + 10];
    assert_eq!(fat.read(path, 0, &mut data).unwrap(), len);
    data.truncate(len);
    data
}

fn names(fat: &mut Fat<Card>, dir: &str) -> Vec<(String, bool)> {
    let mut names = Vec::new();
    fat.list(dir, &mut |name, folder| names.push((name.to_owned(), folder))).unwrap();
    names.sort();
    names
}

fn text(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| ((i / 512 + 1) * 31 + i * 7 + seed) as u8).collect()
}

#[test]
fn keeps_japanese_names_and_contents_after_mounting_again() {
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    let long = "とても長い名前の原稿".repeat(5) + "🍣.md";
    let files = [("日記/2026年/大晦日.md", 1300), (&long, 0), ("a.txt", 512), ("日記/b.md", 5000)];
    for (path, len) in files {
        fat.replace(path, &[&text(len, 1)[..len / 3], &text(len, 1)[len / 3..]]).unwrap();
    }
    let mut fat = Fat::mount(fat.device().clone()).unwrap();
    for (path, len) in files {
        assert_eq!(read_all(&mut fat, path), text(len, 1), "{path}");
    }
    let root = [("a.txt".into(), false), (long, false), ("日記".into(), true)];
    let mut root = root.to_vec();
    root.sort();
    assert_eq!(names(&mut fat, ""), root);
    assert_eq!(names(&mut fat, "日記"), [("2026年".into(), true), ("b.md".into(), false)]);
    assert_eq!(fat.device().check(false), 0);

    // 大文字と小文字は区別しない
    assert_eq!(read_all(&mut fat, "A.TXT").len(), 512);
    assert!(!fat.create("A.txt").unwrap());
    assert_eq!(fat.stat("ない/a.txt").unwrap(), None);
    assert_eq!(fat.read("ない.md", 0, &mut [0]), Err(Error::NotFound));
    assert_eq!(fat.replace("日記", &[b"a"]), Err(Error::IsFolder));
    assert_eq!(fat.replace("a.txt/b", &[b"a"]), Err(Error::NotFolder));
}

#[test]
fn reads_from_the_middle() {
    let mut fat = Fat::mount(Card::new(2)).unwrap();
    let data = text(9000, 3);
    fat.replace("a", &[&data]).unwrap();
    for (offset, len) in [(0, 10), (500, 600), (1024, 4096), (8990, 100), (3, 8000), (511, 2)] {
        let mut buf = vec![0; len];
        let n = fat.read("a", offset as u64, &mut buf).unwrap();
        assert_eq!(buf[..n], data[offset..(offset + len).min(data.len())]);
    }
    assert_eq!(fat.read("a", 9000, &mut [0; 4]).unwrap(), 0);
    assert_eq!(fat.read("a", u64::MAX, &mut [0; 4]).unwrap(), 0);

    // 続けて読むときは、フォルダを読み直さない
    fat.device().reads = 0;
    for offset in (0..9000).step_by(512) {
        fat.read("a", offset, &mut [0; 512]).unwrap();
    }
    assert!(fat.device().reads <= 20, "{}", fat.device().reads);
}

#[test]
fn marks_change_whenever_a_file_is_written() {
    let mut fat = Fat::mount(Card::new(8)).unwrap();
    fat.replace("a", &[b"1"]).unwrap();
    let first = fat.stat("a").unwrap();
    fat.replace("a", &[b"2"]).unwrap();
    assert_ne!(fat.stat("a").unwrap(), first);
    let second = fat.stat("a").unwrap();
    fat.set_time(Time { unix: 1_798_681_650, utc_offset_minutes: 540 });
    fat.append("a", b"").unwrap();
    assert_ne!(fat.stat("a").unwrap(), second);
    let third = fat.stat("a").unwrap();
    assert!(fat.rename("a", "b").unwrap());
    assert_eq!((fat.stat("a").unwrap(), fat.stat("b").unwrap()), (None, third));
    let mut fat = Fat::mount(fat.device().clone()).unwrap();
    assert_eq!(fat.stat("b").unwrap(), third);
}

#[test]
fn grows_folders_and_reuses_removed_entries() {
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    for i in 0..60 {
        assert!(fat.create(&format!("メモ/{i}番目の長めの名前の原稿.md")).unwrap());
    }
    for i in 0..60 {
        let from = format!("メモ/{i}番目の長めの名前の原稿.md");
        assert!(fat.rename(&from, &format!("メモ/{i}番目に付け直した名前.md")).unwrap());
    }
    assert_eq!(names(&mut fat, "メモ").len(), 60);
    let mut fat = Fat::mount(fat.device().clone()).unwrap();
    assert_eq!(names(&mut fat, "メモ").len(), 60);
    assert_eq!(fat.device().check(false), 0);
}

#[test]
fn hides_what_is_behind_the_end_of_a_folder() {
    let mut card = Card::new(1);
    // 終わりの印の後ろに、昔の項目が残っている
    let mut root = [0; 512];
    for slot in root.as_chunks_mut::<32>().0.iter_mut().skip(1) {
        slot[..11].copy_from_slice(b"OLD     TXT");
        slot[11] = 0x20;
    }
    let at = card.data_start();
    card.put_block(at, root);
    let mut fat = Fat::mount(card).unwrap();
    fat.create("新しい.md").unwrap();
    assert_eq!(names(&mut fat, ""), [("新しい.md".into(), false)]);
}

#[test]
fn gives_back_clusters_when_the_card_is_full() {
    let mut card = Card::new(1);
    // 空きを 10 個だけ残す
    for block in 0..520 {
        let mut table = [0xf7, 0xff, 0xff, 0x0f].repeat(128);
        if block == 0 {
            table[..12].copy_from_slice(&card.block(card.table_start())[..12]);
            table[12..52].fill(0);
        }
        for copy in 0..2 {
            let at = card.table_start() + copy * 520 + block;
            card.put_block(at, table.clone().try_into().unwrap());
        }
    }
    let mut fat = Fat::mount(card).unwrap();
    fat.replace("a", &[&text(2000, 1)]).unwrap();
    assert_eq!(fat.replace("a", &[&text(4000, 2)]), Err(Error::Full));
    assert_eq!(fat.append("a", &text(4000, 2)), Err(Error::Full));
    assert_eq!(read_all(&mut fat, "a"), text(2000, 1));
    fat.replace("a", &[&text(3000, 3)]).unwrap();
    assert_eq!(read_all(&mut fat, "a"), text(3000, 3));
    fat.replace("a", &[&text(2000, 4)]).unwrap();
    assert_eq!(read_all(&mut fat, "a"), text(2000, 4));
}

#[test]
fn refuses_other_formats() {
    let mount = |card: Card| Fat::mount(card).err();
    assert_eq!(mount(Card::default()), Some(Error::NotFat32));
    let mut exfat = Card::new(1);
    let mut boot = exfat.block(START);
    boot[3..11].copy_from_slice(b"EXFAT   ");
    boot[11..64].fill(0);
    exfat.put_block(START, boot);
    assert_eq!(mount(exfat), Some(Error::NotFat32));
}

/// 何ブロック書いたところで電源が切れても、前か後のどちらかの状態になる。
fn cut_everywhere(
    prepare: impl Fn(&mut Fat<Card>),
    work: impl Fn(&mut Fat<Card>) -> Result<(), Error<PowerOff>>,
    paths: &[&str],
) {
    let state = |fat: &mut Fat<Card>| -> BTreeMap<String, Vec<u8>> {
        let mut state = BTreeMap::new();
        for path in paths {
            if fat.stat(path).unwrap().is_some() {
                state.insert((*path).to_owned(), read_all(fat, path));
            }
        }
        state
    };
    for cluster_blocks in [1, 8] {
        let mut fat = Fat::mount(Card::new(cluster_blocks)).unwrap();
        prepare(&mut fat);
        let before = state(&mut fat);
        let card = fat.device().clone();
        let mut fat = Fat::mount(card.clone()).unwrap();
        fat.device().writes = 0;
        work(&mut fat).unwrap();
        let writes = fat.device().writes;
        let after = state(&mut fat);
        assert_ne!(before, after);
        assert_eq!(fat.device().check(false), 0);
        let mut seen_before = false;
        for power in 0..writes {
            let mut fat = Fat::mount(card.clone()).unwrap();
            fat.device().power = Some(power);
            let done = work(&mut fat);
            let mut cut = fat.device().clone();
            cut.power = None;
            cut.check(true);
            let mut fat = Fat::mount(cut).unwrap();
            let now = state(&mut fat);
            seen_before |= now == before;
            // 成功と返したら、必ず新しいほうになっている
            assert!(done.is_err() || now == after, "{power}/{writes}");
            assert!(now == before || now == after, "{power}/{writes} {:?}", now.keys());
            fat.device().check(false);
            // そのまま書き続けられる
            work(&mut fat).ok();
            fat.replace("次.md", &[&text(1500, 9)]).unwrap();
            assert_eq!(read_all(&mut fat, "次.md"), text(1500, 9));
            fat.device().check(false);
        }
        assert!(seen_before);
    }
}

#[test]
fn survives_power_loss_while_replacing() {
    let path = "原稿/下書き.md";
    cut_everywhere(
        |fat| fat.replace(path, &[&text(3000, 1)]).unwrap(),
        |fat| fat.replace(path, &[&text(6000, 2)]),
        &[path],
    );
    // 新しく作るとき
    cut_everywhere(|_| (), |fat| fat.replace(path, &[&text(3000, 1)]), &[path]);
}

#[test]
fn survives_power_loss_while_appending() {
    cut_everywhere(
        |fat| fat.replace("語.tsv", &[&text(700, 1)]).unwrap(),
        |fat| fat.append("語.tsv", &text(900, 2)),
        &["語.tsv"],
    );
}

#[test]
fn survives_power_loss_while_renaming() {
    let (from, to) = ("原稿/古い名前の長い長い長いファイル.md", ".trash/原稿/新しい名前.md");
    cut_everywhere(
        |fat| fat.replace(from, &[&text(3000, 1)]).unwrap(),
        |fat| fat.rename(from, to).map(|_| ()),
        &[from, to],
    );
}

#[test]
fn survives_power_loss_while_replacing_with_another_file() {
    let (from, to) = (".umbra/incoming", "原稿/下書き.md");
    cut_everywhere(
        |fat| {
            fat.replace(to, &[&text(3000, 1)]).unwrap();
            fat.replace(from, &[&text(6000, 2)]).unwrap();
        },
        |fat| fat.replace_with(from, to),
        &[to],
    );
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    fat.replace(from, &[&text(700, 3)]).unwrap();
    fat.replace_with(from, to).unwrap();
    assert_eq!((fat.stat(from).unwrap(), read_all(&mut fat, to)), (None, text(700, 3)));
    fat.replace(from, &[]).unwrap();
    fat.replace_with(from, to).unwrap();
    assert_eq!((fat.stat(from).unwrap(), read_all(&mut fat, to)), (None, vec![]));
    assert_eq!(fat.device().check(false), 0);
}

/// 切り替えたあとの片付けだけに失敗したら、保存は成功とし、開き直しても同じファイルに見える。
#[test]
fn a_failed_cleanup_is_not_a_failed_save() {
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    fat.replace("a", &[&text(3000, 1)]).unwrap();
    let card = fat.device().clone();
    fat.device().writes = 0;
    fat.replace("a", &[&text(3000, 2)]).unwrap();
    assert!(!fat.needs_remount());
    let writes = fat.device().writes;

    let mut fat = Fat::mount(card).unwrap();
    fat.device().power = Some(writes - 1);
    fat.replace("a", &[&text(3000, 2)]).unwrap();
    assert!(fat.needs_remount());
    let stat = fat.stat("a").unwrap();
    let mut card = fat.device().clone();
    card.power = None;
    let mut fat = Fat::mount(card).unwrap();
    assert_eq!(fat.stat("a").unwrap(), stat);
    assert_eq!(read_all(&mut fat, "a"), text(3000, 2));
}

/// 時計がなくても、PC で付けた日時より古くならない。
#[test]
fn never_goes_back_in_time() {
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    fat.set_time(umbra_hal::Time { unix: 1_798_681_650, utc_offset_minutes: 540 });
    fat.replace("a", &[b"PC"]).unwrap();
    let modified = |fat: &mut Fat<Card>| fat.stat("a").unwrap().unwrap().modified as u32;
    let mut fat = Fat::mount(fat.device().clone()).unwrap();
    let before = modified(&mut fat);
    fat.replace("a", &[b"PicoCalc"]).unwrap();
    assert!(modified(&mut fat) > before);
}

#[test]
fn a_finished_rename_does_not_touch_new_files() {
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    fat.replace("a", &[b"1"]).unwrap();
    fat.rename("a", "b").unwrap();
    fat.replace("a", &[b"2"]).unwrap();
    assert!(fat.stat(JOURNAL_PATH).unwrap().is_some());
    let mut fat = Fat::mount(fat.device().clone()).unwrap();
    assert_eq!((read_all(&mut fat, "a"), read_all(&mut fat, "b")), (b"2".into(), b"1".into()));
}

/// `fsck.fat` と `mtools` で、ほかの実装からも正しく見えることを確かめる。
#[test]
#[ignore = "dosfstools と mtools が要る"]
fn agrees_with_other_tools() {
    use std::process::Command;
    let run = |command: &mut Command| {
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{text}{}", String::from_utf8_lossy(&output.stderr));
        text
    };
    let dir = std::env::temp_dir().join(format!("umbra-fat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join("card.img");
    let mut fat = Fat::mount(Card::new(1)).unwrap();
    for i in 0..40 {
        fat.replace(&format!("日記/{i}日目の記録.md"), &[&text(i * 300, i)]).unwrap();
    }
    fat.rename("日記/3日目の記録.md", ".trash/日記/3日目の記録.md").unwrap();
    fat.append("日記/4日目の記録.md", &text(5000, 1)).unwrap();
    std::fs::write(&image, fat.device().volume()).unwrap();
    println!("{}", run(Command::new("fsck.fat").args(["-n", "-v"]).arg(&image)));
    let mtools = |program: &str| {
        let mut command = Command::new(program);
        command.env("LC_ALL", "C.UTF-8").arg("-i").arg(&image);
        command
    };
    let shown = run(mtools("mtype").arg("::日記/4日目の記録.md"));
    assert!(!shown.is_empty());
    // mtools が作ったファイルを読む
    let source = dir.join("PC から写した原稿.md");
    std::fs::write(&source, text(3000, 7)).unwrap();
    run(mtools("mcopy").arg(&source).arg("::日記/"));
    let image = std::fs::read(&image).unwrap();
    let mut card = Card::new(1);
    for (at, block) in (START..).zip(image.as_chunks::<512>().0) {
        if card.block(at) != *block {
            card.put_block(at, *block);
        }
    }
    let mut fat = Fat::mount(card).unwrap();
    assert_eq!(read_all(&mut fat, "日記/PC から写した原稿.md"), text(3000, 7));
    std::fs::remove_dir_all(dir).unwrap();
}

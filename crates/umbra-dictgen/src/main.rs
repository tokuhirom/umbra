use std::path::Path;
use std::process::ExitCode;
use std::{env, fs, io};

use umbra_dictgen::classes::{Classes, cluster};
use umbra_dictgen::eval::{CountingStore, Method, Miss, evaluate, load_cases, parallel};
use umbra_dictgen::image::build;
use umbra_dictgen::learn::replay;
use umbra_dictgen::select::{composable, rank};
use umbra_dictgen::source::Source;
use umbra_ime::image::{ImageDictionary, Section, index_len};
use umbra_ime::{Dictionary, Personal};

const USAGE: &str = "\
使い方:
  umbra-dictgen build <Mozc の dictionary_oss> <出力先> <上限バイト数:組の数>...
  umbra-dictgen eval <辞書> <方式> <評価 TSV>...
  umbra-dictgen learn <辞書> <方式> <評価 TSV> [ユーザー辞書]

build は条件ごとに <出力先>/<上限バイト数>-<組の数>.umd を作る。
eval の <辞書> に Mozc の dictionary_oss を渡すと、縮める前の質を測る。
learn は、評価文を順に直しながら書いたときの、学習の有無による違いを測る。
方式:
  lattice    最小コスト法
  open<差>   最小コスト法。次点とのコスト差がこれより小さい語はひらがなに開く
  longest<N> N 文節最長一致法";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["build", dir, out, ref plan @ ..] if !plan.is_empty() => {
            let plan: Option<Vec<_>> = plan.iter().map(|p| parse_plan(p)).collect();
            let Some(plan) = plan else { return usage() };
            build_files(Path::new(dir), Path::new(out), &plan)
        }
        ["eval", dict, method, ref files @ ..] if !files.is_empty() => {
            let Some(method) = parse_method(method) else { return usage() };
            eval(Path::new(dict), method, files)
        }
        ["learn", dict, method, file, ref words @ ..] if words.len() <= 1 => {
            let Some(method) = parse_method(method) else { return usage() };
            learn(Path::new(dict), method, file, words.first().copied())
        }
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("umbra-dictgen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn parse_plan(s: &str) -> Option<(usize, usize)> {
    let (budget, classes) = s.split_once(':')?;
    Some((budget.parse().ok()?, classes.parse().ok().filter(|&n| n >= 2)?))
}

fn parse_method(s: &str) -> Option<Method> {
    if s == "lattice" {
        return Some(Method::Lattice(0));
    }
    if let Some(margin) = s.strip_prefix("open") {
        return Some(Method::Lattice(margin.parse().ok()?));
    }
    let n = s.strip_prefix("longest")?.parse().ok()?;
    Some(Method::Longest((1..=9).contains(&n).then_some(n)?))
}

/// 上限に収まるだけの語を、優先順に詰める。入れた語の数も返す。
fn fit(source: &Source, classes: &Classes, order: &[usize], budget: usize) -> (usize, Vec<u8>) {
    let all = build(source, classes, order);
    if all.len() <= budget {
        return (order.len(), all);
    }
    // 大きさは語数にほぼ比例するので、比例配分で見当を付けて挟み込む
    let (mut low, mut best) = ((0, build(source, classes, &[]).len()), Vec::new());
    let mut high = (order.len(), all.len());
    while high.0 - low.0 > 100 && low.1 <= budget && budget - low.1 > budget / 500 {
        let share = (budget - low.1) as f64 / (high.1 - low.1) as f64;
        let middle = low.0 + ((high.0 - low.0) as f64 * share.clamp(0.02, 0.98) * 0.998) as usize;
        let bytes = build(source, classes, &order[..middle]);
        if bytes.len() <= budget {
            (low, best) = ((middle, bytes.len()), bytes);
        } else {
            high = (middle, bytes.len());
        }
    }
    (low.0, best)
}

fn build_files(dir: &Path, out: &Path, plan: &[(usize, usize)]) -> io::Result<()> {
    let source = Source::load(dir)?;
    let order = rank(&source, &composable(&source));
    let images = parallel(plan, |&(budget, classes)| {
        let classes = cluster(&source.matrix, classes, source.unknown_id, &source.apart);
        fit(&source, &classes, &order, budget)
    });
    println!("辞書\t語数\t合計\t語の並び\t残り (Flash に置く)\tうち連接");
    for (&(budget, classes), (words, bytes)) in plan.iter().zip(images) {
        let name = format!("{budget}-{classes}.umd");
        let Some(image) = ImageDictionary::from_bytes(&bytes) else {
            println!("{name}\t収まらない");
            continue;
        };
        let list = image.word_store().len();
        println!(
            "{name}\t{words}\t{}\t{list}\t{}\t{}",
            bytes.len(),
            bytes.len() - list,
            image.section(Section::Matrix).len(),
        );
        fs::write(out.join(name), bytes)?;
    }
    Ok(())
}

fn eval(dict: &Path, method: Method, files: &[&str]) -> io::Result<()> {
    if dict.is_dir() {
        return report(&Source::load(dict)?, method, files);
    }
    let bytes = fs::read(dict)?;
    let image = index_len(&bytes)
        .and_then(|n| bytes.split_at_checked(n))
        .and_then(|(index, words)| ImageDictionary::new(index, CountingStore(words)))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "辞書の形式が違う"))?;
    report(&image, method, files)
}

/// 学習なしとありの集計を標準エラー出力に、結果が変わった件を標準出力に書く。
fn learn(dict: &Path, method: Method, file: &str, words: Option<&str>) -> io::Result<()> {
    let bytes = fs::read(dict)?;
    let image = ImageDictionary::from_bytes(&bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "辞書の形式が違う"))?;
    let converter = method.with(image);
    let cases = load_cases(Path::new(file))?;
    let mut personal = Personal::default();
    let before = replay(&converter, &cases, &mut personal, false);
    if let Some(words) = words {
        for line in fs::read_to_string(words)?.lines() {
            personal.load_word(line);
        }
    }
    let after = replay(&converter, &cases, &mut personal, true);

    eprintln!(
        "学習\t件数\t完全一致\tかなの違い\tかなのまま\t余計な漢字\t別の漢字\t直した文節\t直せない件"
    );
    for (name, outcomes) in [("なし", &before), ("あり", &after)] {
        let percent = |miss| {
            let count = outcomes.iter().filter(|o| o.miss == miss).count();
            format!("{:.1}", 100.0 * count as f64 / outcomes.len().max(1) as f64)
        };
        let rates =
            [None, Some(Miss::Kana), Some(Miss::Left), Some(Miss::Extra), Some(Miss::Wrong)];
        let fixes: usize = outcomes.iter().filter_map(|o| o.fixes).sum();
        let given_up = outcomes.iter().filter(|o| o.fixes.is_none()).count();
        let rates = rates.map(percent).join("\t");
        eprintln!("{name}\t{}\t{rates}\t{fixes}\t{given_up}", outcomes.len());
    }
    let changes = |from: fn(Option<Miss>) -> bool, to: fn(Option<Miss>) -> bool| {
        before.iter().zip(&after).filter(|(b, a)| from(b.miss) && to(a.miss)).count()
    };
    let wrong = |miss| miss == Some(Miss::Wrong);
    let not_wrong = |miss| miss != Some(Miss::Wrong);
    eprintln!(
        "正しくなった {}、正しくなくなった {}、別の漢字でなくなった {}、別の漢字になった {}",
        changes(|m| m.is_some(), |m| m.is_none()),
        changes(|m| m.is_none(), |m| m.is_some()),
        changes(wrong, not_wrong),
        changes(not_wrong, wrong),
    );
    let learned = personal.learned();
    eprintln!("覚えた語 {}、{} バイト", learned.lines().count(), learned.len());

    let grade = |miss: Option<Miss>| miss.map_or("Exact".into(), |m| format!("{m:?}"));
    for (b, a) in before.iter().zip(&after).filter(|(b, a)| b.output != a.output) {
        let expected = b.case.expected.join("\t");
        println!("{}\t{}\t{}\t{}\t{expected}", b.output, grade(b.miss), a.output, grade(a.miss));
    }
    Ok(())
}

/// 集計を標準エラー出力に、1 件ごとの「読み、変換結果、違いの種類、正解」を標準出力に書く。
fn report<D: Dictionary + Sync>(dict: &D, method: Method, files: &[&str]) -> io::Result<()> {
    eprintln!(
        "データ\t完全一致\t文字F\tかなの違い\tかなのまま\t余計な漢字\t別の漢字\t語/字\t連接/字\t最大語数\t語ブロック/件\t最大"
    );
    for file in files {
        let cases = load_cases(Path::new(file))?;
        let (score, outputs) = evaluate(dict, &cases, method);
        for (case, (output, miss)) in cases.iter().zip(outputs) {
            let miss = miss.map_or("Exact".into(), |m| format!("{m:?}"));
            println!("{}\t{output}\t{miss}\t{}", case.reading, case.expected.join("\t"));
        }
        let percent = |n: usize| 100.0 * n as f64 / score.cases as f64;
        let per_char = |n: usize| n as f64 / score.reading_chars as f64;
        let mut row = format!("{file}\t{:.1}\t{:.2}", percent(score.exact), 100.0 * score.char_f());
        score.misses.iter().for_each(|&n| row += &format!("\t{:.1}", percent(n)));
        eprintln!(
            "{row}\t{:.0}\t{:.0}\t{}\t{:.0}\t{}",
            per_char(score.words),
            per_char(score.connections),
            score.most_words,
            score.blocks as f64 / score.cases as f64,
            score.most_blocks,
        );
    }
    Ok(())
}

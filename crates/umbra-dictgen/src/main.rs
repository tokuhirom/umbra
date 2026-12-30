use std::path::Path;
use std::process::ExitCode;
use std::{env, fs, io};

use umbra_dictgen::classes::{Classes, cluster};
use umbra_dictgen::eval::{Method, evaluate, load_cases, parallel};
use umbra_dictgen::heuristic::{SEGMENT_COST, Unigram};
use umbra_dictgen::image::{Image, Section, build};
use umbra_dictgen::select::{composable, rank};
use umbra_dictgen::source::{Matrix, Source};
use umbra_ime::Dictionary;

const USAGE: &str = "\
使い方:
  umbra-dictgen build <Mozc の dictionary_oss> <出力先> <上限バイト数:組の数>...
  umbra-dictgen eval <辞書> <方式> <評価 TSV>...

build は条件ごとに <出力先>/<上限バイト数>-<組の数>.umd を作る。
eval の <辞書> に Mozc の dictionary_oss を渡すと、縮める前の質を測る。
方式:
  lattice    最小コスト法
  open<差>   最小コスト法。次点とのコスト差がこれより小さい語はひらがなに開く
  onebit     最小コスト法。連接コストを、つながるかどうかの 1 ビットに減らす
  fewest     文節数最小法 (onebit と同じ 1 ビットだけを使う)
  longest<N> N 文節最長一致法 (同上)";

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

/// 方式と、連接コストを 1 ビットに減らすなら文節 1 つごとに足すコスト。
fn parse_method(s: &str) -> Option<(Method, Option<i16>)> {
    Some(match s {
        "lattice" => (Method::Lattice, None),
        "onebit" => (Method::Lattice, Some(0)),
        "fewest" => (Method::Lattice, Some(SEGMENT_COST)),
        _ => match s.strip_prefix("open") {
            Some(margin) => (Method::Open(margin.parse().ok()?), None),
            None => {
                let n = s.strip_prefix("longest")?.parse().ok()?;
                (Method::Longest((1..=9).contains(&n).then_some(n)?), Some(0))
            }
        },
    })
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
        let classes = cluster(&source.matrix, classes, source.unknown_id);
        fit(&source, &classes, &order, budget)
    });
    println!("辞書\t語数\t合計\t読み\t語\t連接\t語の並び以外");
    for (&(budget, classes), (words, bytes)) in plan.iter().zip(images) {
        let name = format!("{budget}-{classes}.umd");
        let Some(image) = Image::new(bytes) else {
            println!("{name}\t収まらない");
            continue;
        };
        let size = |s: &[Section]| s.iter().map(|&s| image.section(s).len()).sum::<usize>();
        println!(
            "{name}\t{words}\t{}\t{}\t{}\t{}\t{}",
            image.bytes().len(),
            size(&[
                Section::Louds,
                Section::LoudsIndex,
                Section::Labels,
                Section::Ends,
                Section::EndsIndex,
                Section::Alphabet
            ]),
            size(&[Section::Words, Section::WordsIndex, Section::Chars, Section::Pairs]),
            size(&[Section::Matrix]),
            image.bytes().len() - size(&[Section::Words]),
        );
        fs::write(out.join(name), image.bytes())?;
    }
    Ok(())
}

fn eval(dict: &Path, (method, one_bit): (Method, Option<i16>), files: &[&str]) -> io::Result<()> {
    if dict.is_dir() {
        let source = Source::load(dict)?;
        let matrix = source.matrix.clone();
        return eval_with(source, &matrix, method, one_bit, files);
    }
    let image = Image::new(fs::read(dict)?)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "辞書の形式が違う"))?;
    let matrix = image.matrix();
    eval_with(image, &matrix, method, one_bit, files)
}

fn eval_with<D: Dictionary + Sync>(
    dict: D,
    matrix: &Matrix,
    method: Method,
    one_bit: Option<i16>,
    files: &[&str],
) -> io::Result<()> {
    match one_bit {
        Some(cost) => report(&Unigram::new(dict, matrix, cost), method, files),
        None => report(&dict, method, files),
    }
}

/// 集計を標準エラー出力に、1 件ごとの「読み、変換結果、違いの種類、正解」を標準出力に書く。
fn report<D: Dictionary + Sync>(dict: &D, method: Method, files: &[&str]) -> io::Result<()> {
    eprintln!(
        "データ\t完全一致\t文字F\tかなの違い\tかなのまま\t余計な漢字\t別の漢字\t語/字\t連接/字\t最大語数\t語ブロック/件\t最大\t索引ブロック/件"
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
            "{row}\t{:.0}\t{:.0}\t{}\t{:.0}\t{}\t{:.0}",
            per_char(score.words),
            per_char(score.connections),
            score.most_words,
            score.blocks[0] as f64 / score.cases as f64,
            score.most_blocks,
            score.blocks[1] as f64 / score.cases as f64,
        );
    }
    Ok(())
}

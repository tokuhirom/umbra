//! 連接コスト表の圧縮。つながり方の似た文脈 ID をまとめて行と列を減らす。

use crate::eval::parallel;
use crate::source::Matrix;

/// 文脈 ID から組への対応と、組どうしの連接コスト。
#[derive(Debug, Clone)]
pub struct Classes {
    pub left: Vec<u16>,
    pub right: Vec<u16>,
    pub matrix: Matrix,
}

/// 組の番号 0 は常に文頭・文末 (文脈 ID 0) だけの組になる。`unknown_id` の組は左右とも同じ番号になる。
/// `apart` の ID はほかとまとめず、`count` とは別に 1 つずつ組を作る。
pub fn cluster(matrix: &Matrix, count: usize, unknown_id: u16, apart: &[u16]) -> Classes {
    let (rows, columns) = (matrix.rights(), matrix.lefts);
    if count >= rows.max(columns) {
        return Classes {
            left: (0..columns as u16).collect(),
            right: (0..rows as u16).collect(),
            matrix: matrix.clone(),
        };
    }
    // まれな ID も形が崩れないように、平方根でならして下限を付ける
    let soften = |w: Vec<f64>| w.iter().map(|w| (w.sqrt() + 1e-3) as f32).collect::<Vec<f32>>();
    let (row_share, column_share) = shares(matrix);
    let (row_weight, column_weight) = (soften(row_share), soften(column_share));

    let by_row: Vec<Vec<f32>> = (0..rows)
        .map(|r| (0..columns).map(|c| f32::from(matrix.get(r as u16, c as u16))).collect())
        .collect();
    let by_column: Vec<Vec<f32>> =
        (0..columns).map(|c| by_row.iter().map(|row| row[c]).collect()).collect();
    let mut right = kmeans(&by_row, &row_weight, &column_weight, count);
    let mut left = kmeans(&by_column, &column_weight, &row_weight, count);
    for class in [&mut left, &mut right] {
        // `Dictionary::unknown` が返す ID は 1 つなので、未知語の組を 1 番にそろえる
        let unknown = class[usize::from(unknown_id)];
        for k in class.iter_mut() {
            *k = if *k == unknown {
                1
            } else if *k == 1 {
                unknown
            } else {
                *k
            };
        }
        let next = *class.iter().max().unwrap() + 1;
        for (&id, k) in apart.iter().zip(next..) {
            class[usize::from(id)] = k;
        }
    }

    let lefts = usize::from(*left.iter().max().unwrap()) + 1;
    let rights = usize::from(*right.iter().max().unwrap()) + 1;
    let mut sum = vec![(0f64, 0f64); lefts * rights];
    for r in 0..rows {
        for c in 0..columns {
            let weight = f64::from(row_weight[r]) * f64::from(column_weight[c]);
            let cell = &mut sum[usize::from(right[r]) * lefts + usize::from(left[c])];
            cell.0 += weight * f64::from(by_row[r][c]);
            cell.1 += weight;
        }
    }
    let costs = sum.iter().map(|&(s, w)| (s / w.max(f64::MIN_POSITIVE)).round() as i16).collect();
    Classes { left, right, matrix: Matrix { lefts, costs } }
}

/// 前の語、次の語として、文脈 ID がそれぞれ現れる割合。
/// 連接コストを確率に戻し、文を長くたどって求める。
pub fn shares(matrix: &Matrix) -> (Vec<f64>, Vec<f64>) {
    let (rows, columns) = (matrix.rights(), matrix.lefts);
    let p: Vec<f64> = matrix.costs.iter().map(|&c| (-f64::from(c) / 500.0).exp()).collect();
    let step = |from: &[f64]| {
        let mut to = vec![0f64; columns];
        for (row, &w) in p.chunks(columns).zip(from) {
            for (t, p) in to.iter_mut().zip(row) {
                *t += w * p;
            }
        }
        let total: f64 = to.iter().sum();
        to.iter_mut().for_each(|t| *t /= total);
        to
    };
    let mut share = vec![1.0 / rows as f64; rows];
    if rows == columns {
        for _ in 0..30 {
            share = step(&share);
        }
    }
    let next = step(&share);
    (share, next)
}

/// 距離をほぼ保ったまま次元を減らす (乱数による射影)。乱数は固定なので結果は毎回同じ。
fn project(points: &[Vec<f32>], axis: &[f32]) -> Vec<Vec<f32>> {
    const DIMENSIONS: usize = 256;
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let scale: Vec<Vec<f32>> = axis
        .iter()
        .map(|w| {
            (0..DIMENSIONS)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    if state >> 63 == 0 { w.sqrt() } else { -w.sqrt() }
                })
                .collect()
        })
        .collect();
    parallel(points, |point| {
        let mut out = vec![0f32; DIMENSIONS];
        for (x, row) in point.iter().zip(&scale) {
            for (o, s) in out.iter_mut().zip(row) {
                *o += x * s;
            }
        }
        out
    })
}

fn kmeans(points: &[Vec<f32>], weight: &[f32], axis: &[f32], count: usize) -> Vec<u16> {
    let points = &project(points, axis);
    let distance = |a: &[f32], b: &[f32]| -> f32 {
        let mut lanes = [0f32; 8];
        for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
            for i in 0..8 {
                let d = a[i] - b[i];
                lanes[i] += d * d;
            }
        }
        lanes.iter().sum()
    };
    let ids: Vec<usize> = (0..points.len()).collect();

    // 今の中心から最も外れた (重みも大きい) 点を順に中心にする
    let mut centers = vec![points[0].clone()];
    let mut nearest = vec![(f32::INFINITY, 0usize); points.len()];
    loop {
        let k = centers.len() - 1;
        let d = parallel(&ids, |&i| distance(&points[i], &centers[k]));
        for (n, d) in nearest.iter_mut().zip(d) {
            if d < n.0 {
                *n = (d, k);
            }
        }
        let far = (1..points.len())
            .max_by(|&a, &b| (nearest[a].0 * weight[a]).total_cmp(&(nearest[b].0 * weight[b])));
        match far {
            Some(i) if centers.len() < count && nearest[i].0 > 0.0 => {
                centers.push(points[i].clone());
            }
            _ => break,
        }
    }

    let mut assigned: Vec<usize> = nearest.iter().map(|n| n.1).collect();
    for _ in 0..12 {
        let mut total = vec![0f32; centers.len()];
        for c in &mut centers {
            c.fill(0.0);
        }
        for (i, &k) in assigned.iter().enumerate() {
            total[k] += weight[i];
            for (c, p) in centers[k].iter_mut().zip(&points[i]) {
                *c += p * weight[i];
            }
        }
        for (c, t) in centers.iter_mut().zip(&total) {
            c.iter_mut().for_each(|c| *c /= t.max(f32::MIN_POSITIVE));
        }
        let next = parallel(&ids, |&i| {
            // 文頭・文末は単独の組に保つ
            if i == 0 || centers.len() == 1 {
                return 0;
            }
            (1..centers.len())
                .filter(|&k| total[k] > 0.0)
                .map(|k| (distance(&points[i], &centers[k]), k))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map_or(0, |(_, k)| k)
        });
        if next == assigned {
            break;
        }
        assigned = next;
    }

    // 空になった組を詰める
    let mut number = vec![None; centers.len()];
    let mut used = 0;
    assigned
        .iter()
        .map(|&k| {
            *number[k].get_or_insert_with(|| {
                used += 1;
                used - 1
            })
        })
        .collect()
}

//! 自信のない語をひらがなに開く最小コスト法。
//!
//! 語ごとに「その語を使わない経路のうち最良のもの」とのコスト差を求め、差が小さければ
//! 変換せずに読みのまま残す。前向きと後ろ向きの 2 回の走査で求まる。

use umbra_ime::Dictionary;

struct Node {
    start: usize,
    end: usize,
    surface: String,
    left: u16,
    right: u16,
    cost: i32,
    /// 文頭からこの語まで / この語の後ろから文末までの最小コスト。
    before: i32,
    after: i32,
    prev: Option<usize>,
}

pub fn convert<D: Dictionary>(dict: &D, input: &str, margin: i32) -> String {
    let mut nodes: Vec<Node> = Vec::new();
    let mut starts = vec![Vec::new(); input.len() + 1];
    let mut ends = vec![Vec::new(); input.len() + 1];
    let link = |right: u16, left: u16| i32::from(dict.connection_cost(right, left));

    for (start, c) in input.char_indices() {
        let mut add = |len: usize, surface: &str, left: u16, right: u16, cost: i16| {
            let cost = i32::from(cost);
            let (before, prev) = if start == 0 {
                (link(D::BOUNDARY_ID, left), None)
            } else {
                // 未知語が全位置を埋めるので、必ず直前の語がある
                ends[start]
                    .iter()
                    .map(|&p: &usize| (nodes[p].before + link(nodes[p].right, left), Some(p)))
                    .min()
                    .unwrap()
            };
            let end = start + len;
            starts[start].push(nodes.len());
            ends[end].push(nodes.len());
            nodes.push(Node {
                start,
                end,
                surface: surface.to_string(),
                left,
                right,
                cost,
                before: before + cost,
                after: 0,
                prev,
            });
        };
        dict.common_prefixes(&input[start..], &mut |len, w| {
            add(len, w.surface, w.left_id, w.right_id, w.cost);
        });
        let (id, cost) = dict.unknown();
        add(c.len_utf8(), c.encode_utf8(&mut [0; 4]), id, id, cost);
    }

    for i in (0..nodes.len()).rev() {
        let (end, right) = (nodes[i].end, nodes[i].right);
        nodes[i].after = if end == input.len() {
            link(right, D::BOUNDARY_ID)
        } else {
            starts[end]
                .iter()
                .map(|&n| link(right, nodes[n].left) + nodes[n].cost + nodes[n].after)
                .min()
                .unwrap()
        };
    }

    let last = ends[input.len()].iter().copied().min_by_key(|&i| nodes[i].before + nodes[i].after);
    let mut path = Vec::new();
    let mut at = last;
    while let Some(i) = at {
        path.push(i);
        at = nodes[i].prev;
    }
    path.reverse();
    let Some(best) = last.map(|i| nodes[i].before + nodes[i].after) else { return String::new() };

    path.iter()
        .map(|&i| {
            let word = &nodes[i];
            let reading = &input[word.start..word.end];
            let doubtful = nodes.iter().any(|other| {
                other.start < word.end
                    && word.start < other.end
                    && other.before + other.after - best < margin
                    && !same_text(word, other)
            });
            if doubtful && word.surface != reading { reading } else { &word.surface }
        })
        .collect()
}

/// 区切りが違うだけで、同じ表記になる語どうしか。
fn same_text(a: &Node, b: &Node) -> bool {
    a.start <= b.start && b.end <= a.end && a.surface.contains(&b.surface)
        || b.start <= a.start && a.end <= b.end && b.surface.contains(&a.surface)
}

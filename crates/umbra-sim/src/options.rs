//! 変換方式と辞書の選択。実機で試し比べる組み合わせを PC でも動かす。

use std::fmt;
use std::path::PathBuf;

use umbra_ime::image::{BLOCK_LEN, BlockCache, BlockReader, ImageDictionary, index_len};
use umbra_ime::mock::MockDictionary;
use umbra_ime::{Converter, Dictionary, LatticeConverter, LongestMatchConverter};

use crate::work::{Meter, MeteredDictionary, MeteredWords};

/// SD から読んだブロックを RAM に残す数 (16KB)。
const CACHED_BLOCKS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// 最小コスト法。値は、ひらがなに開くコスト差 (0 なら開かない)。
    Lattice(i32),
    /// N 文節最長一致法。
    Longest(usize),
}

impl Default for Method {
    fn default() -> Self {
        Self::Lattice(0)
    }
}

impl Method {
    pub fn parse(s: &str) -> Option<Self> {
        if s == "lattice" {
            return Some(Self::default());
        }
        if let Some(margin) = s.strip_prefix("open") {
            return margin.parse().ok().map(Self::Lattice);
        }
        let n = s.strip_prefix("longest")?.parse().ok()?;
        (1..=9).contains(&n).then_some(Self::Longest(n))
    }

    /// `dict` を使う変換器を作る。
    pub fn with<D: Dictionary + 'static>(self, dict: D) -> Box<dyn Converter> {
        match self {
            Self::Lattice(margin) => Box::new(LatticeConverter::new(dict).with_open_margin(margin)),
            Self::Longest(n) => Box::new(LongestMatchConverter::new(dict, n)),
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Lattice(0) => f.write_str("lattice"),
            Self::Lattice(margin) => write!(f, "open{margin}"),
            Self::Longest(n) => write!(f, "longest{n}"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// 切り替えて使う変換方式。空なら最小コスト法だけ。
    pub methods: Vec<Method>,
    /// 切り替えて使う辞書。空ならモック。
    pub dicts: Vec<PathBuf>,
    /// 語の並びを SD から読むものとする。
    pub on_card: bool,
}

impl Options {
    /// 辞書を読み込む。最初の辞書と方式が選ばれた状態になる。
    pub fn load(&self) -> Result<Converters, String> {
        if self.dicts.is_empty() && self.on_card {
            return Err("--sd には --dict が必要です".into());
        }
        let mut dicts = Vec::new();
        for path in &self.dicts {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let fail = |e: &str| format!("{}: {e}", path.display());
            let bytes = std::fs::read(path).map_err(|e| fail(&e.to_string()))?;
            let source = Source::image(bytes, self.on_card);
            dicts.push((name, source.ok_or_else(|| fail("辞書の形式が違います"))?));
        }
        if dicts.is_empty() {
            dicts.push(("モック".into(), Source::Mock));
        }
        let mut methods = self.methods.clone();
        if methods.is_empty() {
            methods.push(Method::default());
        }
        Ok(Converters { dicts, methods, dict: 0, method: 0, meter: Meter::default() })
    }
}

/// 読み込んだ辞書と変換方式の組み合わせ。動かしたまま切り替えられる。
pub struct Converters {
    dicts: Vec<(String, Source)>,
    methods: Vec<Method>,
    dict: usize,
    method: usize,
    meter: Meter,
}

impl Converters {
    pub fn next_method(&mut self) {
        self.method = (self.method + 1) % self.methods.len();
    }

    pub fn next_dict(&mut self) {
        self.dict = (self.dict + 1) % self.dicts.len();
    }

    /// いま選ばれている方式と辞書の名前。
    pub fn label(&self) -> String {
        format!("{} / {}", self.methods[self.method], self.dicts[self.dict].0)
    }

    pub fn meter(&self) -> &Meter {
        &self.meter
    }

    /// いま選ばれている変換器を作る。
    pub fn build(&self) -> Box<dyn Converter> {
        self.dicts[self.dict].1.converter(self.methods[self.method], &self.meter)
    }
}

/// 辞書とその置き場所。
#[derive(Debug, Clone, Copy)]
pub enum Source {
    Mock,
    Image {
        /// 実機の Flash と同じく、終了まで置いたままにする。
        bytes: &'static [u8],
        /// 語の並びを SD カードから読むものとして数えるか。索引は Flash に置く。
        on_card: bool,
    },
}

impl Source {
    /// 辞書の形式でなければ `None`。
    pub fn image(bytes: Vec<u8>, on_card: bool) -> Option<Self> {
        ImageDictionary::from_bytes(&bytes)?;
        Some(Self::Image { bytes: bytes.leak(), on_card })
    }

    /// 変換器を作る。引いた量は `meter` に残る。SD のキャッシュは空から始まる。
    pub fn converter(self, method: Method, meter: &Meter) -> Box<dyn Converter> {
        const CHECKED: &str = "読み込むときに確かめた";
        let Self::Image { bytes, on_card } = self else {
            return method.with(MeteredDictionary { dict: MockDictionary, meter: meter.clone() });
        };
        let (index, words) = bytes.split_at(index_len(bytes).expect(CHECKED));
        let meter = meter.clone();
        if on_card {
            let card = Card { words, meter: meter.clone() };
            let words = BlockCache::<_, CACHED_BLOCKS>::new(card);
            let words = MeteredWords::card(words, meter.clone());
            let dict = ImageDictionary::new(index, words).expect(CHECKED);
            method.with(MeteredDictionary { dict, meter })
        } else {
            let words = MeteredWords::flash(words, meter.clone());
            let dict = ImageDictionary::new(index, words).expect(CHECKED);
            method.with(MeteredDictionary { dict, meter })
        }
    }
}

/// SD カードの代わり。読んだ回数を数える。
struct Card {
    words: &'static [u8],
    meter: Meter,
}

impl BlockReader for Card {
    fn read(&mut self, block: u32, buf: &mut [u8; BLOCK_LEN]) -> bool {
        self.meter.sd(1, 0);
        let rest = self.words.get(block as usize * BLOCK_LEN..).unwrap_or_default();
        // 最後のブロックは途中で終わる
        let len = rest.len().min(BLOCK_LEN);
        buf[..len].copy_from_slice(&rest[..len]);
        len > 0
    }
}

//! 変換方式と辞書の選択。実機で試し比べる組み合わせを PC でも動かす。

use std::cell::Cell;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use umbra_ime::image::{
    BLOCK_LEN, BlockCache, BlockReader, HEADER_LEN, ImageDictionary, index_len,
};
use umbra_ime::mock::MockDictionary;
use umbra_ime::{Converter, Dictionary, LatticeConverter, LongestMatchConverter};

/// SD を読んだ回数。
type Reads = Rc<Cell<usize>>;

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
    /// 語の並びを SD から読むなら、1 ブロックにかかる時間。
    pub sd_delay: Option<Duration>,
}

impl Options {
    /// 辞書を読み込む。最初の辞書と方式が選ばれた状態になる。
    pub fn load(&self) -> Result<Converters, String> {
        if self.dicts.is_empty() && self.sd_delay.is_some() {
            return Err("--sd には --dict が必要です".into());
        }
        let mut dicts = Vec::new();
        for path in &self.dicts {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            dicts.push((name, Source::load(path, self.sd_delay)?));
        }
        if dicts.is_empty() {
            dicts.push(("モック".into(), Source::Mock));
        }
        let mut methods = self.methods.clone();
        if methods.is_empty() {
            methods.push(Method::default());
        }
        Ok(Converters { dicts, methods, dict: 0, method: 0, reads: Reads::default() })
    }
}

/// 読み込んだ辞書と変換方式の組み合わせ。動かしたまま切り替えられる。
pub struct Converters {
    dicts: Vec<(String, Source)>,
    methods: Vec<Method>,
    dict: usize,
    method: usize,
    reads: Reads,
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

    /// 前回呼んでから SD を読んだ回数。
    pub fn take_reads(&self) -> usize {
        self.reads.take()
    }

    /// いま選ばれている変換器を作る。SD のキャッシュは空から始まる。
    pub fn build(&self) -> Box<dyn Converter> {
        let method = self.methods[self.method];
        match &self.dicts[self.dict].1 {
            Source::Mock => method.with(MockDictionary),
            Source::Flash(bytes) => {
                method.with(ImageDictionary::from_bytes(bytes).expect("読み込むときに確かめた"))
            }
            Source::Card { index, file, delay } => {
                let (file, reads) = (file.clone(), self.reads.clone());
                let card = Card { file, start: index.len() as u64, delay: *delay, reads };
                let words = BlockCache::<_, CACHED_BLOCKS>::new(card);
                method.with(ImageDictionary::new(index, words).expect("読み込むときに確かめた"))
            }
        }
    }
}

/// 辞書の置き場所。実機の Flash と同じく、読み込んだものは終了まで置いたままにする。
enum Source {
    Mock,
    Flash(&'static [u8]),
    /// 索引は Flash、語の並びは SD。
    Card {
        index: &'static [u8],
        file: Rc<File>,
        delay: Duration,
    },
}

impl Source {
    fn load(path: &Path, sd_delay: Option<Duration>) -> Result<Self, String> {
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        let format = || format!("{}: 辞書の形式が違います", path.display());

        let mut file = File::open(path).map_err(fail)?;
        let Some(delay) = sd_delay else {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(fail)?;
            let bytes = bytes.leak();
            ImageDictionary::from_bytes(bytes).ok_or_else(format)?;
            return Ok(Self::Flash(bytes));
        };
        let mut index = vec![0; HEADER_LEN];
        file.read_exact(&mut index).map_err(|_| format())?;
        let len = index_len(&index).ok_or_else(format)?;
        let size = file.metadata().map_err(fail)?.len();
        if len < HEADER_LEN || len as u64 > size {
            return Err(format());
        }
        index.resize(len, 0);
        file.read_exact(&mut index[HEADER_LEN..]).map_err(fail)?;
        let index = index.leak();
        let file = Rc::new(file);
        // 語の並びの先頭を読んで、索引と組になっていることを確かめる
        let reads = Reads::default();
        let card = Card { file: file.clone(), start: len as u64, delay: Duration::ZERO, reads };
        ImageDictionary::new(index, BlockCache::<_, 1>::new(card)).ok_or_else(format)?;
        Ok(Self::Card { index, file, delay })
    }
}

/// SD カードの代わりに、待ち時間を入れてファイルを読む。
struct Card {
    file: Rc<File>,
    /// 語の並びの開始位置。
    start: u64,
    delay: Duration,
    reads: Reads,
}

impl BlockReader for Card {
    fn read(&mut self, block: u32, buf: &mut [u8; BLOCK_LEN]) -> bool {
        thread::sleep(self.delay);
        self.reads.set(self.reads.get() + 1);
        let at = self.start + u64::from(block) * BLOCK_LEN as u64;
        if (&*self.file).seek(SeekFrom::Start(at)).is_err() {
            return false;
        }
        let mut filled = 0;
        while filled < BLOCK_LEN {
            match (&*self.file).read(&mut buf[filled..]) {
                // 最後のブロックは途中で終わる
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => return false,
            }
        }
        filled > 0
    }
}

//! 変換方式と辞書の選択。実機で試し比べる組み合わせを PC でも動かす。

use std::cell::Cell;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use umbra_ime::image::{
    BLOCK_LEN, BlockCache, BlockReader, HEADER_LEN, ImageDictionary, index_len,
};
use umbra_ime::mock::MockDictionary;
use umbra_ime::{Converter, Dictionary, LatticeConverter, LongestMatchConverter};

/// SD を読んだ回数。
pub type Reads = Rc<Cell<usize>>;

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

    fn with<D: Dictionary + 'static>(self, dict: D) -> Box<dyn Converter> {
        match self {
            Self::Lattice(margin) => Box::new(LatticeConverter::new(dict).with_open_margin(margin)),
            Self::Longest(n) => Box::new(LongestMatchConverter::new(dict, n)),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub method: Method,
    pub dict: Option<PathBuf>,
    /// 語の並びを SD から読むなら、1 ブロックにかかる時間。
    pub sd_delay: Option<Duration>,
}

impl Options {
    /// 変換器と、SD を読んだ回数を返す。
    pub fn converter(&self) -> Result<(Box<dyn Converter>, Reads), String> {
        let reads = Rc::new(Cell::new(0));
        let Some(path) = &self.dict else {
            if self.sd_delay.is_some() {
                return Err("--sd には --dict が必要です".into());
            }
            return Ok((self.method.with(MockDictionary), reads));
        };
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        let format = || format!("{}: 辞書の形式が違います", path.display());

        let mut file = File::open(path).map_err(fail)?;
        let converter = match self.sd_delay {
            None => {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map_err(fail)?;
                // 実機の Flash と同じく、終了まで置いたままにする
                let dict = ImageDictionary::from_bytes(bytes.leak()).ok_or_else(format)?;
                self.method.with(dict)
            }
            Some(delay) => {
                let mut index = vec![0; HEADER_LEN];
                file.read_exact(&mut index).map_err(|_| format())?;
                let len = index_len(&index).ok_or_else(format)?;
                let size = file.metadata().map_err(fail)?.len();
                if len < HEADER_LEN || len as u64 > size {
                    return Err(format());
                }
                index.resize(len, 0);
                file.read_exact(&mut index[HEADER_LEN..]).map_err(fail)?;
                let card = Card { file, start: len as u64, delay, reads: reads.clone() };
                let words = BlockCache::<_, CACHED_BLOCKS>::new(card);
                self.method.with(ImageDictionary::new(index.leak(), words).ok_or_else(format)?)
            }
        };
        Ok((converter, reads))
    }
}

/// SD カードの代わりに、待ち時間を入れてファイルを読む。
struct Card {
    file: File,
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
        if self.file.seek(SeekFrom::Start(at)).is_err() {
            return false;
        }
        let mut filled = 0;
        while filled < BLOCK_LEN {
            match self.file.read(&mut buf[filled..]) {
                // 最後のブロックは途中で終わる
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => return false,
            }
        }
        filled > 0
    }
}

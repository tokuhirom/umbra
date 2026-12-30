//! 16 ドットのビットマップフォント。

/// 字の高さ。半角は 8 ドット、全角は 16 ドットの幅になる。
pub const GLYPH_HEIGHT: usize = 16;

const MAGIC: &[u8; 4] = b"UMF1";
const HEADER_LEN: usize = 8;

/// 1 文字ぶんの形。上の行から並び、左端が最上位ビット。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph<'a> {
    /// 1 行 1 バイト。
    Half(&'a [u8]),
    /// 1 行 2 バイト (ビッグエンディアン)。
    Full(&'a [u8]),
}

impl Glyph<'_> {
    /// `y` 行目を 16 ドットぶんのビットで返す。半角は左の 8 ドットに入る。
    pub fn row(&self, y: usize) -> u16 {
        match self {
            Self::Half(bits) => u16::from(bits[y]) << 8,
            Self::Full(bits) => u16::from_be_bytes([bits[y * 2], bits[y * 2 + 1]]),
        }
    }
}

/// `tools/build-font.py` で作ったフォント。
///
/// 数値はリトルエンディアン。`UMF1`、半角の字数 (u16)、全角の字数 (u16) に続けて、
/// 半角の符号位置 (u16、昇順)、全角の符号位置、半角の形、全角の形が並ぶ。
#[derive(Debug, Clone, Copy)]
pub struct Font<'a> {
    half: Table<'a>,
    full: Table<'a>,
}

#[derive(Debug, Clone, Copy)]
struct Table<'a> {
    codes: &'a [u8],
    glyphs: &'a [u8],
}

impl<'a> Table<'a> {
    fn find(&self, c: char, glyph_len: usize) -> Option<&'a [u8]> {
        let code = u16::try_from(u32::from(c)).ok()?;
        let (codes, _) = self.codes.as_chunks::<2>();
        let i = codes.binary_search_by_key(&code, |b| u16::from_le_bytes(*b)).ok()?;
        self.glyphs.get(i * glyph_len..(i + 1) * glyph_len)
    }
}

impl<'a> Font<'a> {
    /// 形式が違うか、長さが合わなければ `None`。
    pub fn from_bytes(bytes: &'a [u8]) -> Option<Self> {
        let (header, rest) = bytes.split_at_checked(HEADER_LEN)?;
        if &header[..4] != MAGIC {
            return None;
        }
        let half = usize::from(u16::from_le_bytes([header[4], header[5]]));
        let full = usize::from(u16::from_le_bytes([header[6], header[7]]));
        let (half_codes, rest) = rest.split_at_checked(half * 2)?;
        let (full_codes, rest) = rest.split_at_checked(full * 2)?;
        let (half_glyphs, full_glyphs) = rest.split_at_checked(half * GLYPH_HEIGHT)?;
        (full_glyphs.len() == full * GLYPH_HEIGHT * 2).then_some(Self {
            half: Table { codes: half_codes, glyphs: half_glyphs },
            full: Table { codes: full_codes, glyphs: full_glyphs },
        })
    }

    /// 入っていない字は `None`。
    pub fn glyph(&self, c: char) -> Option<Glyph<'a>> {
        self.half
            .find(c, GLYPH_HEIGHT)
            .map(Glyph::Half)
            .or_else(|| self.full.find(c, GLYPH_HEIGHT * 2).map(Glyph::Full))
    }
}

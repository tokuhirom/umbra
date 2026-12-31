//! ファイル名とパス。パスは `/` 区切りで、保管フォルダの直下なら名前だけになる。

use alloc::format;
use alloc::string::String;

/// 新しく付ける名前の長さの上限 (文字)。3 バイトの文字だけでも、どのファイルシステムの上限にも届かない。
const MAX_NAME_CHARS: usize = 60;
/// FAT で使えない文字と、Obsidian のリンクが壊れる文字。
const FORBIDDEN: &str = "\\/:*?\"<>|#^[]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Forbidden(char),
    LeadingDot,
    TooLong,
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// 拡張子を除いたファイル名。
pub fn stem(path: &str) -> &str {
    split_extension(file_name(path)).0
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.into() } else { format!("{dir}/{name}") }
}

/// 一覧に出す文章のファイルか。
pub(crate) fn is_text(name: &str) -> bool {
    split_extension(name).1.is_some()
}

/// 名前と、`.md` か `.txt` の拡張子に分ける。
pub(crate) fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, e)) if e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("txt") => {
            (stem, Some(e))
        }
        _ => (name, None),
    }
}

/// 打たれた名前を確かめ、拡張子がなければ `.md` を付ける。空なら空のまま返す。
pub(crate) fn normalize(input: &str) -> Result<String, NameError> {
    let name = input.trim();
    if let Some(c) = name.chars().find(|&c| c.is_control() || FORBIDDEN.contains(c)) {
        return Err(NameError::Forbidden(c));
    }
    if name.starts_with('.') {
        return Err(NameError::LeadingDot);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NameError::TooLong);
    }
    Ok(if name.is_empty() || is_text(name) { name.into() } else { format!("{name}.md") })
}

/// `path` の新しいパス。拡張子を打たなければ、元のものを付ける。
pub(crate) fn renamed(path: &str, input: &str) -> Result<String, NameError> {
    let extension = split_extension(file_name(path)).1;
    let name = match extension {
        Some(extension) if !is_text(input.trim()) => format!("{}.{extension}", input.trim()),
        _ => input.into(),
    };
    Ok(join(parent(path), &normalize(&name)?))
}

/// `memo.md` から `memo 2.md` のような名前を作る。
pub(crate) fn numbered(path: &str, number: usize) -> String {
    match split_extension(path) {
        (stem, Some(extension)) => format!("{stem} {number}.{extension}"),
        (stem, None) => format!("{stem} {number}"),
    }
}

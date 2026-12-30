use alloc::string::String;
use alloc::vec::Vec;

use umbra_hal::Storage;

const CHUNK: usize = 512;
/// これより長い行は飛ばす。大きなファイルを置かれても、RAM を使いすぎないようにする。
const MAX_LINE: usize = 1024;

/// ファイルを少しずつ読み、1 行ずつ `each` に渡す。偽を返したらそこで終える。
///
/// ファイルがなければ何もしない。UTF-8 でない行は飛ばす。
pub fn read_lines<S: Storage>(
    storage: &mut S,
    path: &str,
    each: &mut dyn FnMut(&str) -> bool,
) -> Result<(), S::Error> {
    if storage.stat(path)?.is_none() {
        return Ok(());
    }
    let mut chunk = [0; CHUNK];
    let mut line = Vec::new();
    let mut too_long = false;
    let mut offset = 0;
    loop {
        let len = storage.read(path, offset, &mut chunk)?;
        offset += len as u64;
        // ファイルの終わりも行の終わりとして扱う
        let bytes = if len == 0 { &b"\n"[..] } else { &chunk[..len] };
        for &byte in bytes {
            if byte != b'\n' {
                too_long |= line.len() == MAX_LINE;
                if !too_long {
                    line.push(byte);
                }
                continue;
            }
            let text = core::str::from_utf8(&line).ok().filter(|_| !too_long);
            if text.is_some_and(|text| !each(text)) {
                return Ok(());
            }
            line.clear();
            too_long = false;
        }
        if len == 0 {
            return Ok(());
        }
    }
}

/// `line` を最後の行として足す。ファイルがなければ作る。
pub fn append_line<S: Storage>(storage: &mut S, path: &str, line: &str) -> Result<(), S::Error> {
    let len = storage.stat(path)?.map_or(0, |stat| stat.len);
    let mut text = String::new();
    if let Some(last) = len.checked_sub(1) {
        let mut byte = [0];
        storage.read(path, last, &mut byte)?;
        // 手で直したファイルは、改行で終わっていないことがある
        if byte != *b"\n" {
            text.push('\n');
        }
    }
    text.push_str(line);
    text.push('\n');
    if len == 0 {
        storage.replace(path, &[text.as_bytes()])
    } else {
        storage.append(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use super::*;
    use crate::MemoryStorage;

    fn lines(text: &str) -> Vec<String> {
        let mut storage = MemoryStorage::default();
        storage.put("a", text);
        let mut lines = Vec::new();
        read_lines(&mut storage, "a", &mut |line| {
            lines.push(line.to_string());
            lines.len() < 3
        })
        .unwrap();
        lines
    }

    #[test]
    fn reads_lines_across_chunks_and_skips_long_ones() {
        let long = "あ".repeat(200);
        assert_eq!(lines(&(long.clone() + "\n" + &long)), [long.clone(), long]);
        assert_eq!(lines(&("い\n".to_string() + &"う".repeat(2000) + "\nえ")), ["い", "え"]);
        assert_eq!(lines("1\n2\n3\n4\n"), ["1", "2", "3"]);
    }

    #[test]
    fn appends_after_a_missing_newline() {
        let mut storage = MemoryStorage::default();
        for line in ["1", "2"] {
            append_line(&mut storage, "d/a", line).unwrap();
        }
        assert_eq!(storage.get("d/a"), Some(&b"1\n2\n"[..]));
        storage.put("d/a", "1");
        append_line(&mut storage, "d/a", "2").unwrap();
        assert_eq!(storage.get("d/a"), Some(&b"1\n2\n"[..]));
    }
}

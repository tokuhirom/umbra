use umbra_hal::{Key, KeyEvent};

/// `watashi<space><s-right><enter>` のような文字列をキーイベント列にする。
///
/// `<...>` は特殊キーで、`s-` を付けると Shift との同時押し。`<` 自体は `<lt>`。
pub fn parse_script(script: &str) -> Result<Vec<KeyEvent>, String> {
    let mut events = Vec::new();
    let mut rest = script;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let end = rest.find('>').ok_or_else(|| format!("'>' がありません: {rest}"))?;
            events.push(parse_key(&rest[1..end])?);
            rest = &rest[end + 1..];
        } else {
            events.push(KeyEvent { key: Key::Char(c), shift: c.is_ascii_uppercase() });
            rest = &rest[c.len_utf8()..];
        }
    }
    Ok(events)
}

fn parse_key(name: &str) -> Result<KeyEvent, String> {
    let (shift, base) = match name.strip_prefix("s-") {
        Some(base) => (true, base),
        None => (false, name),
    };
    let key = match base {
        "space" => Key::Char(' '),
        "lt" => Key::Char('<'),
        "enter" => Key::Enter,
        "esc" => Key::Esc,
        "tab" => Key::Tab,
        "bs" => Key::Backspace,
        "del" => Key::Delete,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "f1" => Key::F(1),
        "f2" => Key::F(2),
        "f3" => Key::F(3),
        "f4" => Key::F(4),
        _ => return Err(format!("知らないキーです: <{name}>")),
    };
    Ok(KeyEvent { key, shift })
}

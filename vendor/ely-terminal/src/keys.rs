use gpui::Keystroke;

/// The bytes a key sends to the shell as xterm does, or none when the app keeps it or text input types it.
pub(crate) fn bytes(keystroke: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let held = &keystroke.modifiers;
    // macOS 行编辑习惯: Cmd 加方向键/退格在终端里按 readline 的语义发送控制字节.
    if held.platform {
        if held.control || held.alt {
            return None;
        }
        let sent = match keystroke.key.as_str() {
            "left" => "\x01",
            "right" => "\x05",
            "backspace" => "\x15",
            "delete" => "\x0b",
            _ => return None,
        };
        return Some(sent.as_bytes().to_vec());
    }
    let code = 1 + u8::from(held.shift) + 2 * u8::from(held.alt) + 4 * u8::from(held.control);
    let cursor = |end: char| match (code, app_cursor) {
        (1, true) => format!("\x1bO{end}"),
        (1, false) => format!("\x1b[{end}"),
        _ => format!("\x1b[1;{code}{end}"),
    };
    let tilde = |number: u8| match code {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{code}~"),
    };
    let function = |end: char| match code {
        1 => format!("\x1bO{end}"),
        _ => format!("\x1b[1;{code}{end}"),
    };
    let sent = match keystroke.key.as_str() {
        "enter" if held.alt => "\x1b\r".to_string(),
        "enter" => "\r".to_string(),
        "backspace" if held.control => "\x08".to_string(),
        "backspace" if held.alt => "\x1b\x7f".to_string(),
        "backspace" => "\x7f".to_string(),
        "tab" if held.shift => "\x1b[Z".to_string(),
        "tab" => "\t".to_string(),
        "escape" => "\x1b".to_string(),
        // Option 在 macOS 上按 Alt 处理 (US 布局的 Ghostty 默认): 左/右方向键按单词移动.
        "left" if held.alt && !held.control => "\x1bb".to_string(),
        "right" if held.alt && !held.control => "\x1bf".to_string(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        key if held.control => return control(key, held.alt),
        // Option 组合里剩下的可打印键: ESC 前缀 + 键位字符, 不再送 macOS 组出的特殊符号.
        key if held.alt => return alt(key, held.shift),
        // 文本输入负责普通字符; fn 修饰键不参与编码, 所以 fn+方向键就是方向键本身.
        _ => return None,
    };
    Some(sent.into_bytes())
}

/// Alt with a printable key: Escape and the character the key produces.
fn alt(key: &str, shift: bool) -> Option<Vec<u8>> {
    let mut sent = vec![0x1b];
    let character = match key {
        "space" => ' ',
        key => {
            let mut characters = key.chars();
            let character = characters.next()?;
            if characters.next().is_some() {
                return None;
            }
            if shift { character.to_ascii_uppercase() } else { character }
        }
    };
    let mut buffer = [0u8; 4];
    sent.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    Some(sent)
}

/// Ctrl with a letter or symbol: its control code, after Escape when Alt is held too.
fn control(key: &str, alt: bool) -> Option<Vec<u8>> {
    let code = match key {
        "space" | "@" | "2" => 0,
        "[" | "3" => 0x1b,
        "\\" | "4" => 0x1c,
        "]" | "5" => 0x1d,
        "^" | "6" => 0x1e,
        "_" | "-" | "7" => 0x1f,
        "?" | "8" => 0x7f,
        letter if letter.len() == 1 && letter.as_bytes()[0].is_ascii_lowercase() => letter.as_bytes()[0] - b'a' + 1,
        _ => return None,
    };
    Some(if alt { vec![0x1b, code] } else { vec![code] })
}

/// Pasted text as the shell takes it: bracketed when it asked, line ends as carriage returns.
pub(crate) fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(keys: &str, app_cursor: bool) -> Option<Vec<u8>> {
        bytes(
            &Keystroke::parse_with_os(keys, ely_core::typography::keys::os(ely_core::theme::Platform::current())).expect("a keystroke"),
            app_cursor,
        )
    }

    #[test]
    fn keys_send_what_xterm_sends() {
        assert_eq!(sent("enter", false), Some(b"\r".to_vec()));
        assert_eq!(sent("up", false), Some(b"\x1b[A".to_vec()));
        assert_eq!(sent("up", true), Some(b"\x1bOA".to_vec()), "application cursor keys");
        assert_eq!(sent("shift-up", true), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(sent("ctrl-c", false), Some(vec![3]));
        assert_eq!(sent("ctrl-alt-a", false), Some(vec![0x1b, 1]));
        assert_eq!(sent("ctrl-[", false), Some(vec![0x1b]));
        assert_eq!(sent("f5", false), Some(b"\x1b[15~".to_vec()));
        assert_eq!(sent("ctrl-delete", false), Some(b"\x1b[3;5~".to_vec()));
        assert_eq!(sent("shift-tab", false), Some(b"\x1b[Z".to_vec()));
    }

    #[test]
    fn option_acts_as_alt() {
        assert_eq!(sent("alt-b", false), Some(b"\x1bb".to_vec()));
        assert_eq!(sent("alt-f", false), Some(b"\x1bf".to_vec()));
        assert_eq!(sent("alt-shift-b", false), Some(b"\x1bB".to_vec()));
        assert_eq!(sent("alt-1", false), Some(b"\x1b1".to_vec()));
        assert_eq!(sent("alt-space", false), Some(b"\x1b ".to_vec()));
        assert_eq!(sent("alt-enter", false), Some(b"\x1b\r".to_vec()));
        assert_eq!(sent("alt-backspace", false), Some(b"\x1b\x7f".to_vec()));
        assert_eq!(sent("alt-left", false), Some(b"\x1bb".to_vec()), "word left, as Ghostty's macOS default");
        assert_eq!(sent("alt-right", false), Some(b"\x1bf".to_vec()), "word right, as Ghostty's macOS default");
        assert_eq!(sent("alt-up", false), Some(b"\x1b[1;3A".to_vec()));
        assert_eq!(sent("alt-delete", false), Some(b"\x1b[3;3~".to_vec()));
        assert_eq!(sent("cmd-c", false), None, "copy stays the app's");
        assert_eq!(sent("cmd-q", false), None, "quitting stays the app's");
    }

    #[test]
    fn function_arrows_are_plain_arrows() {
        assert_eq!(sent("fn-left", false), Some(b"\x1b[D".to_vec()));
        assert_eq!(sent("fn-right", false), Some(b"\x1b[C".to_vec()));
        assert_eq!(sent("fn-up", false), Some(b"\x1b[A".to_vec()), "fn reaches page up; the shell's history keys stay arrows");
        assert_eq!(sent("fn-down", false), Some(b"\x1b[B".to_vec()));
    }

    #[test]
    fn command_arrows_edit_by_line() {
        assert_eq!(sent("cmd-left", false), Some(b"\x01".to_vec()));
        assert_eq!(sent("cmd-right", false), Some(b"\x05".to_vec()));
        assert_eq!(sent("cmd-backspace", false), Some(b"\x15".to_vec()));
        assert_eq!(sent("cmd-delete", false), Some(b"\x0b".to_vec()));
    }

    #[test]
    fn app_shortcuts_and_typed_text_stay_out() {
        assert_eq!(sent("a", false), None, "text input types letters");
        assert_eq!(sent("ctrl-1", false), None);
    }

    #[test]
    fn pastes_bracket_when_asked() {
        assert_eq!(paste("a\nb", false), b"a\rb".to_vec());
        assert_eq!(paste("a\x1b[201~b", true), b"\x1b[200~a[201~b\x1b[201~".to_vec());
    }
}

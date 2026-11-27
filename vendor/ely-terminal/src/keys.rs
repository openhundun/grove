use gpui::Keystroke;

/// Whether the physical fn key is held now: macOS keeps fn out of the GPUI keystroke for arrows.
#[cfg(target_os = "macos")]
fn function_held() -> bool {
    use objc2_app_kit::NSEvent;
    use objc2_app_kit::NSEventModifierFlags;
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Function)
}

#[cfg(not(target_os = "macos"))]
fn function_held() -> bool {
    false
}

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
    // fn 加方向键在系统层面通常已翻译为 home/end/pageup/pagedown; 其余布局下按同义序列补齐.
    if !held.platform && !held.control && !held.alt && !held.function && function_held() {
        let sent = match keystroke.key.as_str() {
            "left" => "\x01",
            "right" => "\x05",
            "up" => "\x1b[5~",
            "down" => "\x1b[6~",
            _ => return None,
        };
        return Some(sent.as_bytes().to_vec());
    }
    if held.function && !held.control && !held.alt {
        let sent = match keystroke.key.as_str() {
            "left" => "\x1b[H",
            "right" => "\x1b[F",
            "up" => "\x1b[5~",
            "down" => "\x1b[6~",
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
        _ => return None,
    };
    Some(sent.into_bytes())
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
    fn option_arrows_move_by_word() {
        assert_eq!(sent("alt-left", false), Some(b"\x1b[1;3D".to_vec()));
        assert_eq!(sent("alt-right", false), Some(b"\x1b[1;3C".to_vec()));
        assert_eq!(sent("ctrl-left", false), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(sent("ctrl-right", false), Some(b"\x1b[1;5C".to_vec()));
        assert_eq!(sent("ctrl-shift-left", false), Some(b"\x1b[1;6D".to_vec()));
    }

    #[test]
    fn command_arrows_edit_by_line() {
        assert_eq!(sent("cmd-left", false), Some(b"\x01".to_vec()));
        assert_eq!(sent("cmd-right", false), Some(b"\x05".to_vec()));
        assert_eq!(sent("cmd-backspace", false), Some(b"\x15".to_vec()));
        assert_eq!(sent("cmd-delete", false), Some(b"\x0b".to_vec()));
        assert_eq!(sent("cmd-c", false), None, "copy stays the app's");
        assert_eq!(sent("cmd-q", false), None, "quitting stays the app's");
    }

    #[test]
    fn function_arrows_fall_back_to_home_and_end() {
        assert_eq!(sent("fn-left", false), Some(b"\x1b[H".to_vec()));
        assert_eq!(sent("fn-right", false), Some(b"\x1b[F".to_vec()));
        assert_eq!(sent("fn-up", false), Some(b"\x1b[5~".to_vec()));
        assert_eq!(sent("fn-down", false), Some(b"\x1b[6~".to_vec()));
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

//! 全局快捷键：Windows RegisterHotKey 监听与组合键解析。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

use super::state::AppState;

const HOTKEY_ID: i32 = 0x4C4C;

static HOTKEY_TX: OnceLock<Sender<String>> = OnceLock::new();

/// 启动热键监听线程并注册当前设置里的组合键。
pub fn start(app: &AppHandle) {
    let initial = app.state::<AppState>().settings_snapshot().hotkey;
    let (tx, rx) = mpsc::channel::<String>();
    if HOTKEY_TX.set(tx).is_err() {
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || worker(handle, rx, initial));
}

/// 更新全局快捷键；空字符串表示取消注册。
pub fn update(sequence: &str) {
    if let Some(tx) = HOTKEY_TX.get() {
        let _ = tx.send(sequence.to_string());
    }
}

fn worker(app: AppHandle, rx: Receiver<String>, initial: String) {
    let mut registered = false;
    let mut active = String::new();
    apply(&initial, &mut registered, &mut active);

    loop {
        loop {
            match rx.try_recv() {
                Ok(next) => apply(&next, &mut registered, &mut active),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        unsafe {
            let mut msg = MSG::default();
            let null = HWND(std::ptr::null_mut());
            while PeekMessageW(&mut msg, null, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_HOTKEY && msg.wParam.0 == HOTKEY_ID as usize {
                    super::log_line("recognize trigger source=hotkey");
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = super::recognize_once(&handle).await;
                    });
                }
            }
        }
        std::thread::sleep(Duration::from_millis(28));
    }
}

fn apply(sequence: &str, registered: &mut bool, active: &mut String) {
    if *registered {
        unsafe {
            let null = HWND(std::ptr::null_mut());
            let _ = UnregisterHotKey(null, HOTKEY_ID);
        }
        *registered = false;
    }
    *active = sequence.trim().to_string();
    if active.is_empty() {
        return;
    }
    let Some((mods, vk)) = parse_sequence(active) else {
        eprintln!("invalid hotkey: {active}");
        return;
    };
    let flags = HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0);
    match unsafe { RegisterHotKey(HWND(std::ptr::null_mut()), HOTKEY_ID, flags, vk) } {
        Ok(()) => *registered = true,
        Err(e) => eprintln!("register hotkey failed ({active}): {e}"),
    }
}

fn parse_sequence(seq: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = seq.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let mut mods = 0u32;
    let mut key = "";
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "alt" => mods |= MOD_ALT.0,
            "shift" => mods |= MOD_SHIFT.0,
            "meta" | "win" | "super" => mods |= MOD_WIN.0,
            _ => key = part,
        }
    }
    if key.is_empty() {
        return None;
    }
    let vk = virtual_key(key)?;
    Some((mods, vk))
}

fn virtual_key(key: &str) -> Option<u32> {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() == 1 {
        let ch = chars[0].to_ascii_uppercase();
        if ch.is_ascii_alphanumeric() {
            return Some(ch as u32);
        }
        return match key.to_ascii_lowercase().as_str() {
            "-" => Some(0xBD),
            "=" => Some(0xBB),
            "," => Some(0xBC),
            "." => Some(0xBE),
            "/" => Some(0xBF),
            "`" => Some(0xC0),
            "[" => Some(0xDB),
            "\\" => Some(0xDC),
            "]" => Some(0xDD),
            ";" => Some(0xBA),
            "'" => Some(0xDE),
            _ => None,
        };
    }
    let upper = key.to_ascii_uppercase();
    if let Some(num) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&num) {
            return Some(0x70 + num - 1);
        }
    }
    match key.to_ascii_lowercase().as_str() {
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "esc" | "escape" => Some(0x1B),
        "enter" | "return" => Some(0x0D),
        "backspace" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" => Some(0x21),
        "pagedown" => Some(0x22),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_sequence;

    #[test]
    fn parses_default_hotkey() {
        assert_eq!(parse_sequence("Ctrl+Alt+B"), Some((3, 'B' as u32)));
    }

    #[test]
    fn parses_function_key_and_rejects_invalid() {
        assert_eq!(parse_sequence("Ctrl+Shift+F9"), Some((6, 0x78)));
        assert_eq!(parse_sequence("Alt+F10"), Some((1, 0x79)));
        assert_eq!(parse_sequence("Ctrl+Alt+"), None);
        assert_eq!(parse_sequence(""), None);
    }
}
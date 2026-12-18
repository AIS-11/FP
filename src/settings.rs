//! 设置与常用程序存取（%APPDATA%\ScreenPilot-rs\settings.json）。
//! 为了保持零依赖与最小体积，这里用一个针对本 schema 的极简 JSON 读写器。

use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct AppSettings {
    pub global_follow: bool,
    pub follow_restore: bool,
    pub saved_apps: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            global_follow: true,
            follow_restore: true,
            saved_apps: Vec::new(),
        }
    }
}

pub struct SettingsStore {
    pub current: AppSettings,
    dir: PathBuf,
    file: PathBuf,
}

impl SettingsStore {
    pub fn new() -> Self {
        let base = std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join("ScreenPilot-rs");
        let file = dir.join("settings.json");
        Self {
            current: AppSettings::default(),
            dir,
            file,
        }
    }

    pub fn load(&mut self) {
        if let Ok(text) = fs::read_to_string(&self.file) {
            self.current = parse_settings(&text);
        }
    }

    pub fn save(&self) {
        let json = serialize_settings(&self.current);
        let _ = fs::create_dir_all(&self.dir);
        let _ = fs::write(&self.file, json);
    }

    pub fn add_app(&mut self, path: &str) {
        let lower = path.to_lowercase();
        self.current.saved_apps.retain(|p| p.to_lowercase() != lower);
        self.current.saved_apps.insert(0, path.to_string());
        self.current.saved_apps.truncate(10);
    }

    pub fn remove_app(&mut self, path: &str) {
        let lower = path.to_lowercase();
        self.current.saved_apps.retain(|p| p.to_lowercase() != lower);
    }
}

fn find_value_start<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{}\"", key);
    let idx = text.find(&needle)? + needle.len();
    let rest = &text[idx..];
    let colon = rest.find(':')?;
    Some(rest[colon + 1..].trim_start())
}

fn find_bool(text: &str, key: &str) -> Option<bool> {
    let v = find_value_start(text, key)?;
    if v.starts_with("true") {
        Some(true)
    } else if v.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn find_string_array(text: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(v) = find_value_start(text, key) else {
        return out;
    };
    let mut chars = v.chars().peekable();
    for c in chars.by_ref() {
        if c == '[' {
            break;
        }
    }
    loop {
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == ',' {
                chars.next();
            } else {
                break;
            }
        }
        match chars.peek() {
            Some('"') => {
                chars.next();
                let mut s = String::new();
                let mut esc = false;
                while let Some(c) = chars.next() {
                    if esc {
                        match c {
                            'n' => s.push('\n'),
                            'r' => s.push('\r'),
                            't' => s.push('\t'),
                            'u' => {
                                let mut hex = String::new();
                                for _ in 0..4 {
                                    if let Some(h) = chars.next() {
                                        hex.push(h);
                                    }
                                }
                                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                                    if let Some(ch) = char::from_u32(code) {
                                        s.push(ch);
                                    }
                                }
                            }
                            other => s.push(other),
                        }
                        esc = false;
                    } else if c == '\\' {
                        esc = true;
                    } else if c == '"' {
                        break;
                    } else {
                        s.push(c);
                    }
                }
                out.push(s);
            }
            Some(']') | None => break,
            _ => {
                chars.next();
            }
        }
    }
    out
}

fn parse_settings(text: &str) -> AppSettings {
    let mut s = AppSettings::default();
    if let Some(v) = find_bool(text, "GlobalFollowNewWindows") {
        s.global_follow = v;
    }
    if let Some(v) = find_bool(text, "FollowOnRestore") {
        s.follow_restore = v;
    }
    s.saved_apps = find_string_array(text, "SavedApps");
    s
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn serialize_settings(s: &AppSettings) -> String {
    let mut out = String::from("{\n");
    out.push_str(&format!(
        "  \"GlobalFollowNewWindows\": {},\n",
        s.global_follow
    ));
    out.push_str(&format!("  \"FollowOnRestore\": {},\n", s.follow_restore));
    out.push_str("  \"SavedApps\": [");
    if !s.saved_apps.is_empty() {
        out.push('\n');
        for (i, app) in s.saved_apps.iter().enumerate() {
            out.push_str(&format!("    \"{}\"", escape_json(app)));
            if i + 1 < s.saved_apps.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    out
}

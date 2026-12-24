//! Display language (`zh-CN` default, `en` supported) and lightweight persistence.

use std::fs;
use std::path::PathBuf;

use crate::editor::model::AnnotationTool;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesktopLocale {
    #[default]
    ZhCn,
    En,
}

impl DesktopLocale {
    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim() {
            "zh-CN" | "zh-cn" | "zh_CN" | "zh" => Some(DesktopLocale::ZhCn),
            "en" | "en-US" | "en_US" | "en-GB" => Some(DesktopLocale::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            DesktopLocale::ZhCn => "zh-CN",
            DesktopLocale::En => "en",
        }
    }

    pub fn is_zh(self) -> bool {
        matches!(self, DesktopLocale::ZhCn)
    }

    pub fn select_hint(self) -> &'static str {
        if self.is_zh() {
            "拖动选择截图区域 · 单击选择整个屏幕 · Esc 退出"
        } else {
            "Drag to select · Click for the whole screen · Esc to exit"
        }
    }

    pub fn text_placeholder(self) -> &'static str {
        if self.is_zh() {
            "输入文字，回车确认"
        } else {
            "Type, then Enter"
        }
    }

    pub fn tool_name(self, tool: AnnotationTool) -> &'static str {
        match (self, tool) {
            (DesktopLocale::ZhCn, AnnotationTool::Rect) => "矩形",
            (DesktopLocale::ZhCn, AnnotationTool::Ellipse) => "椭圆",
            (DesktopLocale::ZhCn, AnnotationTool::Arrow) => "箭头",
            (DesktopLocale::ZhCn, AnnotationTool::Pen) => "画笔",
            (DesktopLocale::ZhCn, AnnotationTool::Mosaic) => "马赛克",
            (DesktopLocale::ZhCn, AnnotationTool::Text) => "文字",
            (DesktopLocale::En, AnnotationTool::Rect) => "Box",
            (DesktopLocale::En, AnnotationTool::Ellipse) => "Ellipse",
            (DesktopLocale::En, AnnotationTool::Arrow) => "Arrow",
            (DesktopLocale::En, AnnotationTool::Pen) => "Pen",
            (DesktopLocale::En, AnnotationTool::Mosaic) => "Mosaic",
            (DesktopLocale::En, AnnotationTool::Text) => "Text",
        }
    }

    pub fn undo_label(self, chord: &str) -> String {
        if self.is_zh() {
            format!("撤销  {chord}")
        } else {
            format!("Undo  {chord}")
        }
    }

    pub fn pin_label(self) -> &'static str {
        if self.is_zh() {
            "贴到屏幕"
        } else {
            "Pin to screen"
        }
    }

    pub fn cancel_label(self) -> &'static str {
        if self.is_zh() {
            "退出截图  Esc"
        } else {
            "Cancel  Esc"
        }
    }

    pub fn done_label(self) -> &'static str {
        if self.is_zh() {
            "复制到剪贴板  ↵"
        } else {
            "Copy to clipboard  ↵"
        }
    }

    pub fn pin_close_label(self) -> &'static str {
        if self.is_zh() {
            "关闭贴图  Esc"
        } else {
            "Close pin  Esc"
        }
    }

    pub fn tray_capture(self, shortcut: &str) -> String {
        if self.is_zh() {
            format!("截图  {shortcut}")
        } else {
            format!("Capture  {shortcut}")
        }
    }

    pub fn tray_screen_recording_settings(self) -> &'static str {
        if self.is_zh() {
            "屏幕录制设置…"
        } else {
            "Screen Recording Settings…"
        }
    }

    pub fn tray_quit(self) -> &'static str {
        if self.is_zh() {
            "退出"
        } else {
            "Quit"
        }
    }
}

pub fn load_locale() -> DesktopLocale {
    if let Ok(env_val) =
        std::env::var("SNIPLY_LOCALE").or_else(|_| std::env::var("SHOTMARK_LOCALE"))
    {
        if let Some(loc) = DesktopLocale::from_code(&env_val) {
            return loc;
        }
    }
    if let Some(path) = locale_pref_path() {
        if let Ok(contents) = fs::read_to_string(path) {
            if let Some(loc) = DesktopLocale::from_code(&contents) {
                return loc;
            }
        }
    }
    DesktopLocale::default()
}

pub fn save_locale(locale: DesktopLocale) {
    let Some(path) = locale_pref_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, locale.code());
}

fn locale_pref_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("app.sniply.desktop")
                .join("locale.txt"),
        )
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(appdata).join("Sniply").join("locale.txt"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("sniply").join("locale.txt"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_locales_and_defaults_zh_cn() {
        assert_eq!(DesktopLocale::from_code("zh-CN"), Some(DesktopLocale::ZhCn));
        assert_eq!(DesktopLocale::from_code("en"), Some(DesktopLocale::En));
        assert_eq!(DesktopLocale::from_code("fr"), None);
        assert_eq!(DesktopLocale::default(), DesktopLocale::ZhCn);
    }
}

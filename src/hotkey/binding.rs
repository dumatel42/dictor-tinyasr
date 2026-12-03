use serde::{Deserialize, Serialize};

pub const VK_BACK: u32 = 0x08;
pub const VK_TAB: u32 = 0x09;
pub const VK_RETURN: u32 = 0x0D;
pub const VK_SHIFT: u32 = 0x10;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_MENU: u32 = 0x12;
pub const VK_PAUSE: u32 = 0x13;
pub const VK_CAPITAL: u32 = 0x14;
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_SPACE: u32 = 0x20;
pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_F1: u32 = 0x70;
pub const VK_F12: u32 = 0x7B;
pub const VK_F24: u32 = 0x87;
pub const VK_LSHIFT: u32 = 0xA0;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_RCONTROL: u32 = 0xA3;
pub const VK_LMENU: u32 = 0xA4;
pub const VK_RMENU: u32 = 0xA5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ModifierKey {
    Ctrl,
    LCtrl,
    RCtrl,
    Win,
    LWin,
    RWin,
    Alt,
    LAlt,
    RAlt,
    Shift,
    LShift,
    RShift,
}

impl ModifierKey {
    pub fn from_vk(vk: u32) -> Option<Self> {
        match vk {
            VK_CONTROL => Some(Self::Ctrl),
            VK_LCONTROL => Some(Self::LCtrl),
            VK_RCONTROL => Some(Self::RCtrl),
            VK_LWIN => Some(Self::LWin),
            VK_RWIN => Some(Self::RWin),
            VK_MENU => Some(Self::Alt),
            VK_LMENU => Some(Self::LAlt),
            VK_RMENU => Some(Self::RAlt),
            VK_SHIFT => Some(Self::Shift),
            VK_LSHIFT => Some(Self::LShift),
            VK_RSHIFT => Some(Self::RShift),
            _ => None,
        }
    }

    pub fn matches_vk(self, vk: u32) -> bool {
        let Some(key) = Self::from_vk(vk) else {
            return false;
        };
        self == key
            || matches!(
                (self, key),
                (Self::Ctrl, Self::LCtrl | Self::RCtrl)
                    | (Self::Win, Self::LWin | Self::RWin)
                    | (Self::Alt, Self::LAlt | Self::RAlt)
                    | (Self::Shift, Self::LShift | Self::RShift)
            )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ctrl => "Ctrl",
            Self::LCtrl => "LCtrl",
            Self::RCtrl => "RCtrl",
            Self::Win => "Win",
            Self::LWin => "LWin",
            Self::RWin => "RWin",
            Self::Alt => "Alt",
            Self::LAlt => "LAlt",
            Self::RAlt => "RAlt",
            Self::Shift => "Shift",
            Self::LShift => "LShift",
            Self::RShift => "RShift",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriggerMode {
    Hybrid,
    PushToTalk,
    Toggle,
}

impl TriggerMode {
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Hybrid => "Гибрид (как в Wispr Flow)",
            Self::PushToTalk => "Удержание (Push-to-Talk)",
            Self::Toggle => "Переключение (Toggle)",
        }
    }

    pub fn all() -> [TriggerMode; 3] {
        [Self::Hybrid, Self::PushToTalk, Self::Toggle]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub modifiers: Vec<ModifierKey>,
    pub key: Option<u32>,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        Self {
            modifiers: vec![ModifierKey::LCtrl, ModifierKey::LWin],
            key: None,
        }
    }
}

impl HotkeyBinding {
    pub fn normalized(mut self) -> Self {
        self.modifiers.sort();
        self.modifiers.dedup();
        self
    }

    pub fn is_valid(&self) -> bool {
        if self
            .key
            .is_some_and(|vk| !(1..=254).contains(&vk) || vk == VK_ESCAPE || is_modifier_vk(vk))
        {
            return false;
        }
        !self.modifiers.is_empty() || self.key.is_some()
    }

    pub fn display_label(&self) -> String {
        if *self == Self::default() {
            return "Ctrl + Win".into();
        }
        let mut parts: Vec<String> = self
            .modifiers
            .iter()
            .map(|m| m.label().to_string())
            .collect();
        if let Some(vk) = self.key {
            parts.push(vk_label(vk));
        }
        if parts.is_empty() {
            "Не задано".to_string()
        } else {
            parts.join(" + ")
        }
    }
}

pub fn is_modifier_vk(vk: u32) -> bool {
    ModifierKey::from_vk(vk).is_some()
}

pub fn vk_label(vk: u32) -> String {
    match vk {
        VK_SPACE => "Space".into(),
        VK_CAPITAL => "CapsLock".into(),
        VK_TAB => "Tab".into(),
        VK_RETURN => "Enter".into(),
        VK_BACK => "Backspace".into(),
        VK_PAUSE => "Pause".into(),
        VK_LWIN => "LWin".into(),
        VK_RWIN => "RWin".into(),
        VK_LCONTROL => "LCtrl".into(),
        VK_RCONTROL => "RCtrl".into(),
        VK_LMENU => "LAlt".into(),
        VK_RMENU => "RAlt".into(),
        VK_F1..=VK_F24 => format!("F{}", vk - VK_F1 + 1),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        _ => format!("VK_{vk:02X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_binding_is_ctrl_win() {
        let b = HotkeyBinding::default();
        assert!(b.is_valid());
        assert_eq!(b.display_label(), "Ctrl + Win");
    }

    #[test]
    fn esc_is_disallowed() {
        let b = HotkeyBinding {
            modifiers: vec![ModifierKey::Ctrl],
            key: Some(VK_ESCAPE),
        };
        assert!(!b.is_valid());
    }
}

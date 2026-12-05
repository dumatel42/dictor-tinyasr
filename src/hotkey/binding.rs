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
        #[cfg(target_os = "macos")]
        {
            match self {
                Self::Ctrl => "Control",
                Self::LCtrl => "LControl",
                Self::RCtrl => "RControl",
                Self::Win => "Command",
                Self::LWin => "LCommand",
                Self::RWin => "RCommand",
                Self::Alt => "Option",
                Self::LAlt => "LOption",
                Self::RAlt => "ROption",
                Self::Shift => "Shift",
                Self::LShift => "LShift",
                Self::RShift => "RShift",
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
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
        #[cfg(target_os = "macos")]
        {
            // На macOS по умолчанию Option + Command (⌥ + ⌘).
            Self {
                modifiers: vec![ModifierKey::LWin, ModifierKey::LAlt],
                key: None,
            }
            .normalized()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                modifiers: vec![ModifierKey::LCtrl, ModifierKey::LWin],
                key: None,
            }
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
            #[cfg(target_os = "macos")]
            return "Option + Command (⌥ + ⌘)".into();
            #[cfg(not(target_os = "macos"))]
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
        VK_BACK => {
            #[cfg(target_os = "macos")]
            return "Delete".into();
            #[cfg(not(target_os = "macos"))]
            return "Backspace".into();
        }
        VK_PAUSE => "Pause".into(),
        VK_LWIN => {
            #[cfg(target_os = "macos")]
            return "LCommand".into();
            #[cfg(not(target_os = "macos"))]
            return "LWin".into();
        }
        VK_RWIN => {
            #[cfg(target_os = "macos")]
            return "RCommand".into();
            #[cfg(not(target_os = "macos"))]
            return "RWin".into();
        }
        VK_LCONTROL => {
            #[cfg(target_os = "macos")]
            return "LControl".into();
            #[cfg(not(target_os = "macos"))]
            return "LCtrl".into();
        }
        VK_RCONTROL => {
            #[cfg(target_os = "macos")]
            return "RControl".into();
            #[cfg(not(target_os = "macos"))]
            return "RCtrl".into();
        }
        VK_LMENU => {
            #[cfg(target_os = "macos")]
            return "LOption".into();
            #[cfg(not(target_os = "macos"))]
            return "LAlt".into();
        }
        VK_RMENU => {
            #[cfg(target_os = "macos")]
            return "ROption".into();
            #[cfg(not(target_os = "macos"))]
            return "RAlt".into();
        }
        VK_F1..=VK_F24 => format!("F{}", vk - VK_F1 + 1),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        _ => format!("VK_{vk:02X}"),
    }
}

/// Переводит macOS Carbon `CGKeyCode` (`kVK_*`) в канонический виртуальный код клавиши.
#[cfg(any(target_os = "macos", test))]
pub fn macos_keycode_to_vk(keycode: u16) -> Option<u32> {
    let vk = match keycode {
        // Модификаторы macOS
        0x37 => VK_LWIN,     // kVK_Command
        0x36 => VK_RWIN,     // kVK_RightCommand
        0x3A => VK_LMENU,    // kVK_Option
        0x3D => VK_RMENU,    // kVK_RightOption
        0x3B => VK_LCONTROL, // kVK_Control
        0x3E => VK_RCONTROL, // kVK_RightControl
        0x38 => VK_LSHIFT,   // kVK_Shift
        0x3C => VK_RSHIFT,   // kVK_RightShift
        0x39 => VK_CAPITAL,  // kVK_CapsLock

        // Специальные клавиши
        0x35 => VK_ESCAPE, // kVK_Escape
        0x31 => VK_SPACE,  // kVK_Space
        0x30 => VK_TAB,    // kVK_Tab
        0x24 | 0x4C => VK_RETURN, // kVK_Return / kVK_ANSI_KeypadEnter
        0x33 => VK_BACK,   // kVK_Delete (Backspace)

        // Буквы A-Z (физические ANSI-коды, независимые от раскладки)
        0x00 => b'A' as u32,
        0x0B => b'B' as u32,
        0x08 => b'C' as u32,
        0x02 => b'D' as u32,
        0x0E => b'E' as u32,
        0x03 => b'F' as u32,
        0x05 => b'G' as u32,
        0x04 => b'H' as u32,
        0x22 => b'I' as u32,
        0x26 => b'J' as u32,
        0x28 => b'K' as u32,
        0x25 => b'L' as u32,
        0x2E => b'M' as u32,
        0x2D => b'N' as u32,
        0x1F => b'O' as u32,
        0x23 => b'P' as u32,
        0x0C => b'Q' as u32,
        0x0F => b'R' as u32,
        0x01 => b'S' as u32,
        0x11 => b'T' as u32,
        0x20 => b'U' as u32,
        0x09 => b'V' as u32,
        0x0D => b'W' as u32,
        0x07 => b'X' as u32,
        0x10 => b'Y' as u32,
        0x06 => b'Z' as u32,

        // Цифры 0-9
        0x1D => b'0' as u32,
        0x12 => b'1' as u32,
        0x13 => b'2' as u32,
        0x14 => b'3' as u32,
        0x15 => b'4' as u32,
        0x17 => b'5' as u32,
        0x16 => b'6' as u32,
        0x1A => b'7' as u32,
        0x1C => b'8' as u32,
        0x19 => b'9' as u32,

        // Функциональные клавиши F1-F20
        0x7A => VK_F1,
        0x78 => VK_F1 + 1,
        0x63 => VK_F1 + 2,
        0x76 => VK_F1 + 3,
        0x60 => VK_F1 + 4,
        0x61 => VK_F1 + 5,
        0x62 => VK_F1 + 6,
        0x64 => VK_F1 + 7,
        0x65 => VK_F1 + 8,
        0x6D => VK_F1 + 9,
        0x67 => VK_F1 + 10,
        0x6F => VK_F1 + 11,
        0x69 => VK_F1 + 12,
        0x6B => VK_F1 + 13,
        0x71 => VK_F1 + 14,
        0x6A => VK_F1 + 15,
        0x40 => VK_F1 + 16,
        0x4F => VK_F1 + 17,
        0x50 => VK_F1 + 18,
        0x5A => VK_F1 + 19,

        _ => return None,
    };
    Some(vk)
}

/// Обратный перевод канонического VK-кода в macOS `CGKeyCode` для проверки залипших клавиш.
#[cfg(any(target_os = "macos", test))]
pub fn vk_to_macos_keycode(vk: u32) -> Option<u16> {
    let code = match vk {
        VK_LWIN => 0x37,
        VK_RWIN => 0x36,
        VK_LMENU => 0x3A,
        VK_RMENU => 0x3D,
        VK_LCONTROL => 0x3B,
        VK_RCONTROL => 0x3E,
        VK_LSHIFT => 0x38,
        VK_RSHIFT => 0x3C,
        VK_CAPITAL => 0x39,
        VK_ESCAPE => 0x35,
        VK_SPACE => 0x31,
        VK_TAB => 0x30,
        VK_RETURN => 0x24,
        VK_BACK => 0x33,
        0x41..=0x5A | 0x30..=0x39 => {
            return (0_u16..=0x7F).find(|&kc| macos_keycode_to_vk(kc) == Some(vk));
        }
        v if (VK_F1..=VK_F1 + 19).contains(&v) => {
            return (0x40_u16..=0x7F).find(|&kc| macos_keycode_to_vk(kc) == Some(vk));
        }
        _ => return None,
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_binding_is_valid_for_target_os() {
        let b = HotkeyBinding::default();
        assert!(b.is_valid());
        #[cfg(target_os = "macos")]
        assert_eq!(b.display_label(), "Option + Command (⌥ + ⌘)");
        #[cfg(not(target_os = "macos"))]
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

    #[test]
    fn macos_keycode_roundtrip() {
        for vk in [
            VK_LWIN,
            VK_RWIN,
            VK_LMENU,
            VK_RMENU,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_ESCAPE,
            VK_SPACE,
            b'V' as u32,
            b'0' as u32,
            VK_F1,
            VK_F12,
        ] {
            let kc = vk_to_macos_keycode(vk).expect("keycode exists");
            assert_eq!(macos_keycode_to_vk(kc), Some(vk));
        }
    }
}

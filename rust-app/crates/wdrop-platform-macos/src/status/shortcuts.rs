use std::{ffi::c_void, str::FromStr};

use global_hotkey::{
    GlobalHotKeyManager,
    hotkey::{Code, HotKey, Modifiers},
};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

use super::{PlatformCapabilities, StatusAction};

const PREFERENCE_KEYS: [&str; 3] = [
    "keyboardShortcuts.toggleSheet",
    "keyboardShortcuts.toggleShelf",
    "keyboardShortcuts.toggleLibrary",
];
const DEFAULT_SHEET_SHORTCUT: &str = "ctrl-shift-cmd-v";

struct ShortcutSlot {
    keystroke: gpui::Keystroke,
    hotkey: HotKey,
}

pub struct ShortcutRuntime {
    manager: Option<GlobalHotKeyManager>,
    slots: [Option<ShortcutSlot>; 3],
    suspended: bool,
    pressed: std::collections::HashSet<u32>,
}

impl ShortcutRuntime {
    pub fn load(mtm: MainThreadMarker) -> Self {
        let manager = GlobalHotKeyManager::new()
            .map_err(|error| {
                eprintln!("Could not initialize global shortcuts: {error}");
            })
            .ok();
        let mut shortcuts = Self {
            manager,
            slots: [None, None, None],
            suspended: false,
            pressed: Default::default(),
        };
        for (index, preference) in PREFERENCE_KEYS.iter().enumerate() {
            let fallback = if index == 0 {
                DEFAULT_SHEET_SHORTCUT
            } else {
                ""
            };
            let stored = PlatformCapabilities::preference_string(preference, fallback);
            if stored.is_empty() {
                continue;
            }
            let parsed = gpui::Keystroke::parse(&stored)
                .map_err(|error| error.to_string())
                .and_then(|keystroke| hotkey(&keystroke));
            let result = parsed.and_then(|hotkey| {
                shortcuts.validate(index, hotkey, mtm)?;
                let manager = shortcuts
                    .manager
                    .as_ref()
                    .ok_or_else(|| "Global shortcut registration is unavailable".to_owned())?;
                manager
                    .register(hotkey)
                    .map_err(|error| error.to_string())?;
                let keystroke =
                    gpui::Keystroke::parse(&stored).map_err(|error| error.to_string())?;
                shortcuts.slots[index] = Some(ShortcutSlot { keystroke, hotkey });
                Ok(())
            });
            if let Err(error) = result {
                eprintln!("Could not restore shortcut {stored:?}: {error}");
            }
        }
        shortcuts
    }

    pub fn action(&mut self, id: u32, event: global_hotkey::HotKeyState) -> Option<StatusAction> {
        if event == global_hotkey::HotKeyState::Released {
            self.pressed.remove(&id);
            return None;
        }
        if self.suspended || !self.pressed.insert(id) {
            return None;
        }
        self.slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|slot| slot.hotkey.id() == id))
            .map(action_for_index)
    }

    pub(super) fn apply_sheet_to_menu(&self, item: &NSMenuItem) {
        let Some(slot) = &self.slots[0] else { return };
        let Some(key) = native_menu_key(&slot.keystroke.key) else {
            return;
        };
        item.setKeyEquivalent(&NSString::from_str(&key));
        item.setAllowsAutomaticKeyEquivalentLocalization(false);
        item.setKeyEquivalentModifierMask(menu_modifiers(slot.hotkey.mods));
    }

    pub fn labels(&self) -> [String; 3] {
        std::array::from_fn(|index| {
            self.slots[index]
                .as_ref()
                .map(|slot| shortcut_label(&slot.keystroke, slot.hotkey.mods))
                .unwrap_or_default()
        })
    }

    pub fn set(
        &mut self,
        index: usize,
        keystroke: Option<&gpui::Keystroke>,
        mtm: MainThreadMarker,
    ) -> Result<(), String> {
        if index >= self.slots.len() {
            return Err(format!("Shortcut index {index} is out of range"));
        }
        let Some(keystroke) = keystroke else {
            self.clear(index)?;
            PlatformCapabilities::set_preference_string(PREFERENCE_KEYS[index], "");
            return Ok(());
        };

        let hotkey = hotkey(keystroke)?;
        self.validate(index, hotkey, mtm)?;
        if self.slots[index]
            .as_ref()
            .is_some_and(|current| current.hotkey == hotkey)
        {
            if let Some(current) = &mut self.slots[index] {
                current.keystroke = keystroke.clone();
            }
            PlatformCapabilities::set_preference_string(
                PREFERENCE_KEYS[index],
                &keystroke.unparse(),
            );
            return Ok(());
        }
        let manager = self
            .manager
            .as_ref()
            .ok_or_else(|| "Global shortcut registration is unavailable".to_owned())?;
        if !self.suspended {
            manager
                .register(hotkey)
                .map_err(|error| error.to_string())?;
        }

        if let Some(previous) = self.slots[index].as_ref()
            && !self.suspended
            && let Err(error) = manager.unregister(previous.hotkey)
        {
            let _ = manager.unregister(hotkey);
            return Err(error.to_string());
        }
        if let Some(old) = &self.slots[index] {
            self.pressed.remove(&old.hotkey.id());
        }
        self.slots[index] = Some(ShortcutSlot {
            keystroke: keystroke.clone(),
            hotkey,
        });
        PlatformCapabilities::set_preference_string(PREFERENCE_KEYS[index], &keystroke.unparse());
        Ok(())
    }

    pub(super) fn disconnect(&mut self) {
        self.suspend();
        // AppKit can retain an action target through the end of its autorelease pool.
        // Release the Carbon event handler immediately so the next install can bind it.
        self.manager = None;
    }

    pub(super) fn suspend(&mut self) {
        if self.suspended {
            return;
        }
        if let Some(manager) = &self.manager {
            for slot in self.slots.iter().flatten() {
                if let Err(error) = manager.unregister(slot.hotkey) {
                    eprintln!("Could not suspend status shortcut: {error}");
                }
            }
        }
        self.pressed.clear();
        self.suspended = true;
    }

    pub(super) fn restore(&mut self) {
        if !self.suspended {
            return;
        }
        self.suspended = false;
        if let Some(manager) = &self.manager {
            for (index, slot) in self.slots.iter().enumerate() {
                if let Some(slot) = slot
                    && let Err(error) = manager.register(slot.hotkey)
                {
                    eprintln!("Could not restore shortcut {}: {error}", index + 1);
                }
            }
        }
    }

    fn clear(&mut self, index: usize) -> Result<(), String> {
        if let Some(previous) = &self.slots[index]
            && !self.suspended
            && let Some(manager) = &self.manager
        {
            manager
                .unregister(previous.hotkey)
                .map_err(|error| error.to_string())?;
        }
        if let Some(old) = &self.slots[index] {
            self.pressed.remove(&old.hotkey.id());
        }
        self.slots[index] = None;
        Ok(())
    }

    fn validate(&self, index: usize, hotkey: HotKey, mtm: MainThreadMarker) -> Result<(), String> {
        if self.slots.iter().enumerate().any(|(other_index, slot)| {
            other_index != index && slot.as_ref().is_some_and(|slot| slot.hotkey == hotkey)
        }) {
            return Err("This shortcut is already assigned to another action".into());
        }
        if conflicts_with_status_menu(hotkey) || conflicts_with_main_menu(hotkey, mtm) {
            return Err("This shortcut is already used by an application menu item".into());
        }
        if conflicts_with_system(hotkey)? {
            return Err("This shortcut is already used by a macOS system shortcut".into());
        }
        Ok(())
    }
}

fn action_for_index(index: usize) -> StatusAction {
    match index {
        0 => StatusAction::ToggleSheet,
        1 => StatusAction::OpenShelf,
        _ => StatusAction::OpenLibrary,
    }
}

fn hotkey(keystroke: &gpui::Keystroke) -> Result<HotKey, String> {
    let mut modifiers = Modifiers::empty();
    if keystroke.modifiers.control {
        modifiers |= Modifiers::CONTROL;
    }
    if keystroke.modifiers.alt {
        modifiers |= Modifiers::ALT;
    }
    if keystroke.modifiers.platform {
        modifiers |= Modifiers::SUPER;
    }
    if keystroke.modifiers.shift {
        modifiers |= Modifiers::SHIFT;
    }
    if keystroke.modifiers.function {
        return Err("The Fn modifier is not supported for global shortcuts".into());
    }

    let (key, shifted_character) = normalize_key(&keystroke.key);
    if shifted_character {
        modifiers |= Modifiers::SHIFT;
    }
    let parsed = format!("{}{}", modifier_prefix(modifiers), key);
    let hotkey = HotKey::from_str(&parsed).map_err(|error| error.to_string())?;
    let is_function_key = matches!(
        hotkey.key,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
    );
    if !hotkey.mods.contains(Modifiers::SHIFT)
        && !hotkey
            .mods
            .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
        && !is_function_key
    {
        return Err("A global shortcut needs a modifier or a function key".into());
    }
    if hotkey.mods == Modifiers::SHIFT && !is_function_key {
        return Err("Shift alone is not supported for global shortcuts".into());
    }
    Ok(hotkey)
}

fn modifier_prefix(modifiers: Modifiers) -> String {
    let mut prefix = String::new();
    if modifiers.contains(Modifiers::SHIFT) {
        prefix.push_str("shift+");
    }
    if modifiers.contains(Modifiers::CONTROL) {
        prefix.push_str("control+");
    }
    if modifiers.contains(Modifiers::ALT) {
        prefix.push_str("alt+");
    }
    if modifiers.contains(Modifiers::SUPER) {
        prefix.push_str("super+");
    }
    prefix
}

fn normalize_key(key: &str) -> (String, bool) {
    let (key, shifted) = match key {
        "!" => ("1", true),
        "@" => ("2", true),
        "#" => ("3", true),
        "$" => ("4", true),
        "%" => ("5", true),
        "^" => ("6", true),
        "&" => ("7", true),
        "*" => ("8", true),
        "(" => ("9", true),
        ")" => ("0", true),
        "_" => ("-", true),
        "+" => ("=", true),
        "{" => ("[", true),
        "}" => ("]", true),
        "|" => ("\\", true),
        ":" => (";", true),
        "\"" => ("'", true),
        "<" => (",", true),
        ">" => (".", true),
        "?" => ("/", true),
        "~" => ("`", true),
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase() => {
            return (key.to_ascii_lowercase(), true);
        }
        _ => (key, false),
    };
    (key.to_owned(), shifted)
}

fn native_menu_key(key: &str) -> Option<String> {
    let (key, _) = normalize_key(key);
    let key = match key.to_ascii_lowercase().as_str() {
        "f1" => '\u{f704}',
        "f2" => '\u{f705}',
        "f3" => '\u{f706}',
        "f4" => '\u{f707}',
        "f5" => '\u{f708}',
        "f6" => '\u{f709}',
        "f7" => '\u{f70a}',
        "f8" => '\u{f70b}',
        "f9" => '\u{f70c}',
        "f10" => '\u{f70d}',
        "f11" => '\u{f70e}',
        "f12" => '\u{f70f}',
        "f13" => '\u{f710}',
        "f14" => '\u{f711}',
        "f15" => '\u{f712}',
        "f16" => '\u{f713}',
        "f17" => '\u{f714}',
        "f18" => '\u{f715}',
        "f19" => '\u{f716}',
        "f20" => '\u{f717}',
        "f21" => '\u{f718}',
        "f22" => '\u{f719}',
        "f23" => '\u{f71a}',
        "f24" => '\u{f71b}',
        "backspace" => '\u{7f}',
        "delete" => '\u{f728}',
        "escape" => '\u{1b}',
        "enter" | "return" => '\r',
        "comma" => ',',
        "period" => '.',
        "slash" => '/',
        "minus" => '-',
        "equal" => '=',
        "tab" => '\t',
        "space" => ' ',
        "up" => '\u{f700}',
        "down" => '\u{f701}',
        "left" => '\u{f702}',
        "right" => '\u{f703}',
        "home" => '\u{f729}',
        "end" => '\u{f72b}',
        "pageup" => '\u{f72c}',
        "pagedown" => '\u{f72d}',
        "insert" => '\u{f746}',
        other if other.chars().count() == 1 => other.chars().next()?,
        _ => return None,
    };
    Some(key.to_string())
}

fn menu_modifiers(modifiers: Modifiers) -> NSEventModifierFlags {
    let mut flags = NSEventModifierFlags::empty();
    if modifiers.contains(Modifiers::SUPER) {
        flags |= NSEventModifierFlags::Command;
    }
    if modifiers.contains(Modifiers::CONTROL) {
        flags |= NSEventModifierFlags::Control;
    }
    if modifiers.contains(Modifiers::ALT) {
        flags |= NSEventModifierFlags::Option;
    }
    if modifiers.contains(Modifiers::SHIFT) {
        flags |= NSEventModifierFlags::Shift;
    }
    flags
}

fn conflicts_with_main_menu(candidate: HotKey, mtm: MainThreadMarker) -> bool {
    NSApplication::sharedApplication(mtm)
        .mainMenu()
        .is_some_and(|menu| menu_contains_shortcut(&menu, candidate))
}

fn menu_contains_shortcut(menu: &NSMenu, candidate: HotKey) -> bool {
    menu.itemArray().iter().any(|item| {
        menu_item_hotkey(&item).is_some_and(|hotkey| hotkey == candidate)
            || item
                .submenu()
                .is_some_and(|submenu| menu_contains_shortcut(&submenu, candidate))
    })
}

fn menu_item_hotkey(item: &NSMenuItem) -> Option<HotKey> {
    let equivalent = item.keyEquivalent().to_string();
    if equivalent.is_empty() {
        return None;
    }
    let key = menu_equivalent_key(&equivalent)?;
    let flags = item.keyEquivalentModifierMask();
    let modifiers = Modifiers::empty()
        | if flags.contains(NSEventModifierFlags::Command) {
            Modifiers::SUPER
        } else {
            Modifiers::empty()
        }
        | if flags.contains(NSEventModifierFlags::Control) {
            Modifiers::CONTROL
        } else {
            Modifiers::empty()
        }
        | if flags.contains(NSEventModifierFlags::Option) {
            Modifiers::ALT
        } else {
            Modifiers::empty()
        }
        | if flags.contains(NSEventModifierFlags::Shift) {
            Modifiers::SHIFT
        } else {
            Modifiers::empty()
        };
    let (key, shifted) = normalize_key(&key);
    let modifiers = if shifted {
        modifiers | Modifiers::SHIFT
    } else {
        modifiers
    };
    HotKey::from_str(&format!("{}{}", modifier_prefix(modifiers), key)).ok()
}

fn shortcut_label(keystroke: &gpui::Keystroke, modifiers: Modifiers) -> String {
    let mut label = String::new();
    if modifiers.contains(Modifiers::CONTROL) {
        label.push('⌃');
    }
    if modifiers.contains(Modifiers::ALT) {
        label.push('⌥');
    }
    if modifiers.contains(Modifiers::SHIFT) {
        label.push('⇧');
    }
    if modifiers.contains(Modifiers::SUPER) {
        label.push('⌘');
    }
    let (key, _) = normalize_key(&keystroke.key);
    label.push_str(match key.as_str() {
        "backspace" => "⌫",
        "delete" => "⌦",
        "escape" => "⎋",
        "enter" | "return" => "↩",
        "tab" => "⇥",
        "space" => "Space",
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        "home" => "↖",
        "end" => "↘",
        "pageup" => "⇞",
        "pagedown" => "⇟",
        "insert" => "?⃝",
        other => return format!("{label}{}", other.to_ascii_uppercase()),
    });
    label
}

fn conflicts_with_status_menu(candidate: HotKey) -> bool {
    [
        HotKey::new(Some(Modifiers::SUPER), Code::Comma),
        HotKey::new(Some(Modifiers::SUPER), Code::KeyQ),
    ]
    .contains(&candidate)
}

fn menu_equivalent_key(equivalent: &str) -> Option<String> {
    let mut chars = equivalent.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let key = match first as u32 {
        0xF700 => "up",
        0xF701 => "down",
        0xF702 => "left",
        0xF703 => "right",
        0xF704..=0xF717 => return Some(format!("f{}", first as u32 - 0xF703)),
        0xF718..=0xF71B => return Some(format!("f{}", first as u32 - 0xF703)),
        0xF746 => "insert",
        0xF728 => "delete",
        0xF729 => "home",
        0xF72B => "end",
        0xF72C => "pageup",
        0xF72D => "pagedown",
        0x7F => "backspace",
        0x1B => "escape",
        0x09 | 0x21E5 => "tab",
        0x0D | 0x03 | 0x21A9 => "enter",
        0x20 => "space",
        _ => return Some(first.to_string()),
    };
    Some(key.to_owned())
}

fn conflicts_with_system(candidate: HotKey) -> Result<bool, String> {
    if candidate == HotKey::new(None, Code::F12) {
        return Ok(false);
    }
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn CopySymbolicHotKeys(array: *mut *const c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
    }

    let Some(candidate_key_code) = mac_key_code(candidate.key) else {
        return Ok(false);
    };
    let mut raw_array = std::ptr::null();
    // SAFETY: CopySymbolicHotKeys writes either null or an owned CFArray pointer.
    let status = unsafe { CopySymbolicHotKeys(&mut raw_array) };
    if status != 0 || raw_array.is_null() {
        if !raw_array.is_null() {
            // SAFETY: Carbon returned a retained Core Foundation array.
            unsafe { CFRelease(raw_array) };
        }
        return Err(format!("Could not read macOS system shortcuts ({status})"));
    }
    // SAFETY: CFArray and NSArray are toll-free bridged. The returned +1 ownership
    // transfers to Retained, which releases it after this function returns.
    let array = unsafe {
        Retained::<NSArray<NSDictionary<NSString, NSNumber>>>::from_raw(raw_array.cast_mut().cast())
    }
    .ok_or_else(|| "macOS returned an invalid system shortcut list".to_owned())?;
    let enabled_key = NSString::from_str("kHISymbolicHotKeyEnabled");
    let code_key = NSString::from_str("kHISymbolicHotKeyCode");
    let modifiers_key = NSString::from_str("kHISymbolicHotKeyModifiers");
    Ok(array.iter().any(|dictionary| {
        dictionary
            .objectForKey(&enabled_key)
            .is_some_and(|enabled| enabled.boolValue())
            && dictionary
                .objectForKey(&code_key)
                .zip(dictionary.objectForKey(&modifiers_key))
                .is_some_and(|(code, modifiers)| {
                    let key_code = code.integerValue() as u16;
                    key_code == candidate_key_code
                        && normalize_carbon_modifiers(key_code, modifiers.integerValue() as u32)
                            == carbon_modifiers(candidate.mods)
                })
    }))
}

fn mac_key_code(code: Code) -> Option<u16> {
    use Code::*;
    Some(match code {
        KeyA => 0x00,
        KeyS => 0x01,
        KeyD => 0x02,
        KeyF => 0x03,
        KeyH => 0x04,
        KeyG => 0x05,
        KeyZ => 0x06,
        KeyX => 0x07,
        KeyC => 0x08,
        KeyV => 0x09,
        KeyB => 0x0b,
        KeyQ => 0x0c,
        KeyW => 0x0d,
        KeyE => 0x0e,
        KeyR => 0x0f,
        KeyY => 0x10,
        KeyT => 0x11,
        Digit1 => 0x12,
        Digit2 => 0x13,
        Digit3 => 0x14,
        Digit4 => 0x15,
        Digit6 => 0x16,
        Digit5 => 0x17,
        Equal => 0x18,
        Digit9 => 0x19,
        Digit7 => 0x1a,
        Minus => 0x1b,
        Digit8 => 0x1c,
        Digit0 => 0x1d,
        BracketRight => 0x1e,
        KeyO => 0x1f,
        KeyU => 0x20,
        BracketLeft => 0x21,
        KeyI => 0x22,
        KeyP => 0x23,
        Enter => 0x24,
        KeyL => 0x25,
        KeyJ => 0x26,
        Quote => 0x27,
        KeyK => 0x28,
        Semicolon => 0x29,
        Backslash => 0x2a,
        Comma => 0x2b,
        Slash => 0x2c,
        KeyN => 0x2d,
        KeyM => 0x2e,
        Period => 0x2f,
        Tab => 0x30,
        Space => 0x31,
        Backquote => 0x32,
        Backspace => 0x33,
        Escape => 0x35,
        CapsLock => 0x39,
        NumpadDecimal => 0x41,
        NumpadMultiply => 0x43,
        NumpadAdd => 0x45,
        NumLock => 0x47,
        AudioVolumeUp => 0x48,
        AudioVolumeDown => 0x49,
        AudioVolumeMute => 0x4a,
        NumpadDivide => 0x4b,
        NumpadEnter => 0x4c,
        NumpadSubtract => 0x4e,
        NumpadEqual => 0x51,
        Numpad0 => 0x52,
        Numpad1 => 0x53,
        Numpad2 => 0x54,
        Numpad3 => 0x55,
        Numpad4 => 0x56,
        Numpad5 => 0x57,
        Numpad6 => 0x58,
        Numpad7 => 0x59,
        Numpad8 => 0x5b,
        Numpad9 => 0x5c,
        F17 => 0x40,
        F18 => 0x4f,
        F19 => 0x50,
        F20 => 0x5a,
        F5 => 0x60,
        F6 => 0x61,
        F7 => 0x62,
        F3 => 0x63,
        F8 => 0x64,
        F9 => 0x65,
        F11 => 0x67,
        F13 => 0x69,
        F16 => 0x6a,
        F14 => 0x6b,
        F10 => 0x6d,
        F12 => 0x6f,
        F15 => 0x71,
        Insert | Help => 0x72,
        Home => 0x73,
        PageUp => 0x74,
        Delete => 0x75,
        F4 => 0x76,
        End => 0x77,
        F2 => 0x78,
        PageDown => 0x79,
        F1 => 0x7a,
        ArrowLeft => 0x7b,
        ArrowRight => 0x7c,
        ArrowDown => 0x7d,
        ArrowUp => 0x7e,
        _ => return None,
    })
}

fn normalize_carbon_modifiers(key_code: u16, modifiers: u32) -> u32 {
    const SYNTHESIZED_FUNCTION: u32 = 1 << 17;
    let has_synthesized_function = matches!(
        key_code,
        0x40 | 0x4f | 0x50 | 0x5a | 0x60..=0x67 | 0x69..=0x6b | 0x6d | 0x6f
            | 0x71..=0x7e | 0x47
    );
    if has_synthesized_function {
        modifiers & !SYNTHESIZED_FUNCTION
    } else {
        modifiers
    }
}

fn carbon_modifiers(modifiers: Modifiers) -> u32 {
    let mut flags = 0;
    if modifiers.contains(Modifiers::SHIFT) {
        flags |= 0x0200;
    }
    if modifiers.contains(Modifiers::SUPER) {
        flags |= 0x0100;
    }
    if modifiers.contains(Modifiers::ALT) {
        flags |= 0x0800;
    }
    if modifiers.contains(Modifiers::CONTROL) {
        flags |= 0x1000;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(value: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(value).unwrap()
    }

    #[test]
    fn recorded_special_keys_match_the_native_menu_equivalent() {
        assert_eq!(native_menu_key("enter").as_deref(), Some("\r"));
        assert_eq!(native_menu_key("tab").as_deref(), Some("\t"));
        assert_eq!(native_menu_key("F12").as_deref(), Some("\u{f70f}"));
        assert_eq!(native_menu_key("comma").as_deref(), Some(","));
    }

    #[test]
    fn shortcut_only_fires_on_initial_press_outside_tracking() {
        use global_hotkey::HotKeyState::{Pressed, Released};
        let stroke = key(DEFAULT_SHEET_SHORTCUT);
        let binding = hotkey(&stroke).unwrap();
        let mut runtime = ShortcutRuntime {
            slots: [
                Some(ShortcutSlot {
                    keystroke: stroke,
                    hotkey: binding,
                }),
                None,
                None,
            ],
            manager: None,
            suspended: false,
            pressed: Default::default(),
        };
        assert_eq!(
            runtime.action(binding.id(), Pressed),
            Some(StatusAction::ToggleSheet)
        );
        assert_eq!(runtime.action(binding.id(), Pressed), None);
        assert_eq!(runtime.action(binding.id(), Released), None);
        runtime.suspend();
        assert_eq!(runtime.action(binding.id(), Pressed), None);
        runtime.restore();
        assert_eq!(runtime.action(binding.id(), Released), None);
        assert_eq!(
            runtime.action(binding.id(), Pressed),
            Some(StatusAction::ToggleSheet)
        );
    }

    #[test]
    fn validates_modifiers_and_shifted_punctuation() {
        assert_eq!(hotkey(&key("ctrl-shift-cmd-v")).unwrap().key, Code::KeyV);
        assert_eq!(hotkey(&key("cmd-?")).unwrap().key, Code::Slash);
        assert_eq!(
            shortcut_label(
                &key("ctrl-shift-cmd-v"),
                hotkey(&key("ctrl-shift-cmd-v")).unwrap().mods,
            ),
            "⌃⇧⌘V"
        );
        assert_eq!(
            shortcut_label(&key("cmd-?"), hotkey(&key("cmd-?")).unwrap().mods),
            "⇧⌘/"
        );
        assert!(hotkey(&key("v")).is_err());
        assert!(hotkey(&key("shift-v")).is_err());
        assert!(hotkey(&key("fn-cmd-v")).is_err());
        assert!(hotkey(&key("f12")).is_ok());
        assert_eq!(hotkey(&key("F12")).unwrap().key, Code::F12);
        assert_eq!(hotkey(&key("cmd-comma")).unwrap().key, Code::Comma);
        assert!(conflicts_with_status_menu(HotKey::new(
            Some(Modifiers::SUPER),
            Code::KeyQ
        )));
        assert!(!conflicts_with_status_menu(HotKey::new(
            Some(Modifiers::SUPER),
            Code::KeyW
        )));
    }

    #[test]
    fn menu_symbols_follow_saved_sheet_shelf_library_bindings() {
        assert_eq!(action_for_index(0), StatusAction::ToggleSheet);
        assert_eq!(action_for_index(1), StatusAction::OpenShelf);
        assert_eq!(action_for_index(2), StatusAction::OpenLibrary);
        assert_eq!(native_menu_key("f1").as_deref(), Some("\u{f704}"));
        assert_eq!(native_menu_key("?").as_deref(), Some("/"));
        assert_eq!(normalize_carbon_modifiers(0x7a, (1 << 17) | 0x0100), 0x0100);
        assert_eq!(
            normalize_carbon_modifiers(0x00, (1 << 17) | 0x0100),
            (1 << 17) | 0x0100
        );
    }
}

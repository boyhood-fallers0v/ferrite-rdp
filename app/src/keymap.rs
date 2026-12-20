use egui::Key;
use ironrdp::input::Scancode;

pub fn is_modifier(key: Key) -> bool {
    matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
    )
}

pub fn scancode(key: Key) -> Option<Scancode> {
    let (extended, code) = match key {
        Key::ArrowDown => (true, 0x50),
        Key::ArrowLeft => (true, 0x4B),
        Key::ArrowRight => (true, 0x4D),
        Key::ArrowUp => (true, 0x48),
        Key::Escape => (false, 0x01),
        Key::Tab => (false, 0x0F),
        Key::Backspace => (false, 0x0E),
        Key::Enter => (false, 0x1C),
        Key::Space => (false, 0x39),
        Key::Insert => (true, 0x52),
        Key::Delete => (true, 0x53),
        Key::Home => (true, 0x47),
        Key::End => (true, 0x4F),
        Key::PageUp => (true, 0x49),
        Key::PageDown => (true, 0x51),
        Key::Copy => (true, 0x18),
        Key::Cut => (true, 0x17),
        Key::Paste => (true, 0x0A),
        Key::Colon => (false, 0x27),
        Key::Comma => (false, 0x33),
        Key::Backslash => (false, 0x2B),
        Key::Slash => (false, 0x35),
        Key::Pipe => (false, 0x2B),
        Key::Questionmark => (false, 0x35),
        Key::Exclamationmark => (false, 0x02),
        Key::OpenBracket => (false, 0x1A),
        Key::CloseBracket => (false, 0x1B),
        Key::OpenCurlyBracket => (false, 0x1A),
        Key::CloseCurlyBracket => (false, 0x1B),
        Key::Backtick => (false, 0x29),
        Key::Minus => (false, 0x0C),
        Key::Period => (false, 0x34),
        Key::Plus => (false, 0x0D),
        Key::Equals => (false, 0x0D),
        Key::Semicolon => (false, 0x27),
        Key::Quote => (false, 0x28),
        Key::Num0 => (false, 0x0B),
        Key::Num1 => (false, 0x02),
        Key::Num2 => (false, 0x03),
        Key::Num3 => (false, 0x04),
        Key::Num4 => (false, 0x05),
        Key::Num5 => (false, 0x06),
        Key::Num6 => (false, 0x07),
        Key::Num7 => (false, 0x08),
        Key::Num8 => (false, 0x09),
        Key::Num9 => (false, 0x0A),
        Key::A => (false, 0x1E),
        Key::B => (false, 0x30),
        Key::C => (false, 0x2E),
        Key::D => (false, 0x20),
        Key::E => (false, 0x12),
        Key::F => (false, 0x21),
        Key::G => (false, 0x22),
        Key::H => (false, 0x23),
        Key::I => (false, 0x17),
        Key::J => (false, 0x24),
        Key::K => (false, 0x25),
        Key::L => (false, 0x26),
        Key::M => (false, 0x32),
        Key::N => (false, 0x31),
        Key::O => (false, 0x18),
        Key::P => (false, 0x19),
        Key::Q => (false, 0x10),
        Key::R => (false, 0x13),
        Key::S => (false, 0x1F),
        Key::T => (false, 0x14),
        Key::U => (false, 0x16),
        Key::V => (false, 0x2F),
        Key::W => (false, 0x11),
        Key::X => (false, 0x2D),
        Key::Y => (false, 0x15),
        Key::Z => (false, 0x2C),
        Key::F1 => (false, 0x3B),
        Key::F2 => (false, 0x3C),
        Key::F3 => (false, 0x3D),
        Key::F4 => (false, 0x3E),
        Key::F5 => (false, 0x3F),
        Key::F6 => (false, 0x40),
        Key::F7 => (false, 0x41),
        Key::F8 => (false, 0x42),
        Key::F9 => (false, 0x43),
        Key::F10 => (false, 0x44),
        Key::F11 => (false, 0x57),
        Key::F12 => (false, 0x58),
        Key::F13 => (false, 0x64),
        Key::F14 => (false, 0x65),
        Key::F15 => (false, 0x66),
        Key::F16 => (false, 0x67),
        Key::F17 => (false, 0x68),
        Key::F18 => (false, 0x69),
        Key::F19 => (false, 0x6A),
        Key::F20 => (false, 0x6B),
        Key::F21 => (false, 0x6C),
        Key::F22 => (false, 0x6D),
        Key::F23 => (false, 0x6E),
        Key::F24 => (false, 0x76),
        Key::BrowserBack => (true, 0x6A),
        Key::BrowserForward => (true, 0x69),
        Key::BrowserRefresh => (true, 0x67),
        Key::BrowserSearch => (true, 0x65),
        Key::BrowserHome => (true, 0x32),
        Key::BrowserFavorites => (true, 0x66),
        Key::BrowserStop => (true, 0x68),
        Key::MediaPlayPause => (true, 0x22),
        Key::MediaTrackNext => (true, 0x19),
        Key::MediaTrackPrevious => (true, 0x10),
        Key::MediaStop => (true, 0x24),
        Key::AudioVolumeMute => (true, 0x20),
        Key::AudioVolumeDown => (true, 0x2E),
        Key::AudioVolumeUp => (true, 0x30),
        Key::LaunchMail => (true, 0x6C),
        Key::LaunchApp1 => (true, 0x6B),
        Key::LaunchApp2 => (true, 0x21),
        Key::IntlBackslash => (false, 0x56),
        Key::CapsLock => (false, 0x3A),
        Key::NumLock => (false, 0x45),
        Key::ScrollLock => (false, 0x46),
        Key::PrintScreen => (true, 0x37),
        Key::Menu => (true, 0x5D),
        Key::Eject => (true, 0x2C),
        Key::Help => (true, 0x3B),
        Key::Power => (true, 0x5E),
        Key::Sleep => (true, 0x5F),
        Key::Clear => (false, 0x45),
        Key::ShiftLeft
        | Key::ShiftRight
        | Key::ControlLeft
        | Key::ControlRight
        | Key::AltLeft
        | Key::AltRight
        | Key::SuperLeft
        | Key::SuperRight
        | Key::Fn
        | Key::Pause => return None,
        Key::F25
        | Key::F26
        | Key::F27
        | Key::F28
        | Key::F29
        | Key::F30
        | Key::F31
        | Key::F32
        | Key::F33
        | Key::F34
        | Key::F35 => return None,
    };

    Some(Scancode::from_u8(extended, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_and_navigation() {
        assert_eq!(scancode(Key::C), Some(Scancode::from_u8(false, 0x2E)));
        assert_eq!(
            scancode(Key::ArrowDown),
            Some(Scancode::from_u8(true, 0x50))
        );
        assert_eq!(scancode(Key::F12), Some(Scancode::from_u8(false, 0x58)));
    }

    #[test]
    fn ignores_modifiers_in_regular_mapping() {
        assert!(scancode(Key::ShiftLeft).is_none());
    }
}

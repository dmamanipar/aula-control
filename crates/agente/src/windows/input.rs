//! Teclado y ratón de Windows para el control remoto (F-004).
//!
//! Límites del sistema: no llega a ventanas de programas ejecutados como
//! administrador ni al escritorio seguro (UAC, Ctrl+Alt+Supr).

use aula_protocolo::v1::{self, input_event::Event, pointer_button::Button};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};

use crate::control::Input;

/// Una muesca de la rueda.
const NOTCH: i32 = 120;

#[derive(Debug)]
pub(crate) struct SystemInput;

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // Windows lee el giro como número con signo.
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Posición 0..1 sobre todos los monitores.
fn pointer(x: f32, y: f32, flags: u32) -> INPUT {
    let absolute = |v: f32| (v.clamp(0.0, 1.0) * 65_535.0).round() as i32;
    mouse(
        absolute(x),
        absolute(y),
        0,
        flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )
}

/// Código de exploración de Windows (juego 1) y si es extendido, desde el uso USB HID.
fn scan_code(usage: u32) -> Option<(u16, bool)> {
    const LETTERS: [u16; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    // De Intro (0x28) a Bloq Mayús (0x39).
    const MAIN: [u16; 18] = [
        0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, 0x33,
        0x34, 0x35, 0x3A,
    ];
    // Teclado numérico del 1 al 9, 0 y punto (0x59 a 0x63).
    const PAD: [u16; 11] = [
        0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53,
    ];
    let at = |table: &[u16], first: u32| table.get((usage - first) as usize).copied();
    let plain = |code: Option<u16>| code.map(|c| (c, false));
    let extended = |code: u16| Some((code, true));
    match usage {
        0x04..=0x1D => plain(at(&LETTERS, 0x04)),
        0x1E..=0x27 => plain(Some((usage - 0x1E) as u16 + 0x02)),
        0x28..=0x39 => plain(at(&MAIN, 0x28)),
        0x3A..=0x43 => plain(Some((usage - 0x3A) as u16 + 0x3B)),
        0x44 => Some((0x57, false)),
        0x45 => Some((0x58, false)),
        0x49 => extended(0x52),
        0x4A => extended(0x47),
        0x4B => extended(0x49),
        0x4C => extended(0x53),
        0x4D => extended(0x4F),
        0x4E => extended(0x51),
        0x4F => extended(0x4D),
        0x50 => extended(0x4B),
        0x51 => extended(0x50),
        0x52 => extended(0x48),
        0x53 => extended(0x45),
        0x54 => extended(0x35),
        0x55 => Some((0x37, false)),
        0x56 => Some((0x4A, false)),
        0x57 => Some((0x4E, false)),
        0x58 => extended(0x1C),
        0x59..=0x63 => plain(at(&PAD, 0x59)),
        0x64 => Some((0x56, false)),
        0x65 => extended(0x5D),
        0xE0 => Some((0x1D, false)),
        0xE1 => Some((0x2A, false)),
        0xE2 => Some((0x38, false)),
        0xE3 => extended(0x5B),
        0xE4 => extended(0x1D),
        0xE5 => Some((0x36, false)),
        0xE6 => extended(0x38),
        0xE7 => extended(0x5C),
        _ => None,
    }
}

fn key(key: &v1::Key) -> Vec<INPUT> {
    // Un carácter se escribe tal cual, sin depender del teclado de cada equipo.
    if !key.text.is_empty() {
        if !key.pressed {
            return Vec::new();
        }
        return key
            .text
            .encode_utf16()
            .flat_map(|unit| {
                [
                    keyboard(unit, KEYEVENTF_UNICODE),
                    keyboard(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]
            })
            .collect();
    }
    let Some((scan, extended)) = scan_code(key.usb_hid_usage) else {
        return Vec::new();
    };
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !key.pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    vec![keyboard(scan, flags)]
}

fn translate(event: &Event) -> Vec<INPUT> {
    match event {
        Event::Move(m) => vec![pointer(m.x, m.y, 0)],
        Event::Button(b) => {
            let flags = match (Button::try_from(b.button), b.pressed) {
                (Ok(Button::Left), true) => MOUSEEVENTF_LEFTDOWN,
                (Ok(Button::Left), false) => MOUSEEVENTF_LEFTUP,
                (Ok(Button::Right), true) => MOUSEEVENTF_RIGHTDOWN,
                (Ok(Button::Right), false) => MOUSEEVENTF_RIGHTUP,
                (Ok(Button::Middle), true) => MOUSEEVENTF_MIDDLEDOWN,
                (Ok(Button::Middle), false) => MOUSEEVENTF_MIDDLEUP,
                _ => return Vec::new(),
            };
            vec![pointer(b.x, b.y, flags)]
        }
        // En el contrato, `dy` positivo es hacia abajo; en Windows, hacia arriba.
        Event::Wheel(w) => [
            (w.dy.saturating_mul(-NOTCH), MOUSEEVENTF_WHEEL),
            (w.dx.saturating_mul(NOTCH), MOUSEEVENTF_HWHEEL),
        ]
        .into_iter()
        .filter(|(amount, _)| *amount != 0)
        .map(|(amount, flags)| mouse(0, 0, amount, flags))
        .collect(),
        Event::Key(k) => key(k),
    }
}

impl Input for SystemInput {
    fn inject(&self, event: &Event) {
        let inputs = translate(event);
        if inputs.is_empty() {
            return;
        }
        let size = i32::try_from(std::mem::size_of::<INPUT>()).unwrap_or(0);
        let count = u32::try_from(inputs.len()).unwrap_or(0);
        // SAFETY: `inputs` tiene `count` elementos `INPUT` inicializados, vive durante
        // la llamada y `size` es el tamaño de cada uno, como exige `SendInput`.
        let sent = unsafe { SendInput(count, inputs.as_ptr(), size) };
        if sent != count {
            tracing::debug!("Windows no admitió la entrada remota");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_keys_map_to_scan_codes() {
        assert_eq!(scan_code(0x04), Some((0x1E, false)));
        assert_eq!(scan_code(0x1D), Some((0x2C, false)));
        assert_eq!(scan_code(0x27), Some((0x0B, false)));
        assert_eq!(scan_code(0x39), Some((0x3A, false)));
        assert_eq!(scan_code(0x43), Some((0x44, false)));
        assert_eq!(scan_code(0x52), Some((0x48, true)));
        assert_eq!(scan_code(0x63), Some((0x53, false)));
        assert_eq!(scan_code(0xE6), Some((0x38, true)));
        assert_eq!(scan_code(0x46), None);
        assert_eq!(scan_code(0xFFFF), None);
    }
}

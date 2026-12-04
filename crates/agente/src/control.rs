//! Control remoto (F-004): qué se inyecta y qué queda pulsado.
//!
//! El contrato no tiene un mensaje para «tomar» o «soltar» el control. Un
//! `InputEvent` sin evento significa que el docente lo sigue teniendo; si dejan de
//! llegar, el agente lo da por soltado y suelta lo que quedara pulsado.

use std::collections::BTreeSet;
use std::fmt;

use aula_protocolo::v1::{self, input_event::Event};

/// Caracteres que puede producir una sola pulsación.
const MAX_KEY_CHARS: usize = 4;

/// Teclado y ratón del equipo. `inject` no debe bloquear.
pub trait Input: fmt::Debug + Send + Sync {
    fn inject(&self, event: &Event);
}

/// Lo pulsado a distancia, para no dejar teclas ni botones atascados.
#[derive(Debug, Default)]
pub(crate) struct Held {
    keys: BTreeSet<u32>,
    buttons: BTreeSet<i32>,
    pointer: (f32, f32),
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl Held {
    /// Deja el evento dentro de límites y anota lo que queda pulsado. `None`: se ignora.
    pub fn accept(&mut self, mut event: Event) -> Option<Event> {
        match &mut event {
            Event::Move(m) => {
                (m.x, m.y) = (unit(m.x), unit(m.y));
                self.pointer = (m.x, m.y);
            }
            Event::Button(b) => {
                if v1::pointer_button::Button::try_from(b.button).ok()?
                    == v1::pointer_button::Button::Unspecified
                {
                    return None;
                }
                (b.x, b.y) = (unit(b.x), unit(b.y));
                self.pointer = (b.x, b.y);
                if b.pressed {
                    self.buttons.insert(b.button);
                } else {
                    self.buttons.remove(&b.button);
                }
            }
            Event::Wheel(w) => {
                (w.dx, w.dy) = (w.dx.clamp(-10, 10), w.dy.clamp(-10, 10));
            }
            Event::Key(k) => {
                // La secuencia de atención segura no se puede inyectar desde aquí.
                if k.ctrl_alt_del || k.text.chars().count() > MAX_KEY_CHARS {
                    return None;
                }
                // El texto se escribe de una vez: no deja nada pulsado.
                if k.text.is_empty() {
                    if k.pressed {
                        self.keys.insert(k.usb_hid_usage);
                    } else {
                        self.keys.remove(&k.usb_hid_usage);
                    }
                }
            }
        }
        Some(event)
    }

    /// Eventos que sueltan todo lo que siga pulsado.
    pub fn release(&mut self) -> Vec<Event> {
        let (x, y) = self.pointer;
        let keys = std::mem::take(&mut self.keys).into_iter().map(|usage| {
            Event::Key(v1::Key {
                usb_hid_usage: usage,
                text: String::new(),
                pressed: false,
                ctrl_alt_del: false,
            })
        });
        let buttons = std::mem::take(&mut self.buttons).into_iter().map(|button| {
            Event::Button(v1::PointerButton {
                button,
                pressed: false,
                x,
                y,
            })
        });
        keys.chain(buttons).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(usage: u32, pressed: bool) -> Event {
        Event::Key(v1::Key {
            usb_hid_usage: usage,
            text: String::new(),
            pressed,
            ctrl_alt_del: false,
        })
    }

    #[test]
    fn what_stays_pressed_is_released_once() {
        let mut held = Held::default();
        held.accept(key(0xE0, true));
        held.accept(key(0x04, true));
        held.accept(key(0x04, false));
        held.accept(Event::Button(v1::PointerButton {
            button: 1,
            pressed: true,
            x: 2.0,
            y: f32::NAN,
        }));
        let released = held.release();
        assert_eq!(
            released,
            vec![
                key(0xE0, false),
                Event::Button(v1::PointerButton {
                    button: 1,
                    pressed: false,
                    x: 1.0,
                    y: 0.0,
                }),
            ]
        );
        assert!(held.release().is_empty());
    }

    #[test]
    fn odd_events_are_ignored() {
        let mut held = Held::default();
        let long = Event::Key(v1::Key {
            usb_hid_usage: 0,
            text: "demasiado".to_owned(),
            pressed: true,
            ctrl_alt_del: false,
        });
        assert_eq!(held.accept(long), None);
        let unknown = Event::Button(v1::PointerButton {
            button: 9,
            pressed: true,
            x: 0.0,
            y: 0.0,
        });
        assert_eq!(held.accept(unknown), None);
    }
}

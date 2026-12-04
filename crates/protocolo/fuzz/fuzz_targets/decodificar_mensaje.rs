#![no_main]

use aula_protocolo::{Channel, Decoder};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    for channel in [Channel::Control, Channel::Media, Channel::File] {
        let mut decoder = Decoder::new(channel);
        decoder.push(data);
        while let Ok(Some(_)) = decoder.next_message() {}
    }
});

//! What the Altium script writes: any input gives a circuit or an error, never a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = etchy_convert::read_altium_json(data);
});

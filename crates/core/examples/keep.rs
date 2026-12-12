//! Keep Parsec VDD's displays alive from a console, for development: ping
//! until stopped, holding the keeper's event so `vdd add` takes this for the
//! app or the service.

#[cfg(windows)]
fn main() {
    use std::sync::atomic::AtomicBool;

    let vdd = parsec_vdd::Vdd::open().expect("open Parsec VDD");
    let _mark = vdd_core::keeper::Mark::hold().expect("hold the keeper's event");
    println!("Pinging Parsec VDD; Ctrl+C to stop.");
    vdd_core::keeper::keep_alive(&vdd, &AtomicBool::new(false)).expect("ping");
}

#[cfg(not(windows))]
fn main() {}

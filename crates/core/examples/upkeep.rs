//! Keep Parsec VDD's displays in the foreground, as the service does, for
//! testing without one. Commands on stdin: `s` sleep, `r` wake, `q` stop
//! unplugging, `x` stop without. The log goes to stderr.
//!
//! `cargo run -p vdd-core --example upkeep -- [STATE FOLDER]`

#[cfg(windows)]
fn main() {
    use std::io::BufRead;
    use std::time::Duration;

    use vdd_core::upkeep::{Options, Upkeep};

    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            eprintln!("{:<5} {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }
    log::set_logger(&Stderr).unwrap();
    log::set_max_level(log::LevelFilter::Info);

    let state = std::env::args().nth(1).map(Into::into);
    let upkeep = Upkeep::start(Options { state }).unwrap();
    let control = upkeep.control();
    let mut unplug = true;
    for line in std::io::stdin().lock().lines() {
        match line.unwrap().trim() {
            "s" => {
                let out = control.suspend(Duration::from_secs(5));
                eprintln!("> suspend answered, all out: {out}");
            }
            "r" => control.resume(),
            "q" => break,
            "x" => {
                unplug = false;
                break;
            }
            _ => {}
        }
    }
    upkeep.stop(unplug);
}

#[cfg(not(windows))]
fn main() {}

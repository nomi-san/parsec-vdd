//! Plug a display bound to this process, wait, and exit without unplugging
//! it: the driver should take it away when the handle closes.

fn main() {
    #[cfg(windows)]
    match parsec_idd::Bound::plug() {
        Ok(display) => {
            println!("Plugged a bound display at slot {}", display.slot());
            std::thread::sleep(std::time::Duration::from_secs(3));
            // Leaked, not unplugged: the process ends with its handle open.
            std::mem::forget(display);
            println!("Exiting without unplugging it");
        }
        Err(error) => println!("Error: {error}"),
    }
}

//! Sunshine, the streaming host: what it knows a display by, and what it says of
//! the client that it streams to.
//!
//! On Linux it knows a display by the desktop's own name for it, on Windows by
//! an ID of its own making.

#[cfg(windows)]
mod id;

#[cfg(windows)]
pub use id::{id, id_of};

/// The mode that a stream's client asks for, such as `2340x1080@90`: Sunshine
/// tells it to the commands it runs. None where Sunshine runs none of this.
pub fn client_mode() -> Option<String> {
    mode_in(|name| std::env::var(name).ok())
}

fn mode_in(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let number = |name| {
        let number: u32 = variable(name)?.trim().parse().ok()?;
        (number > 0).then_some(number)
    };
    let (width, height) = (
        number("SUNSHINE_CLIENT_WIDTH")?,
        number("SUNSHINE_CLIENT_HEIGHT")?,
    );
    let hz = number("SUNSHINE_CLIENT_FPS")?;
    Some(format!("{width}x{height}@{hz}"))
}

/// Have `put` give a display the client's `mode`, or, where it can't have that
/// refresh rate, the size alone at the rate it has: a stream needs that more.
/// The mode it got, and why not all of it.
pub fn fit<E>(mode: &str, put: impl Fn(&str) -> Result<(), E>) -> Result<(String, Option<E>), E> {
    let Err(why) = put(mode) else {
        return Ok((mode.into(), None));
    };
    let size = mode.split('@').next().unwrap_or(mode);
    match put(size) {
        Ok(()) => Ok((size.into(), Some(why))),
        Err(_) => Err(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_without_the_clients_refresh_rate_gets_its_size() {
        let display = |has: &'static [&'static str]| {
            move |mode: &str| {
                let known = has.contains(&mode);
                known.then_some(()).ok_or(format!("no {mode}"))
            }
        };
        let got = |mode: &str, but: Option<&str>| Ok((mode.to_string(), but.map(String::from)));
        assert_eq!(
            fit("2340x1080@90", display(&["2340x1080@90", "2340x1080"])),
            got("2340x1080@90", None)
        );
        assert_eq!(
            fit("2340x1080@90", display(&["2340x1080"])),
            got("2340x1080", Some("no 2340x1080@90"))
        );
        assert_eq!(
            fit("2340x1080@90", display(&[])),
            Err("no 2340x1080@90".into())
        );
    }

    #[test]
    fn takes_the_clients_mode_where_sunshine_says_all_of_it() {
        let said = |width: &str, height: &str, fps: &str| {
            let said = [
                ("SUNSHINE_CLIENT_WIDTH", width.to_string()),
                ("SUNSHINE_CLIENT_HEIGHT", height.to_string()),
                ("SUNSHINE_CLIENT_FPS", fps.to_string()),
            ];
            mode_in(|name| {
                let value = &said.iter().find(|(known, _)| *known == name)?.1;
                (!value.is_empty()).then(|| value.clone())
            })
        };
        assert_eq!(said("2340", "1080", "90").as_deref(), Some("2340x1080@90"));
        for (width, height, fps) in [
            ("", "1080", "90"),
            ("2340", "", "90"),
            ("2340", "1080", ""),
            // What Sunshine says of a client that asked for nothing.
            ("0", "0", "0"),
            ("wide", "1080", "90"),
        ] {
            assert_eq!(said(width, height, fps), None, "{width} {height} {fps}");
        }
    }
}

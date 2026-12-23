//! How Linux asks GitHub: by `curl`, else by `wget`. Nearly every desktop has
//! one of them, and they bring the system's certificates and proxy settings.

use std::process::{Command, Stdio};

/// Each with what has it answer on its output alone, and say why it can't.
const PROGRAMS: [(&str, &[&str]); 2] = [
    (
        "curl",
        &[
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            // Before 8.16 it takes no `=` in between.
            "--max-time",
            "20",
            "--user-agent",
            "ParsecDisplay",
        ],
    ),
    (
        "wget",
        &[
            "--no-verbose",
            "--output-document=-",
            "--tries=1",
            "--timeout=20",
            "--user-agent=ParsecDisplay",
        ],
    ),
];

/// The first of them that is here.
fn found() -> Option<(&'static str, &'static [&'static str])> {
    let folders: Vec<_> = std::env::split_paths(&std::env::var_os("PATH")?).collect();
    let is_here = |name: &str| folders.iter().any(|folder| folder.join(name).is_file());
    PROGRAMS.into_iter().find(|(name, _)| is_here(name))
}

/// Whether GitHub can be asked at all.
pub fn is_here() -> bool {
    found().is_some()
}

/// A GET over HTTPS.
pub fn get(host: &str, path: &str) -> Result<String, String> {
    let (program, how) = found().ok_or("there is neither curl nor wget here")?;
    let output = Command::new(program)
        .args(how)
        .arg(format!("https://{host}{path}"))
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program} doesn't run ({error})"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(why(program, &String::from_utf8_lossy(&output.stderr)))
}

/// What it said last, without its name and a full stop, as either is added.
fn why(program: &str, said: &str) -> String {
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    let Some(last) = last else {
        return format!("{program} failed");
    };
    let last = last.trim();
    let last = last.strip_prefix(program).unwrap_or(last);
    let last = last.trim_start_matches(':').trim();
    last.trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::why;

    #[test]
    fn says_why_in_the_programs_words() {
        let curl = "curl: (6) Could not resolve host: api.github.com\n";
        assert_eq!(
            why("curl", curl),
            "(6) Could not resolve host: api.github.com"
        );
        let wget = "https://api.github.com/x:\n2026-12-23 23:59:59 ERROR 403: rate limit.\n\n";
        assert_eq!(
            why("wget", wget),
            "2026-12-23 23:59:59 ERROR 403: rate limit"
        );
        assert_eq!(why("wget", ""), "wget failed");
    }
}

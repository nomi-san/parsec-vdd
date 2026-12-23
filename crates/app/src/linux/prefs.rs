//! What the app takes from the person's session.

use crate::i18n;

/// The session's language where there is a file for it, else English.
pub fn language() -> &'static str {
    // As the system reads them: the first that is set counts.
    let names = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter();
    let mut set = names.filter_map(|name| std::env::var(name).ok());
    let session = set.find(|value| !value.is_empty());
    session.and_then(|locale| known(&locale)).unwrap_or("en")
}

/// The language a code or a locale names, such as `vi_VN.UTF-8`.
fn known(locale: &str) -> Option<&'static str> {
    let code = locale.split(['_', '.', '@']).next()?;
    let mut languages = i18n::languages().into_iter();
    languages.find_map(|(known, _)| (known == code).then_some(known))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_language_from_a_code_or_a_locale() {
        assert_eq!(known("vi"), Some("vi"));
        assert_eq!(known("vi_VN.UTF-8"), Some("vi"));
        assert_eq!(known("zh_CN"), Some("zh"));
        assert_eq!(known("C.UTF-8"), None);
        assert_eq!(known(""), None);
    }
}

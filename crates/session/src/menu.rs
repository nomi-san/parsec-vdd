//! A menu as data. What draws it is another matter: the desktop's panel, for
//! the tray's ([`crate::tray`]), or a window, for its own.

/// An entry of a menu. `P` is what a pick asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry<P> {
    /// A line between two groups.
    Line,
    /// Words that only say something.
    Title(String),
    /// Something to pick.
    Pick {
        words: String,
        pick: P,
        enabled: bool,
        /// Ticked or not; none where there's nothing to tick.
        ticked: Option<bool>,
    },
    /// Another menu beside this one.
    Below {
        words: String,
        entries: Vec<Entry<P>>,
        enabled: bool,
    },
}

impl<P> Entry<P> {
    pub fn title(words: impl Into<String>) -> Self {
        Self::Title(words.into())
    }

    pub fn pick(words: impl Into<String>, pick: P) -> Self {
        Self::Pick {
            words: words.into(),
            pick,
            enabled: true,
            ticked: None,
        }
    }

    pub fn below(words: impl Into<String>, entries: Vec<Self>) -> Self {
        Self::Below {
            words: words.into(),
            entries,
            enabled: true,
        }
    }

    /// The same entry with a place for a tick, ticked or not.
    pub fn ticked(mut self, on: bool) -> Self {
        if let Self::Pick { ticked, .. } = &mut self {
            *ticked = Some(on);
        }
        self
    }

    /// The same entry, greyed out unless `on`.
    pub fn enabled(mut self, on: bool) -> Self {
        if let Self::Pick { enabled, .. } | Self::Below { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::Entry;

    #[test]
    fn says_how_an_entry_is_only_where_it_can_be() {
        let entry = Entry::pick("Restore", 1).ticked(true).enabled(false);
        assert_eq!(
            entry,
            Entry::Pick {
                words: "Restore".into(),
                pick: 1,
                enabled: false,
                ticked: Some(true)
            }
        );
        assert_eq!(Entry::<u8>::Line.ticked(true).enabled(false), Entry::Line);
        let below = Entry::below("Options", vec![entry]).ticked(true);
        assert!(matches!(below, Entry::Below { enabled: true, .. }));
    }
}

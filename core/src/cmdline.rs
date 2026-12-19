//! The command line the boot loader passes to the core.

/// What the core should do after it has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Start normally.
    Run,
    /// Run the core's own tests, then exit.
    Test,
    /// Run the benchmarks, then exit.
    Bench,
}

/// Reads `mode=...` from the command line. Anything unrecognised means `Run`.
pub fn mode(cmdline: &str) -> Mode {
    for word in cmdline.split_ascii_whitespace() {
        match word.strip_prefix("mode=") {
            Some("test") => return Mode::Test,
            Some("bench") => return Mode::Bench,
            Some("run") => return Mode::Run,
            _ => {}
        }
    }
    Mode::Run
}

/// True if `word` appears on the command line as a whole word.
pub fn has_word(cmdline: &str, word: &str) -> bool {
    cmdline.split_ascii_whitespace().any(|w| w == word)
}

/// The number given as `key=<number>` on the command line, if any.
pub fn number(cmdline: &str, key: &str) -> Option<u64> {
    cmdline
        .split_ascii_whitespace()
        .find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_means_run() {
        assert_eq!(mode(""), Mode::Run);
    }

    #[test]
    fn picks_out_each_mode() {
        assert_eq!(mode("mode=run"), Mode::Run);
        assert_eq!(mode("mode=test"), Mode::Test);
        assert_eq!(mode("quiet  mode=bench other=1"), Mode::Bench);
    }

    #[test]
    fn finds_whole_words_only() {
        assert!(has_word("mode=run selftest=panic", "selftest=panic"));
        assert!(!has_word("mode=run selftest=panicky", "selftest=panic"));
        assert!(!has_word("", "selftest=panic"));
    }

    #[test]
    fn reads_numbers() {
        assert_eq!(number("mode=run seconds=3600", "seconds"), Some(3600));
        assert_eq!(number("seconds=60 x", "seconds"), Some(60));
        assert_eq!(number("milliseconds=5", "seconds"), None);
        assert_eq!(number("seconds=soon", "seconds"), None);
        assert_eq!(number("", "seconds"), None);
    }

    #[test]
    fn unknown_mode_means_run() {
        assert_eq!(mode("mode=banana"), Mode::Run);
        assert_eq!(mode("xmode=test"), Mode::Run);
    }
}

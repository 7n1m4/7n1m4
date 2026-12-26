// SPDX-License-Identifier: MIT
//! Metadata policy for one explicit picker and its preview. Wayland clients
//! supply their own IDs and titles; neither establishes identity or private mode.

use std::sync::LazyLock;

use regex::Regex;

const MAX_TERMS: usize = 256;
const MAX_TERM_CHARS: usize = 128;
const MAX_DRAFT_BYTES: usize = 32 * 1024;

/// A rejected draft. Neither the error nor its debug representation echoes input.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InvalidExclusions {
    /// The entire list exceeds the UTF-8 byte limit, including separators.
    #[error("Keep the exclusion list within 32 KiB.")]
    DraftTooLong,
    /// The candidate list exceeds the term limit.
    #[error("Use at most 256 exclusions.")]
    TooMany,
    /// An individual entry exceeds the character limit.
    #[error("Use at most 128 characters per exclusion.")]
    TooLong,
    /// An entry is blank or contains unsafe text.
    #[error("Use nonblank exclusions without control or formatting characters.")]
    EmptyOrUnsafe,
}

/// Immutable, in-memory exclusions for a single request. A new draft must pass
/// validation in full before it can be used for a new picker.
pub struct Exclusions {
    terms: Vec<String>,
}

impl Exclusions {
    /// Match up to 256 literal, case-insensitive substrings, trimmed at both ends.
    /// Each entry is limited to 128 Unicode characters before trimming. The
    /// list, counting one newline between entries, must fit in 32 KiB of UTF-8.
    pub fn new(entries: Vec<String>) -> Result<Self, InvalidExclusions> {
        Self::from_terms(entries)
    }

    /// Parse a newline-separated draft of at most 32 KiB. Only an entirely
    /// empty draft clears all custom terms; blank lines are not ignored.
    pub fn parse(text: &str) -> Result<Self, InvalidExclusions> {
        if text.len() > MAX_DRAFT_BYTES {
            return Err(InvalidExclusions::DraftTooLong);
        }
        if text.ends_with('\n') {
            return Err(InvalidExclusions::EmptyOrUnsafe);
        }
        Self::from_terms(text.lines())
    }

    fn from_terms<T: AsRef<str>>(
        entries: impl IntoIterator<Item = T>,
    ) -> Result<Self, InvalidExclusions> {
        let mut policy = Self { terms: Vec::new() };
        let mut term_bytes = 0;
        for entry in entries {
            let term = entry.as_ref();
            if policy.terms.len() == MAX_TERMS {
                return Err(InvalidExclusions::TooMany);
            }
            if term.chars().nth(MAX_TERM_CHARS).is_some() {
                return Err(InvalidExclusions::TooLong);
            }
            term_bytes += term.len();
            // Each preceding term contributes one separating newline.
            if term_bytes + policy.terms.len() > MAX_DRAFT_BYTES {
                return Err(InvalidExclusions::DraftTooLong);
            }
            if !usable(term) {
                return Err(InvalidExclusions::EmptyOrUnsafe);
            }
            policy.terms.push(term.trim().to_lowercase());
        }
        Ok(policy)
    }
}

fn usable(text: &str) -> bool {
    // Reject controls, formatting (including bidi overrides and zero-width
    // joins), Unicode line breaks and lossy decoding, rather than stripping them.
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\x{FFFD}]").expect("valid metadata character classes")
    });
    !text.trim().is_empty() && !UNSAFE.is_match(text)
}

#[cfg(any(target_os = "linux", test))]
impl Exclusions {
    pub(super) fn app_label(&self, app_id: &str) -> Option<&'static str> {
        let product = product_label(app_id)?;
        (!self.excluded(app_id) && !self.excluded(product)).then_some(product)
    }

    // Classify each title event immediately. Never keep a title to await an ID.
    pub(super) fn title_allowed(&self, title: &str) -> bool {
        title.len() <= super::MAX_LABEL_BYTES
            && usable(title)
            && title.chars().any(char::is_alphanumeric)
            && !self.excluded(title)
    }

    fn excluded(&self, text: &str) -> bool {
        // These clues are conservative, not a promise that every private tab
        // or localized credential prompt identifies itself in its title.
        const ALWAYS: &[&str] = &[
            "keepass",
            "1password",
            "bitwarden",
            "secret-service",
            "secret service",
            "secretservice",
            "lastpass",
            "dashlane",
            "proton pass",
            "password",
            "passphrase",
            "passcode",
            "passkey",
            "credential",
            "authenticator",
            "keychain",
            "keyring",
            "vault",
            "sign in",
            "sign-in",
            "login",
            "log in",
            "bank",
            "wallet",
            "credit card",
            "debit card",
            "private",
            "incognito",
            "incógnito",
        ];
        let folded = text.trim().to_lowercase();
        matches!(
            folded.as_str(),
            "unknown"
                | "(unknown)"
                | "unknown window"
                | "untitled"
                | "unavailable"
                | "n/a"
                | "none"
                | "null"
        ) || ALWAYS.iter().any(|term| folded.contains(term))
            || self.terms.iter().any(|term| folded.contains(term))
    }
}

/// Only for identifying colliding picker rows, including excluded siblings.
/// Publishing a label additionally requires both app and title policy approval.
#[cfg(any(target_os = "linux", test))]
pub(super) fn product_label(app_id: &str) -> Option<&'static str> {
    // Never derive a label from a title, identifier suffix, path or hostname.
    const PRODUCTS: &[(&str, &[&str])] = &[
        (
            "Firefox",
            &["firefox", "firefox-esr", "org.mozilla.firefox"],
        ),
        (
            "Chromium",
            &["chromium", "chromium-browser", "org.chromium.chromium"],
        ),
        (
            "Chrome",
            &["google-chrome", "google-chrome-stable", "com.google.chrome"],
        ),
        ("Brave", &["brave-browser", "com.brave.browser"]),
        (
            "Microsoft Edge",
            &[
                "microsoft-edge",
                "microsoft-edge-stable",
                "com.microsoft.edge",
            ],
        ),
        ("Thunderbird", &["thunderbird", "org.mozilla.thunderbird"]),
        ("Kate", &["kate", "org.kde.kate"]),
        ("Dolphin", &["dolphin", "org.kde.dolphin"]),
        ("Files", &["nautilus", "org.gnome.nautilus"]),
        ("Text Editor", &["org.gnome.texteditor"]),
        ("Visual Studio Code", &["code", "com.visualstudio.code"]),
        ("Code - OSS", &["code-oss"]),
        ("VSCodium", &["codium", "com.vscodium.codium"]),
        ("Zed", &["zed", "dev.zed.zed"]),
        ("Konsole", &["konsole", "org.kde.konsole"]),
        ("Terminal", &["gnome-terminal", "org.gnome.terminal"]),
        ("Console", &["kgx", "org.gnome.console"]),
        ("Alacritty", &["alacritty", "org.alacritty.alacritty"]),
        ("Ghostty", &["ghostty", "com.mitchellh.ghostty"]),
        ("Kitty", &["kitty", "net.kovidgoyal.kitty"]),
        ("Foot", &["foot"]),
    ];
    if app_id.len() > super::MAX_LABEL_BYTES {
        return None;
    }
    PRODUCTS.iter().find_map(|&(label, aliases)| {
        aliases
            .iter()
            .any(|id| app_id.eq_ignore_ascii_case(id))
            .then_some(label)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_on_exclusions_block_credentials_and_private_titles() {
        for policy in [
            Exclusions::parse("notes").unwrap(),
            Exclusions::parse("").unwrap(),
        ] {
            assert_eq!(policy.app_label("firefox"), Some("Firefox"));
            assert!(policy.title_allowed("Project overview"));
            for title in [
                "KeePassXC",
                "Profile - 1Password 8",
                "My BitWARDEN",
                "Secret-SERVICE-tui",
                "Reset PASSWORD",
                "Credential Manager",
                "Banking portal",
                "Private Browsing",
                "New InPrivate tab",
                "INCOGNITO mode",
                "Unlock keyring",
                "My credit card",
            ] {
                assert!(!policy.title_allowed(title));
            }
        }
    }

    #[test]
    fn custom_exclusions_match_substrings_of_ids_products_and_titles() {
        let policy = Exclusions::parse("  MOzil  \r\nstudio CODE\n  Café Notes ").unwrap();
        assert_eq!(policy.app_label("org.mozilla.firefox"), None);
        assert_eq!(policy.app_label("firefox"), Some("Firefox"));
        assert_eq!(product_label("org.mozilla.firefox"), Some("Firefox"));
        assert_eq!(policy.app_label("code"), None);
        assert!(!policy.title_allowed("Planning — CAFÉ NOTES — Editor"));
        assert!(policy.title_allowed("Planning — Café menu"));

        let replacement = Exclusions::new(vec!["kAt".into()]).unwrap();
        assert_eq!(
            replacement.app_label("org.mozilla.firefox"),
            Some("Firefox")
        );
        assert_eq!(replacement.app_label("org.kde.kate"), None);
        assert!(!replacement.title_allowed("Bitwarden — Editor"));
        assert_eq!(
            Exclusions::parse("").unwrap().app_label("kate"),
            Some("Kate")
        );
    }

    #[test]
    fn invalid_edits_never_weaken_existing_exclusions() {
        for letter in ["x", "é"] {
            let limit = Exclusions::new(vec![letter.repeat(128), "kate".into()]).unwrap();
            assert_eq!(limit.app_label("kate"), None);
            assert_eq!(
                Exclusions::new(vec![letter.repeat(129)]).err(),
                Some(InvalidExclusions::TooLong)
            );
        }
        for blank in ["", "   ", "\t\n "] {
            for entries in [vec![blank.into()], vec!["ok".into(), blank.into()]] {
                assert_eq!(
                    Exclusions::new(entries).err(),
                    Some(InvalidExclusions::EmptyOrUnsafe)
                );
            }
        }
        let padded = Exclusions::new(vec!["  bank  ".into(), "  KaTe  ".into()]).unwrap();
        assert_eq!(padded.app_label("kate"), None);

        let mut terms: Vec<_> = (0..255).map(|i| format!("app{i}")).collect();
        terms.push("mozillA".to_owned());
        let policy = Exclusions::new(terms).unwrap();
        assert!(!policy.title_allowed("app0 window"));
        assert_eq!(policy.app_label("org.mozilla.firefox"), None);
        assert!(!policy.title_allowed("KeePassXC"));
        let over = (0..257).map(|i| format!("b{i}")).collect();
        let error = Exclusions::new(over).err().unwrap();
        assert_eq!(error, InvalidExclusions::TooMany);
        assert!(error.to_string().contains("256"));
        // A rejected candidate cannot change an already constructed policy.
        assert!(!policy.title_allowed("app0 window"));
        assert_eq!(policy.app_label("org.mozilla.firefox"), None);
        assert!(!policy.title_allowed("KeePassXC"));
        assert!(policy.title_allowed("b0 thing"));
    }

    #[test]
    fn pasted_drafts_reject_invalid_lines_and_excess_bytes_without_truncating() {
        for draft in [
            " ",
            "kate\n",
            "kate\n \ncode",
            "a\tb",
            "bad\u{202e}term",
            "a\u{fffd}b",
        ] {
            assert_eq!(
                Exclusions::parse(draft).err(),
                Some(InvalidExclusions::EmptyOrUnsafe)
            );
        }
        let mut full = vec!["x".repeat(127); 256];
        full[0].push('x');
        assert!(Exclusions::parse(&full.join("\n")).is_ok());
        assert!(Exclusions::new(full.clone()).is_ok());
        full[1].push('x');
        assert_eq!(
            Exclusions::parse(&full.join("\n")).err(),
            Some(InvalidExclusions::DraftTooLong)
        );
        assert_eq!(
            Exclusions::new(full).err(),
            Some(InvalidExclusions::DraftTooLong)
        );
        assert_eq!(
            Exclusions::new(vec!["é".repeat(128); 128]).err(),
            Some(InvalidExclusions::DraftTooLong)
        );
    }

    #[test]
    fn only_recognized_products_can_label_windows() {
        let policy = Exclusions::new(Vec::new()).unwrap();
        assert_eq!(policy.app_label("org.KDE.Kate"), Some("Kate"));
        assert_eq!(policy.app_label("code"), Some("Visual Studio Code"));
        assert_eq!(policy.app_label("Google-Chrome-Stable"), Some("Chrome"));
        for id in [
            "",
            " ",
            "unknown",
            "Anima",
            "custom.Editor",
            "private.firefox",
            "org.mozilla.firefox.secret",
            "firefox\u{fffd}",
            "\u{202e}kate",
            "/home/user/kitty",
        ] {
            assert_eq!(policy.app_label(id), None);
        }
    }

    #[test]
    fn malformed_metadata_cannot_be_exposed() {
        let policy = Exclusions::parse("").unwrap();
        assert_eq!(policy.app_label("firefox"), Some("Firefox"));
        for title in [
            "",
            "   ",
            "(unknown)",
            "N/A",
            "...",
            "a\0b",
            "a\nb",
            "ab\u{202e}cd",
            "pri\u{200b}vate",
            "pa\u{fffd}ssword",
        ] {
            assert!(!policy.title_allowed(title));
        }
        assert!(policy.title_allowed(&"é".repeat(64)));
        assert!(!policy.title_allowed(&"é".repeat(65)));
    }
}

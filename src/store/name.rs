// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines the validated name shared by Local Customers, Local Projects and Local Activities.
//!
//! A [`Name`] is one segment of an Activity Path: an ASCII letter, then only ASCII letters, digits,
//! `-`, `_` or `.`, 2 to 150 characters in all. Those limits fit a Kimai server's and keep a name
//! easy to type in a shell. A name is compared ignoring ASCII case, through [`Name::matches`], but
//! always shown as it was typed.

use core::fmt::{self, Display};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// The fewest characters a name may have.
const MIN_LEN: usize = 2;

/// The most characters a name may have.
const MAX_LEN: usize = 150;

/// The separator between the segments of an Activity Path.
pub(crate) const SEPARATOR: char = '/';

/// A validated name for a Local Customer, Local Project or Local Activity.
///
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Name(String);

impl Name {
    /// Validates `n` as a name. See the module docs for the rules.
    ///
    pub(crate) fn new(n: impl Into<String>) -> Result<Self> {
        let name = n.into();

        if name.contains(SEPARATOR) {
            bail!("invalid name '{name}': a name is a single segment and cannot contain '/'");
        }

        if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            bail!("invalid name '{name}': a name must start with an ASCII letter");
        }

        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            bail!(
                "invalid name '{name}': a name may only contain ASCII letters, digits, '-', '_' \
                 and '.'"
            );
        }

        if !(MIN_LEN..=MAX_LEN).contains(&name.len()) {
            bail!("invalid name '{name}': a name must be {MIN_LEN} to {MAX_LEN} characters long");
        }

        Ok(Self(name))
    }

    /// Returns the name as typed.
    ///
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns whether `other` is this name, ignoring ASCII case.
    ///
    pub(crate) fn matches(&self, other: &str) -> bool {
        self.0.eq_ignore_ascii_case(other)
    }
}

impl Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Name {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl From<Name> for String {
    fn from(value: Name) -> Self {
        value.0
    }
}

// -------------------------------------------------------------------------------------------------
// END OF LOGIC - MODULE UNIT TESTS BELOW HERE
// -------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn rejection(n: &str) -> String {
        Name::new(n).expect_err(n).to_string()
    }

    #[test]
    fn valid_names_are_accepted_and_keep_their_case() {
        for n in [
            "ab",
            "Acme",
            "web-site_2.0",
            &format!("a{}", "b".repeat(149)),
        ] {
            assert_eq!(Name::new(n).unwrap().as_str(), n);
        }
    }

    #[test]
    fn a_slash_is_rejected_as_a_path() {
        assert!(rejection("acme/website").contains("cannot contain '/'"));
    }

    #[test]
    fn a_leading_digit_or_symbol_is_rejected() {
        assert!(rejection("2acme").contains("must start with an ASCII letter"));
        assert!(rejection("-acme").contains("must start with an ASCII letter"));
        assert!(rejection("").contains("must start with an ASCII letter"));
    }

    #[test]
    fn spaces_and_non_ascii_are_rejected() {
        assert!(rejection("my project").contains("may only contain"));
        assert!(rejection("caf\u{e9}").contains("may only contain"));
    }

    #[test]
    fn names_outside_2_to_150_characters_are_rejected() {
        assert!(rejection("a").contains("2 to 150 characters"));
        assert!(rejection(&"a".repeat(151)).contains("2 to 150 characters"));
    }

    #[test]
    fn names_match_ignoring_case() {
        let name = Name::new("Acme").unwrap();

        assert!(name.matches("acme"));
        assert!(name.matches("ACME"));
        assert!(!name.matches("acm"));
        assert_eq!(name.to_string(), "Acme");
    }
}

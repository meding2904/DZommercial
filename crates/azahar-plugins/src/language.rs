//! The storefront languages a plugin can translate for.

use std::fmt;

/// A supported storefront language.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Language {
    #[default]
    English,
    French,
    Arabic,
}

impl Language {
    pub const SUPPORTED: [Self; 3] = [Self::English, Self::French, Self::Arabic];

    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::French => "fr",
            Self::Arabic => "ar",
        }
    }

    /// Reads a language tag such as `fr`, `fr-DZ` or `ar_EG`. Unknown tags
    /// return `None` so the caller can keep looking through its fallbacks.
    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Self::English),
            "fr" => Some(Self::French),
            "ar" => Some(Self::Arabic),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Arabic)
    }

    /// Picks the string for this language. Plugin authors can keep their
    /// translations next to the call instead of building a map.
    #[must_use]
    pub fn pick<'a>(self, english: &'a str, french: &'a str, arabic: &'a str) -> &'a str {
        match self {
            Self::English => english,
            Self::French => french,
            Self::Arabic => arabic,
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_accept_region_and_script_suffixes() {
        assert_eq!(Language::from_tag("en"), Some(Language::English));
        assert_eq!(Language::from_tag("fr-DZ"), Some(Language::French));
        assert_eq!(Language::from_tag("ar_EG"), Some(Language::Arabic));
        assert_eq!(Language::from_tag("AR"), Some(Language::Arabic));
        assert_eq!(Language::from_tag("de"), None);
        assert_eq!(Language::from_tag(""), None);
    }

    #[test]
    fn arabic_is_the_rtl_language() {
        assert!(Language::Arabic.is_rtl());
        assert!(!Language::French.is_rtl());
        assert_eq!(Language::default(), Language::English);
    }

    #[test]
    fn pick_returns_the_requested_translation() {
        assert_eq!(Language::French.pick("Size", "Taille", "المقاس"), "Taille");
        assert_eq!(Language::Arabic.pick("Size", "Taille", "المقاس"), "المقاس");
    }
}

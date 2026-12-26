//! GitHub's `:name:` emoji, which other hosts share. The names are from emojibase-data 18.0.0,
//! under the MIT license in emoji.LICENSE.

use std::collections::HashMap;
use std::sync::LazyLock;

/// One emoji a line, then its names.
static NAMES: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    let lines = include_str!("emoji.txt").lines().filter_map(|line| line.split_once(' '));
    lines.flat_map(|(emoji, names)| names.split(' ').map(move |name| (name, emoji))).collect()
});

/// Whether a host shows them.
pub fn is_known_to(provider: &str) -> bool {
    matches!(provider, "github" | "gitlab" | "forgejo" | "bitbucket-data-center")
}

/// The emoji that `text` starts with the name of, and how long the name is with its colons.
pub fn named(text: &str) -> Option<(&'static str, usize)> {
    let (name, _) = text.strip_prefix(':')?.split_once(':')?;
    Some((NAMES.get(name)?, name.len() + 2))
}

#[cfg(test)]
mod tests {
    use crate::comment_preview as in_line;

    #[test]
    fn a_colon_closes_one_name_only() {
        assert_eq!(
            in_line(":tada:tada: at 10:30:15 :custom:", "github"),
            "🎉tada: at 10:30:15 :custom:"
        );
        assert_eq!(in_line(":+1: `:+1:` :+1:", "gitlab"), "👍 :+1: 👍");
        assert_eq!(in_line(":+1:", "bitbucket"), ":+1:");
        assert_eq!(in_line("``:+1:``", "github"), ":+1:");
        assert_eq!(in_line("```sh\n:tada:\n```", "github"), ":tada:");
        assert_eq!(in_line(":heart:", "github"), "\u{2764}\u{fe0f}");
    }
}

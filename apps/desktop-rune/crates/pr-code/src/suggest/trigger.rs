//! What is being typed, and what taking a suggestion does to it. Ported from
//! `packages/shared/src/pullRequestComposerTrigger.ts`.

use std::ops::Range;

use t3_composer_menus::fold::{is_alphanumeric, is_mark, is_script_punctuation};

/// A person, issue or pull request being typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// `@`, `#` or `!`.
    pub sigil: char,
    pub query: String,
    /// From its sigil to the caret.
    pub range: Range<usize>,
}

impl Trigger {
    pub fn typed(&self) -> String {
        format!("{}{}", self.sigil, self.query)
    }
}

fn is_boundary(c: char) -> bool {
    c.is_whitespace() || is_script_punctuation(c)
}

/// Reads what is typed right before the caret. `sigils` are the ones the host can complete.
pub fn detect(text: &str, caret: usize, sigils: &str) -> Option<Trigger> {
    let (before, after) = text.split_at_checked(caret)?;
    let next = after.chars().next();
    let closes = next == Some(')');
    if !closes && next.is_some_and(|c| !is_boundary(c)) {
        return None;
    }
    let start = before.char_indices().rev().find(|(_, c)| is_boundary(*c));
    let start = start.map_or(0, |(at, c)| at + c.len_utf8());
    let word = &before[start..];
    // Only a person may open parentheses: `(#12` is as likely where a link leads.
    let opened = word.len() - word.trim_start_matches('(').len();
    let rest = &word[opened..];
    let sigil = rest.chars().next().filter(|c| sigils.contains(*c))?;
    if sigil != '@' && (opened > 0 || closes) {
        return None;
    }
    let query = &rest[1..];
    let extra = if sigil == '@' { "_.-" } else { "_-" };
    let holds = |c: char| is_alphanumeric(c) || is_mark(c) || extra.contains(c);
    let starts = |c: char| is_alphanumeric(c) || c == '_' || (c == '-' && sigil != '@');
    let is_query = query.chars().all(holds) && query.chars().next().is_none_or(starts);
    is_query.then(|| Trigger { sigil, query: query.to_owned(), range: start + opened..caret })
}

/// Puts `token` in place of what was typed, and a space after it unless one is there or a mark
/// follows. Returns what to insert, and how far past it the caret goes.
pub fn insertion(text: &str, trigger: &Trigger, token: &str) -> (String, usize) {
    match text[trigger.range.end..].chars().next() {
        Some(' ' | '\t') => (token.to_owned(), 1),
        Some(c) if c == ')' || is_script_punctuation(c) => (token.to_owned(), 0),
        _ => (format!("{token} "), 0),
    }
}

/// `007` finds number 7.
pub fn number(query: &str) -> &str {
    let is_number = !query.is_empty() && query.bytes().all(|byte| byte.is_ascii_digit());
    match query.trim_start_matches('0') {
        "" if is_number => "0",
        short if is_number => short,
        _ => query,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` is the caret.
    fn typed(text: &str) -> Option<(char, String)> {
        let caret = text.find('|').unwrap();
        let trigger = detect(&text.replace('|', ""), caret, "@#!")?;
        Some((trigger.sigil, trigger.query))
    }

    #[test]
    fn only_what_is_typed_at_the_caret_counts() {
        let is = |text: &str, sigil: char, query: &str| {
            assert_eq!(typed(text), Some((sigil, query.to_owned())), "{text}");
        };
        is("@|", '@', "");
        is("thanks @ada|", '@', "ada");
        is("(cc @ada.b-c|)", '@', "ada.b-c");
        is("((@ada| said", '@', "ada");
        is("\u{ff08}@佐藤|\u{3002}", '@', "佐藤");
        is("fixes #12| and", '#', "12");
        is("see !-x|", '!', "-x");
        for text in ["a@b|", "@ad|a", "(#12|", "#12|)", "@-a|", "##1|", "@a/b|", "x |", "\\@a|"] {
            assert_eq!(typed(text), None, "{text}");
        }
        assert_eq!(detect("#1", 2, "@"), None);
    }

    #[test]
    fn a_taken_name_leaves_one_space() {
        let take = |text: &str| {
            let caret = text.find('|').unwrap();
            let mut text = text.replace('|', "");
            let trigger = detect(&text, caret, "@#").unwrap();
            let (words, past) = insertion(&text, &trigger, "@ada");
            text.replace_range(trigger.range.clone(), &words);
            text.insert(trigger.range.start + words.len() + past, '|');
            text
        };
        assert_eq!(take("hi @a|"), "hi @ada |");
        assert_eq!(take("hi @a| there"), "hi @ada |there");
        assert_eq!(take("(@a|)"), "(@ada|)");
        assert_eq!(take("@a|\nb"), "@ada |\nb");
    }

    #[test]
    fn numbers_lose_their_zeros() {
        assert_eq!([number("007"), number("0"), number("0a"), number("")], ["7", "0", "0a", ""]);
    }
}

//! What a host turns into links in plain text: `#12`, `@name` and commit ids. Ported from
//! `source-control-github` and `source-control-gitlab`; other hosts link nothing on their own.

use crate::page::Page;

/// The shortest id of a commit, and how much of a longer one is shown.
const SHORT: usize = 7;
const FULL: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub struct Reference {
    /// How much of the text it takes up.
    pub length: usize,
    pub label: String,
    pub url: String,
    pub is_commit: bool,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The length of what `text` starts with, as far as `holds`.
fn run(text: &str, holds: impl Fn(char) -> bool) -> usize {
    text.find(|c| !holds(c)).unwrap_or(text.len())
}

/// `12` at the start of `text`. A number does not start with 0.
fn number(text: &str) -> Option<&str> {
    let digits = &text[..run(text, |c| c.is_ascii_digit())];
    (!digits.is_empty() && !digits.starts_with('0')).then_some(digits)
}

/// Whether a reference may end here. Underscores before a space only close emphasis.
fn ends(after: &str) -> bool {
    !after.trim_start_matches('_').starts_with(is_word)
}

/// A commit id at the start of `text`, unless it is part of a file name, a range or another word.
fn commit(text: &str) -> Option<&str> {
    let id = &text[..run(text, |c| c.is_ascii_hexdigit())];
    let after = &text[id.len()..];
    let dots = run(after, |c| c == '.');
    let goes_on = after.starts_with(['/', '\\', '@', '-'])
        || ((1..=3).contains(&dots) && after[dots..].starts_with(is_word));
    // Only digits are a number far more often than a commit.
    let is_id =
        (SHORT..=FULL).contains(&id.len()) && id.contains(|c: char| c.is_ascii_alphabetic());
    (is_id && !goes_on && ends(after)).then_some(id)
}

/// Reads a reference at the start of `rest`, which follows `before` on its line.
pub fn read(page: &Page<'_>, before: &str, rest: &str) -> Option<Reference> {
    let gitlab = match page.provider {
        "github" => false,
        "gitlab" => true,
        _ => return None,
    };
    let bare = before.trim_end_matches('_');
    if bare.ends_with(|c| is_word(c) || matches!(c, '.' | '/' | '\\' | '-')) {
        return None;
    }
    let repository = page.repository_url()?;
    let origin_end = repository.find("://")? + 3;
    let slash = repository[origin_end..].find('/')? + origin_end;
    let (origin, path) = (&repository[..slash], &repository[slash + 1..]);
    let (owner, name) = path.rsplit_once('/')?;
    let below = if gitlab { "/-" } else { "" };

    let project = |qualifier: &str| match qualifier {
        "" => format!("{origin}/{path}{below}"),
        full if full.contains('/') => format!("{origin}/{full}{below}"),
        // GitHub reads a lone word as someone's fork, GitLab as a project beside this one.
        beside if gitlab => format!("{origin}/{owner}/{beside}{below}"),
        fork => format!("{origin}/{fork}/{name}{below}"),
    };
    let link = |length: usize, url: String| {
        Some(Reference { length, label: rest[..length].to_owned(), url, is_commit: false })
    };
    let to_commit = |qualifier: &str, id: &str| {
        let at = if qualifier.is_empty() { "" } else { "@" };
        Some(Reference {
            length: qualifier.len() + at.len() + id.len(),
            label: format!("{qualifier}{at}{}", &id[..SHORT]),
            url: format!("{}/commit/{id}", project(qualifier)),
            is_commit: true,
        })
    };

    if let Some(after) = rest.strip_prefix('@') {
        let person = mention(after, gitlab, before.ends_with('_'))?;
        // `@pytest.mark` and `@angular/*` name nobody, nor does `x[bot]@users.noreply.github.com`.
        let left = &after[person.len()..];
        let file = left.strip_prefix('.').is_some_and(|left| left.starts_with(is_word));
        let nobody = if gitlab {
            person.eq_ignore_ascii_case("all") || before.to_ascii_lowercase().ends_with("[bot]")
        } else {
            !person.contains('/') && (left.starts_with(['/', '[']) || file)
        };
        if nobody || !ends(left) {
            return None;
        }
        let team = person.split_once('/').filter(|_| !gitlab);
        return link(
            person.len() + 1,
            match team {
                Some((organization, team)) => format!("{origin}/orgs/{organization}/teams/{team}"),
                None => format!("{origin}/{person}"),
            },
        );
    }
    if let Some(inner) = rest.strip_prefix("[issue:").filter(|_| gitlab) {
        let inner = &inner[..inner.find(']')?];
        let (qualifier, digits) = inner.rsplit_once('/').unwrap_or(("", inner));
        let issue = number(digits).filter(|number| number.len() == digits.len())?;
        let is_project = qualifier.is_empty() || is_qualifier(qualifier, gitlab);
        return is_project.then(|| {
            link("[issue:]".len() + inner.len(), format!("{}/issues/{issue}", project(qualifier)))
        })?;
    }
    let prefixed = match rest.get(..3) {
        Some("GL-") => gitlab,
        Some(start) => !gitlab && start.eq_ignore_ascii_case("GH-"),
        None => false,
    };
    if prefixed && let Some(issue) = number(&rest[3..]).filter(|it| ends(&rest[3 + it.len()..])) {
        return link(3 + issue.len(), format!("{}/issues/{issue}", project("")));
    }

    let length = run(rest, |c| is_word(c) || matches!(c, '.' | '-' | '/'));
    let (qualifier, after) = rest.split_at(length);
    if qualifier.is_empty() || is_qualifier(qualifier, gitlab) {
        let kind = match after.chars().next() {
            Some('#') => Some("issues"),
            Some('!') if gitlab => Some("merge_requests"),
            _ => None,
        };
        if let Some(kind) = kind {
            let number = number(&after[1..]).filter(|number| ends(&after[1 + number.len()..]))?;
            let url = format!("{}/{kind}/{number}", project(qualifier));
            return link(length + 1 + number.len(), url);
        }
        if let Some(id) = after.strip_prefix('@').and_then(commit) {
            return to_commit(qualifier, id);
        }
    }
    if before.ends_with('#') { None } else { to_commit("", commit(rest)?) }
}

/// Whether `text` can name the repository of a reference.
fn is_qualifier(text: &str, gitlab: bool) -> bool {
    let parts = text.split('/').count();
    let whole = text.split('/').all(|part| !part.is_empty());
    whole && (gitlab || parts == 2 || (parts == 1 && !text.contains('.')))
}

/// The person or group at the start of `text`, without the marks that end a sentence.
fn mention(text: &str, gitlab: bool, emphasized: bool) -> Option<&str> {
    let holds =
        |c: char| c.is_ascii_alphanumeric() || c == '-' || (gitlab && matches!(c, '_' | '.'));
    let mut length = 0;
    for part in 0.. {
        let from = if part == 0 { 0 } else { length + 1 };
        if part > 0 && (!text[length..].starts_with('/') || (part > 1 && !gitlab)) {
            break;
        }
        let name = &text[from..];
        let name = name[..run(name, holds)].trim_end_matches(['.', '-']);
        let name = if emphasized { name.trim_end_matches('_') } else { name };
        if !name.starts_with(is_word) {
            break;
        }
        length = from + name.len();
    }
    (length > 0).then(|| &text[..length])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every reference in `text`, read from left to right as a line is.
    fn all(provider: &str, url: &str, text: &str) -> Vec<(String, String)> {
        let page = Page::new(provider, url, "local");
        let (mut found, mut at) = (Vec::new(), 0);
        while let Some(c) = text[at..].chars().next() {
            match read(&page, &text[..at], &text[at..]) {
                Some(it) => {
                    at += it.length;
                    found.push((it.label, it.url));
                }
                None => at += c.len_utf8(),
            }
        }
        found
    }

    #[track_caller]
    fn github(text: &str, expected: &[(&str, &str)]) {
        let found = all("github", "https://github.com/team/repo/pull/8", text);
        let expected = expected
            .iter()
            .map(|(label, path)| ((*label).to_owned(), format!("https://github.com/{path}")));
        assert_eq!(found, expected.collect::<Vec<_>>());
    }

    #[test]
    fn github_links_issues_commits_and_people() {
        github(
            "Closes #123, fixes other/project#9; other#4 @julius @team/mobile abc1234 \
             other/project@abcdef1 deadbeef@cafebabe GH-26 gh-27",
            &[
                ("#123", "team/repo/issues/123"),
                ("other/project#9", "other/project/issues/9"),
                ("other#4", "other/repo/issues/4"),
                ("@julius", "julius"),
                ("@team/mobile", "orgs/team/teams/mobile"),
                ("abc1234", "team/repo/commit/abc1234"),
                ("other/project@abcdef1", "other/project/commit/abcdef1"),
                ("deadbeef@cafebab", "deadbeef/repo/commit/cafebabe"),
                ("GH-26", "team/repo/issues/26"),
                ("gh-27", "team/repo/issues/27"),
            ],
        );
        github(
            "Fixed in abcdef1. (see abcdef2) _abcdef3_ abcdef4... @ada-, @bob. (@eve)",
            &[
                ("abcdef1", "team/repo/commit/abcdef1"),
                ("abcdef2", "team/repo/commit/abcdef2"),
                ("abcdef3", "team/repo/commit/abcdef3"),
                ("abcdef4", "team/repo/commit/abcdef4"),
                ("@ada", "ada"),
                ("@bob", "bob"),
                ("@eve", "eve"),
            ],
        );
    }

    #[test]
    fn github_leaves_what_only_looks_like_one() {
        github(
            r"https://example.com/#123 user@example.com renovate[bot]@users.noreply.github.com \
              @pytest.mark.skip @angular/* deadbeef@example.com \#123 1234567 issue#x a#1b \
              #1a2b3c4d #000000cc #ff00aa80 #deadbeef 550e8400-e29b-41d4-a716-446655440000 \
              deadbeef.png deadbeef.1 abcdef01/index.ts abcdef01\index.ts deadbeef-rc1 \
              other@deadbeef.png other@deadbeef-rc1 other/project@deadbeef.png \
              deadbeef@deadbeef-rc1 deadbeef..cafebabe deadbeef...cafebabe deadbeef..HEAD HIGH-5 \
              gh-pages GH-0 GH-26x xGH-31 dot.ted#4",
            &[],
        );
    }

    #[test]
    fn gitlab_reads_paths_of_any_depth_and_merge_requests() {
        let url = "https://gitlab.example.com/group/sub/app/-/merge_requests/8";
        let text = "#12 !13 web!4 top/a/b#5 @group/sub @all abcdef1 GL-7 gl-7 [issue:9] \
                    [issue:lib/10] a#1b _@some_one_";
        let base = "https://gitlab.example.com/";
        let expected = [
            ("#12", "group/sub/app/-/issues/12"),
            ("!13", "group/sub/app/-/merge_requests/13"),
            ("web!4", "group/sub/web/-/merge_requests/4"),
            ("top/a/b#5", "top/a/b/-/issues/5"),
            ("@group/sub", "group/sub"),
            ("abcdef1", "group/sub/app/-/commit/abcdef1"),
            ("GL-7", "group/sub/app/-/issues/7"),
            ("[issue:9]", "group/sub/app/-/issues/9"),
            ("[issue:lib/10]", "group/sub/lib/-/issues/10"),
            ("@some_one", "some_one"),
        ];
        let expected = expected.map(|(label, path)| (label.to_owned(), format!("{base}{path}")));
        assert_eq!(all("gitlab", url, text), expected);
        assert!(
            all("bitbucket", "https://bitbucket.org/a/b/pull-requests/1", "#1 @ada").is_empty()
        );
    }
}

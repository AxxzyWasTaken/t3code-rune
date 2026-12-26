//! Text from a pull request or an issue, which its host reads in its own way.

/// The pull request or issue a text was written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Page<'a> {
    /// The kind of host, as the server names it: `github`, `gitlab` and so on.
    pub provider: &'a str,
    pub url: &'a str,
    /// The server that reads it, which has the person's sign-in to the host.
    pub environment: &'a str,
    /// The checkout it is read through.
    pub folder: Option<&'a str>,
    /// `owner/name`, which can differ from the checkout.
    pub repository: Option<&'a str>,
    /// Whether a single line break starts a new line.
    pub breaks: bool,
}

impl<'a> Page<'a> {
    pub fn new(provider: &'a str, url: &'a str, environment: &'a str) -> Self {
        let breaks =
            matches!(provider, "github" | "forgejo" | "azure-devops" | "bitbucket-data-center");
        Self { provider, url, environment, folder: None, repository: None, breaks }
    }

    /// Where the repository is, read off an address below it.
    pub fn repository_url(&self) -> Option<&'a str> {
        let start = self.url.find("://")? + 3;
        let end = match self.provider {
            "gitlab" => self.url.find("/-/")?,
            _ => self.url[start..].match_indices('/').nth(2)?.0 + start,
        };
        self.url.get(..end).filter(|url| url.len() > start)
    }
}

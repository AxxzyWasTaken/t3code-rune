//! What the copy shortcut refers to while the panel is open.

use crate::{Surface, current, tabs};
use t3_core::{App, ThreadRef};

#[derive(Debug, PartialEq)]
pub enum Reference {
    Thread(ThreadRef),
    PullRequest(String),
    Issue(String),
    Browser(String),
    File(String),
    Folder(String),
    Commit(String),
}

pub fn active_reference(app: &App) -> Option<Reference> {
    let owner = current(app)?;
    let surface = tabs(app, &owner).filter(|tabs| tabs.open)?.active()?;
    let source = surface.source().unwrap_or(owner);
    let surface = match surface {
        Surface::FromChat { surface, .. } => surface.as_ref(),
        other => other,
    };
    let root = || t3_branch::project_folder(app, &source).map(|(_, path)| path);
    let file = |path: &str| Reference::File(clipboard_path(path, root().unwrap_or_default()));
    Some(match surface {
        Surface::PullRequest { url, .. } => Reference::PullRequest(url.trim().to_owned()),
        Surface::Issue { url, .. } => Reference::Issue(url.trim().to_owned()),
        Surface::Thread { .. } => Reference::Thread(surface.child()?),
        Surface::Browser => {
            let url = t3_preview::active_url(app, &source)?.trim();
            if url.is_empty() {
                return None;
            }
            Reference::Browser(url.to_owned())
        }
        Surface::File { path } if !path.trim().is_empty() => file(path),
        Surface::Files => {
            let path = root().filter(|path| !path.is_empty())?;
            Reference::Folder(clipboard_path(path, path))
        }
        Surface::Diff => match t3_diff::selection(app, &source)? {
            t3_diff::Selection::Commit(sha) => Reference::Commit(sha.to_owned()),
            t3_diff::Selection::File(path) => file(path),
        },
        _ => return None,
    })
}

fn clipboard_path(path: &str, root: &str) -> String {
    let windows = |s: &str| s.as_bytes().get(1) == Some(&b':') || s.starts_with("\\\\");
    if windows(root) || windows(path) { path.replace('/', "\\") } else { path.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RightPanel, Tabs, storage_key};
    use t3_core::Route;

    #[test]
    fn follows_the_visible_tab_only() {
        let mut app = App::default();
        let owner = ThreadRef { environment: "local".into(), thread: "main".into() };
        app.route = Route::Thread(owner.clone());
        let mut tabs = Tabs::default();
        tabs.show(Surface::Issue {
            environment: "remote".into(),
            url: "https://example.org/1".into(),
        });
        tabs.show(Surface::File { path: "src/main.rs".into() });
        let key = storage_key(&owner);
        app.insert(RightPanel {
            threads: [(key.clone(), tabs)].into(),
            width: 0.,
            split_width: 0.,
        });
        assert_eq!(active_reference(&app), Some(Reference::File("src/main.rs".into())));
        let tabs = app.get_mut::<RightPanel>().threads.get_mut(&key).unwrap();
        tabs.close(|id| id.starts_with("file:"));
        assert_eq!(active_reference(&app), Some(Reference::Issue("https://example.org/1".into())));
        app.get_mut::<RightPanel>().threads.get_mut(&key).unwrap().hide();
        assert_eq!(active_reference(&app), None);
    }
}

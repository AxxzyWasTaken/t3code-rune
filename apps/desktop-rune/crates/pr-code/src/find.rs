//! Find in the code tab.

use rune_kit::diff::DiffState;
use t3_core::App;
use t3_diff::find::{Find, Host};

use crate::load;
use crate::state::{Key, find, find_mut};

impl Host for Key {
    const BAR: &'static str = "pr-code-find";
    const VIEW: &'static str = "pr-code-diff";

    fn get<'a>(&self, app: &'a App) -> Option<(&'a Find, &'a DiffState)> {
        find(app, self).map(|review| (&review.code.find, &review.code.state))
    }

    fn get_mut<'a>(&self, app: &'a mut App) -> Option<(&'a mut Find, &'a mut DiffState)> {
        find_mut(app, self).map(|review| (&mut review.code.find, &mut review.code.state))
    }

    fn unfold(&self, app: &mut App, file: usize) {
        let Some(review) = find_mut(app, self) else { return };
        if let Some(path) = review.code.files.get(file).map(|file| file.path().to_owned()) {
            review.fold(&path, false);
        }
        load::load_visible(app, self);
    }
}

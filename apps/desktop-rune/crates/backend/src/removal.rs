//! Tells the app when nothing leads to a machine any more, so that no data of it stays behind.

use rune::Tx;
use t3_core::{App, EnvironmentId};

use crate::state::Backend;

/// Emitted when the user removed a machine, or turned off a server this app runs, and nothing else
/// reaches it: what is kept of its data has to go.
pub struct Removed(pub EnvironmentId);

/// Call after the connection `id` to `environment` is gone.
pub fn removed(app: &mut App, tx: &mut Tx, id: &str, environment: Option<EnvironmentId>) {
    let elsewhere = app.get::<Backend>().entries.iter().any(|entry| {
        &*entry.info.id != id && entry.info.environment == environment && entry.info.enabled
    });
    if let Some(environment) = environment.filter(|_| !elsewhere) {
        app.emit(tx, Removed(environment));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Home;
    use crate::state::{ConnectionKind, add_entry, info, remove, set_enabled};

    #[test]
    fn a_machine_is_removed_with_its_last_connection() {
        let folder = std::env::temp_dir().join(format!("t3-gone-{}", crate::random::hex::<8>()));
        let (mut app, mut tx) = (App::default(), Tx::default());
        app.insert(Backend::new(Ok(Home::at(&folder))));
        app.insert(Vec::<EnvironmentId>::new());
        app.on::<Removed>(|app, _, removed| {
            app.get_mut::<Vec<EnvironmentId>>().push(removed.0.clone());
        });
        for (id, environment) in [("paired", "laptop"), ("connect", "laptop"), ("other", "desk")] {
            let mut info = info(id, ConnectionKind::Custom, id, None, true);
            info.environment = Some(environment.into());
            add_entry(&mut app, info, None);
        }
        // Only disconnected, which has to keep what can be read offline.
        set_enabled(&mut app, &mut tx, "other", false);
        remove(&mut app, &mut tx, "paired");
        assert!(app.get::<Vec<EnvironmentId>>().is_empty());
        remove(&mut app, &mut tx, "connect");
        assert_eq!(**app.get::<Vec<EnvironmentId>>(), ["laptop".into()]);
        let _ = std::fs::remove_dir_all(folder);
    }
}

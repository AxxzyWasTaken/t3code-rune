//! The way from a page of the person's own to the browser agents work in. The two keep their cookies
//! apart, so an agent only has the sign-ins made in the second.

use rune::Tx;
use serde_json::json;
use t3_core::App;
use t3_prefs::server;

use crate::state::{browser, browser_mut, failed, report_profiles, sync};

/// Whether the server of the panel's thread runs a browser. Agents have no other.
pub fn has_browser(app: &App) -> bool {
    let thread = browser(app).shown.as_ref();
    thread.is_some_and(|thread| server::capability(app, &thread.environment, "serverBrowser"))
}

/// Opens the address on screen in that browser, as a tab beside the one it came from.
pub fn open(app: &mut App, tx: &mut Tx) {
    let Some((thread, tab)) = browser(app).shown.clone().zip(browser(app).tab()) else { return };
    let mut input = json!({
        "threadId": thread.thread, "runtime": "server", "url": tab.url(), "viewport": tab.viewport,
    });
    // The server takes these as absent, not as null.
    if let Some(profile) = &tab.profile_id {
        input["profileId"] = profile.as_str().into();
    }
    if let Some(zoom) = tab.zoom_factor {
        input["zoomFactor"] = zoom.into();
    }
    if let Some(scheme) = &tab.color_scheme {
        input["colorScheme"] = scheme.as_str().into();
    }
    let entry = browser_mut(app).threads.entry(thread.clone()).or_default();
    if std::mem::replace(&mut entry.opening, true) {
        return;
    }
    report_profiles(app, &thread.environment);
    let owner = thread.clone();
    app.call(&thread.environment, "preview.open", input, move |app, tx, reply| {
        let entry = browser_mut(app).threads.entry(owner).or_default();
        entry.opening = false;
        match reply {
            Ok(snapshot) => {
                entry.tabs.answered(&snapshot, true);
                sync(app, tx);
            }
            Err(why) => failed(app, tx, "Unable to open browser", &why.to_string()),
        }
    });
    sync(app, tx);
}

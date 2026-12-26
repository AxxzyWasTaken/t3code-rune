//! Whether a server reads this computer's files, and what it calls them.

use std::path::Path;

use rune::Tx;
use t3_core::App;

use crate::{ConnectionInfo, ConnectionKind, connection, settings, state, wsl};

/// Whether a path on this computer means something to the server: one this app runs, or one saved
/// at an address that leads back here. The other end of SSH is another computer.
pub fn shares_disk(app: &App, id: &str) -> bool {
    connection(app, id).is_some_and(is_here)
}

fn is_here(info: &ConnectionInfo) -> bool {
    match info.kind {
        ConnectionKind::Local | ConnectionKind::Wsl => true,
        ConnectionKind::Remote => info.address.as_deref().is_some_and(is_loopback),
        ConnectionKind::Ssh(_) | ConnectionKind::Custom => false,
    }
}

fn is_loopback(address: &str) -> bool {
    match url::Url::parse(address).ok().as_ref().and_then(url::Url::host) {
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// What the server calls a path on this computer, which differs inside WSL. None when it cannot
/// be told.
pub fn path_on_server(
    app: &mut App,
    tx: &mut Tx,
    id: &str,
    path: &Path,
    done: impl FnOnce(&mut App, &mut Tx, Option<String>) + Send + 'static,
) {
    let Some(info) = connection(app, id).filter(|info| is_here(info)) else {
        return done(app, tx, None);
    };
    if info.kind != ConnectionKind::Wsl {
        return done(app, tx, path.to_str().map(str::to_owned));
    }
    let (distro, path) = (settings(app).wsl_distro.clone(), path.to_owned());
    let convert = move || {
        wsl::linux_path(distro.as_deref(), &path).ok().filter(|converted| !converted.is_empty())
    };
    state::background(app, convert, done);
}

#[cfg(test)]
mod tests {
    use super::is_loopback;

    #[test]
    fn only_an_address_that_leads_back_here_shares_the_disk() {
        for address in ["http://localhost:3773", "http://127.0.0.1:3773/", "http://[::1]:3773"] {
            assert!(is_loopback(address), "{address}");
        }
        for address in ["https://box.example", "http://192.168.1.4:3773", "me@localhost", ""] {
            assert!(!is_loopback(address), "{address}");
        }
    }
}

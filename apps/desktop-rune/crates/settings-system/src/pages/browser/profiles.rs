//! Browser profiles. A server keeps each one's cookies and logins apart.

use std::sync::{Arc, Mutex};

use rune::{El, Tx, col, el, row, text};
use serde_json::json;
use t3_core::{App, EnvironmentId};
use t3_prefs::client::{self, BrowserProfile, BrowserProfileKind};
use t3_prefs::{server, t, t_in};
use t3_ui::{
    Button, ButtonKind, ButtonSize, Confirm, Icon, MenuItem, Placement, SettingsRow, Toast, Tone,
    badge, confirm, font, menu, toast,
};

use crate::pages::controls::text_field;
use crate::pages::scoped::device_locked;

const DEFAULT: &str = "default";
const INCOGNITO: &str = "incognito";
const MOST: usize = 24;
const LONGEST_NAME: usize = 48;

/// Connected servers that run a browser and so hold profile data.
fn servers(app: &App) -> Vec<EnvironmentId> {
    let connected = app.environments.keys();
    connected.filter(|id| server::capability(app, id, "serverBrowser")).cloned().collect()
}

pub fn section_row(app: &App) -> El {
    let own = &client::settings(app).browser_profiles;
    let own = own.iter().filter(|profile| profile.id != DEFAULT && profile.id != INCOGNITO);
    let builtin = BrowserProfile {
        id: DEFAULT.into(),
        name: "Default".into(),
        kind: BrowserProfileKind::Persistent,
    };
    let profiles: Vec<BrowserProfile> = std::iter::once(builtin).chain(own.cloned()).collect();
    let chosen = &client::settings(app).browser_default_profile_id;
    let chosen = profiles.iter().find(|profile| profile.id == *chosen).map_or(DEFAULT, |it| &it.id);

    let full = client::settings(app).browser_profiles.len() >= MOST;
    let add = Button::new(t(app, "Add profile", &[]))
        .key("browser-profile-add")
        .lead(Icon::Plus)
        .kind(ButtonKind::GhostMuted)
        .size(ButtonSize::Sm)
        .disabled(full)
        .on_press(create);
    let mut add = add;
    if full {
        add = add.tooltip(t(app, "You’ve reached the profile limit", &[]));
    }
    let list = profiles.iter().map(|profile| listed(app, profile, profile.id == chosen));
    let about = "Profiles separate cookies and logins. Incognito data is cleared when the app \
                 closes.";
    SettingsRow::new("browser-profiles", t(app, "Browser profiles", &[]))
        .description(t(app, about, &[]))
        .control(add.build(app))
        .below(col().w_full().children(list))
        .build(app)
}

fn create(app: &mut App, tx: &mut Tx) {
    let base = t(app, "New profile", &[]);
    client::update(app, tx, |settings| {
        let profiles = &mut settings.browser_profiles;
        if profiles.len() >= MOST {
            return;
        }
        let taken = |name: &str| {
            [DEFAULT, INCOGNITO].iter().any(|it| it.eq_ignore_ascii_case(name))
                || profiles.iter().any(|profile| profile.name == name)
        };
        let numbered = (2..).map(|number| format!("{base} {number}"));
        let name = std::iter::once(base.clone()).chain(numbered).find(|name| !taken(name));
        let id = format!("profile-{}", t3_store::new_id());
        let kind = BrowserProfileKind::Persistent;
        profiles.push(BrowserProfile { id, name: name.unwrap_or(base.clone()), kind });
    });
}

fn listed(app: &App, profile: &BrowserProfile, is_default: bool) -> El {
    let c = &app.colors;
    let builtin = profile.id == DEFAULT;
    let name = if builtin {
        text(profile.name.clone()).font(font::BODY).color(c.text).px(8.0).truncate()
    } else {
        let id = profile.id.clone();
        let label = t3_prefs::t!(app, "Rename {name}", name = profile.name.clone());
        let save = move |app: &mut App, typed: String, tx: &mut Tx| {
            let name: String = typed.trim().chars().take(LONGEST_NAME).collect();
            if name.is_empty() {
                return;
            }
            client::update(app, tx, |settings| {
                let mut profiles = settings.browser_profiles.iter_mut();
                if let Some(profile) = profiles.find(|profile| profile.id == id) {
                    profile.name = name;
                }
            });
        };
        let key = format!("browser-profile-name:{}", profile.id);
        el().w(208.0).child(text_field(app, &key, label, &profile.name, String::new(), save))
    };
    let mark = is_default.then(|| {
        badge(app, t_in(app, "default browser profile badge", "Default", &[]), Tone::Neutral)
    });
    row()
        .key(format!("browser-profile:{}", profile.id))
        .w_full()
        .min_h(36.0)
        .gap(8.0)
        .items_center()
        .child(name)
        .children(mark)
        .child(el().grow(1.0))
        .child(options(app, profile, is_default))
}

fn options(app: &App, profile: &BrowserProfile, is_default: bool) -> El {
    let label = t3_prefs::t!(app, "{name} options", name = profile.name.clone());
    let trigger = Button::icon(Icon::Ellipsis, label)
        .key(format!("browser-profile-more:{}", profile.id))
        .kind(ButtonKind::GhostMuted)
        .size(ButtonSize::Xs)
        .build(app);
    menu(app, &format!("browser-profile-menu:{}", profile.id), trigger, |menu| {
        let offline = !available(app, &servers(app));
        let id = profile.id.clone();
        let menu = menu.placement(Placement::BottomEnd).item(
            MenuItem::new(t(app, "Set as default", &[]))
                .disabled(is_default || device_locked(app).is_some())
                .on_select(move |app, tx| {
                    let id = id.clone();
                    client::update(app, tx, |settings| settings.browser_default_profile_id = id);
                }),
        );
        let own = profile.clone();
        let menu = menu.item(
            MenuItem::new(t(app, "Clear cookies and cache", &[]))
                .disabled(offline)
                .on_select(move |app, tx| ask_to_clear(app, tx, &own)),
        );
        let own = profile.clone();
        let menu = menu.maybe((profile.id != DEFAULT).then(|| {
            MenuItem::new(t(app, "Remove profile and data", &[]))
                .danger()
                .disabled(offline)
                .on_select(move |app, tx| ask_to_remove(app, tx, &own))
        }));
        #[cfg(any(target_os = "macos", windows))]
        let menu = import_menu(app, menu, &profile.id);
        if !offline {
            return menu;
        }
        let words = t(app, "Connect to an environment to clear profile data", &[]);
        menu.separator().item(MenuItem::new(words).disabled(true))
    })
}

/// Whether pages of the app's own keep profiles on this system.
const HAS_PAGES: bool = cfg!(any(target_os = "macos", windows));

fn available(app: &App, servers: &[EnvironmentId]) -> bool {
    !servers.is_empty() || (HAS_PAGES && !app.environments.is_empty())
}

fn clear(
    app: &mut App,
    tx: &mut Tx,
    profile: &str,
    remove: bool,
    done: impl Fn(&mut App, &mut Tx, bool) + Send + Sync + 'static,
) {
    let servers = servers(app);
    if !available(app, &servers) {
        return done(app, tx, false);
    }
    let left = Mutex::new((servers.len() + usize::from(HAS_PAGES), true));
    let finish = Arc::new(move |app: &mut App, tx: &mut Tx, success| {
        let ended = {
            let mut left = left.lock().unwrap_or_else(|broken| broken.into_inner());
            left.0 -= 1;
            left.1 &= success;
            (left.0 == 0).then_some(left.1)
        };
        if let Some(ok) = ended {
            done(app, tx, ok);
        }
    });
    for environment in servers {
        let finish = finish.clone();
        let payload = json!({ "profileId": profile });
        app.call(&environment, "preview.clearProfile", payload, move |app, tx, answer| {
            finish(app, tx, answer.is_ok());
        });
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Some(handle) = app.handle.clone() {
        t3_preview::clear_profile(app, tx, profile, remove, move |ok| {
            let finish = finish.clone();
            handle.update(move |app: &mut App, tx: &mut Tx| finish(app, tx, ok));
        });
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = remove;
}

fn ask_to_clear(app: &mut App, tx: &mut Tx, profile: &BrowserProfile) {
    let name = profile.name.clone();
    let title = t3_prefs::t!(app, "Clear “{name}”’s cookies and cache?", name = name.clone());
    let about = "You are signed out of its sites. Server browser tabs open in this profile close \
                 now.";
    let id = profile.id.clone();
    let question = Confirm::new(title)
        .body(t(app, about, &[]))
        .action(t(app, "Clear data", &[]))
        .danger()
        .on_confirm(move |app, tx| {
            let name = name.clone();
            clear(app, tx, &id, false, move |app, tx, ok| {
                let said = if ok {
                    let words = "Cleared {name}'s cookies and cache";
                    Toast::success(t(app, words, &[("name", name.clone().into())]))
                } else {
                    let words = "Could not clear {name}'s data";
                    Toast::error(t(app, words, &[("name", name.clone().into())]))
                };
                toast(app, tx, said);
            });
        });
    confirm(app, tx, question);
}

fn ask_to_remove(app: &mut App, tx: &mut Tx, profile: &BrowserProfile) {
    let title = t3_prefs::t!(app, "Remove “{name}”?", name = profile.name.clone());
    let about = "Its tabs close and its cookies and logins are deleted.";
    let id = profile.id.clone();
    let question = Confirm::new(title)
        .body(t(app, about, &[]))
        .action(t(app, "Remove profile", &[]))
        .danger()
        .on_confirm(move |app, tx| {
            let own = id.clone();
            clear(app, tx, &id, true, move |app, tx, ok| {
                if !ok {
                    let words = "Profile data could not be deleted. Try again.";
                    let words = t(app, words, &[]);
                    return toast(app, tx, Toast::error(words));
                }
                client::update(app, tx, |settings| {
                    settings.browser_profiles.retain(|profile| profile.id != own);
                    if settings.browser_default_profile_id == own {
                        settings.browser_default_profile_id = DEFAULT.into();
                    }
                });
            });
        });
    confirm(app, tx, question);
}

/// Adds "Import sign-ins" to a profile's menu, with a submenu of the browsers found on this computer.
/// Hidden when none is installed. Shown only where a profile keeps a cookie jar (macOS and Windows).
#[cfg(any(target_os = "macos", windows))]
fn import_menu(app: &App, menu: t3_ui::Menu, profile_id: &str) -> t3_ui::Menu {
    let sources = t3_preview::import_sources();
    if sources.is_empty() {
        return menu;
    }
    let profile_id = profile_id.to_owned();
    menu.separator().item(MenuItem::new(t(app, "Import sign-ins", &[])).submenu(move |sub| {
        sources.into_iter().fold(sub, |sub, source| import_source(app, sub, &profile_id, source))
    }))
}

/// One browser in the import submenu. A browser with several profiles opens a submenu of its own.
#[cfg(any(target_os = "macos", windows))]
fn import_source(
    app: &App,
    sub: t3_ui::Menu,
    profile_id: &str,
    source: t3_preview::ImportSource,
) -> t3_ui::Menu {
    let t3_preview::ImportSource { id, name, mut profiles } = source;
    if profiles.len() <= 1 {
        let Some(first) = profiles.pop() else { return sub };
        let action = import_action(profile_id, &id, &name, &first.directory);
        return sub.item(MenuItem::new(name).on_select(action));
    }
    let _ = app;
    let profile_id = profile_id.to_owned();
    sub.item(MenuItem::new(name.clone()).submenu(move |inner| {
        profiles.into_iter().fold(inner, |inner, from| {
            let action = import_action(&profile_id, &id, &name, &from.directory);
            inner.item(MenuItem::new(from.name).on_select(action))
        })
    }))
}

#[cfg(any(target_os = "macos", windows))]
fn import_action(
    profile_id: &str,
    source_id: &str,
    source_name: &str,
    source_dir: &str,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    let profile_id = profile_id.to_owned();
    let source_id = source_id.to_owned();
    let source_name = source_name.to_owned();
    let source_dir = source_dir.to_owned();
    move |app: &mut App, _tx: &mut Tx| {
        let (profile_id, source_id, source_dir) =
            (profile_id.clone(), source_id.clone(), source_dir.clone());
        let source_name = source_name.clone();
        t3_preview::import_cookies(
            app,
            &profile_id,
            &source_id,
            &source_dir,
            move |app, tx, result| {
                toast(app, tx, import_toast(app, &source_name, result));
            },
        );
    }
}

#[cfg(any(target_os = "macos", windows))]
fn import_toast(
    app: &App,
    source_name: &str,
    result: Result<t3_preview::ImportSummary, t3_preview::ImportError>,
) -> Toast {
    match result {
        Ok(summary) if summary.imported > 0 => Toast::success(t3_prefs::t!(
            app,
            "Imported sign-ins from {name}",
            name = source_name.to_owned()
        )),
        Ok(_) => Toast::error(t3_prefs::t!(
            app,
            "No sign-ins to import from {name}",
            name = source_name.to_owned()
        )),
        Err(error) => Toast::error(import_error(app, source_name, error)),
    }
}

#[cfg(any(target_os = "macos", windows))]
fn import_error(app: &App, source_name: &str, error: t3_preview::ImportError) -> String {
    use t3_preview::ImportError;
    match error {
        ImportError::NeedsFullDiskAccess => t(
            app,
            "Give T3 Code Full Disk Access in System Settings → Privacy & Security, then retry.",
            &[],
        ),
        ImportError::NeedsKeychainApproval | ImportError::KeychainUnavailable => {
            t(app, "Needs Keychain access to read its cookies.", &[])
        }
        ImportError::KeychainItemMissing => t(
            app,
            "No encryption key in your Keychain. Sign in to that browser once, then retry.",
            &[],
        ),
        ImportError::UnsupportedPlatform => {
            t(app, "Importing from this browser isn’t possible on this platform.", &[])
        }
        ImportError::NotInstalled | ImportError::UnknownSourceProfile => {
            t(app, "That browser is no longer available to import from.", &[])
        }
        ImportError::ReadFailed => {
            t3_prefs::t!(app, "Could not read {name}’s cookies.", name = source_name.to_owned())
        }
    }
}

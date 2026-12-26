//! The environments the user added, and their access tokens. The list is a plain file; tokens go
//! to the system's credential store. This app cannot read the Electron app's list, which only
//! Electron can decrypt, so it keeps its own beside it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use rune::credentials::Credentials;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::paths::{Home, write_private};
use crate::routes;
use crate::ssh::SshTarget;

/// A machine and the ways to reach it, the preferred one first. There is always at least one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct Saved {
    pub environment_id: String,
    pub label: String,
    pub enabled: bool,
    pub routes: Vec<Route>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    #[serde(flatten)]
    pub address: Address,
    /// Where [`Secrets`] keeps this route's own token. `None` is the environment's id, which is
    /// where the route a machine was added with has it, and the only place older versions look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Address {
    #[serde(rename_all = "camelCase")]
    Bearer {
        http_base: String,
    },
    Ssh {
        target: SshTarget,
    },
}

/// A machine as the file has it. Older versions know only the address at the top and the token
/// under the environment's id, so the two always belong together. They drop `routes` when they
/// save, and then the address at the top is right.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    environment_id: String,
    label: String,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(flatten)]
    address: Address,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "readable")]
    routes: Vec<Route>,
}

/// One route this version cannot read must not cost the person the whole list.
fn readable<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Route>, D::Error> {
    let routes = Value::deserialize(from)?;
    let routes = routes.as_array().into_iter().flatten();
    Ok(routes.filter_map(|route| Route::deserialize(route).ok()).collect())
}

impl From<Stored> for Saved {
    fn from(stored: Stored) -> Self {
        let Stored { environment_id, label, enabled, address, mut routes } = stored;
        if routes.is_empty() {
            routes.push(Route { address, credential: None });
        }
        Self { environment_id, label, enabled, routes }
    }
}

impl From<Saved> for Stored {
    fn from(saved: Saved) -> Self {
        let Saved { environment_id, label, enabled, mut routes } = saved;
        let known_to_all = routes.iter().find(|route| route.credential.is_none());
        let address = known_to_all.unwrap_or(&routes[0]).address.clone();
        // The address at the top says it all, as it did before there were routes.
        if let [Route { credential: None, .. }] = &*routes {
            routes.clear();
        }
        Self { environment_id, label, enabled, address, routes }
    }
}

impl Route {
    /// The name its token has in [`Secrets`].
    pub fn token<'a>(&'a self, environment: &'a str) -> &'a str {
        self.credential.as_deref().unwrap_or(environment)
    }
}

fn yes() -> bool {
    true
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    version: u32,
    environments: Vec<Saved>,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    path: PathBuf,
    pub environments: Vec<Saved>,
}

impl Catalog {
    pub fn load(home: &Home) -> Self {
        let path = home.state.join("rune-environments.json");
        let environments = match std::fs::read(&path) {
            Ok(text) => match serde_json::from_slice::<File>(&text) {
                Ok(file) => file.environments,
                Err(error) => {
                    // Keep what the next save would otherwise replace.
                    let _ = std::fs::rename(&path, path.with_extension("json.unreadable"));
                    eprintln!("could not read {}: {error}", path.display());
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        Self { path, environments }
    }

    pub fn get(&self, environment: &str) -> Option<&Saved> {
        self.environments.iter().find(|saved| saved.environment_id == environment)
    }

    pub fn get_mut(&mut self, environment: &str) -> Option<&mut Saved> {
        self.environments.iter_mut().find(|saved| saved.environment_id == environment)
    }

    /// Adds a machine that was just paired with and turns it on. One that is known keeps its other
    /// routes.
    pub fn put(&mut self, paired: Saved) {
        let Some(known) = self.get_mut(&paired.environment_id) else {
            return self.environments.push(paired);
        };
        (known.label, known.enabled) = (paired.label, true);
        for route in paired.routes {
            routes::insert(&mut known.routes, route);
        }
    }

    /// Where to keep the token for a machine paired with at `address`: the route's own place, so a
    /// token never travels over an address it was not issued for.
    pub fn credential(&self, environment: &str, address: &Address) -> Option<String> {
        let known = self.get(environment)?;
        match known.routes.iter().find(|route| route.address.id() == address.id()) {
            Some(route) => route.credential.clone(),
            None => Some(format!("{environment}@{}", crate::random::hex::<8>())),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let file = File { version: 1, environments: self.environments.clone() };
        write_private(&self.path, &serde_json::to_vec_pretty(&file)?)
    }
}

/// Access tokens by environment id, or by a route's own name. Every call can block, so none runs on the UI thread.
#[derive(Clone)]
pub struct Secrets(Arc<Store>);

enum Store {
    System(Credentials),
    /// macOS can ask for a password once per keychain item, so there every token shares one.
    Together {
        keychain: Credentials,
        known: Mutex<Option<BTreeMap<String, String>>>,
    },
    /// Debug builds stay out of the developer's keyring.
    File {
        path: PathBuf,
        lock: Mutex<()>,
    },
}

const SERVICE: &str = "T3 Code Rune environments";
/// The shared item. Its service is its own, as older versions kept an item per environment id under
/// [`SERVICE`] and an id can be any text.
const TOGETHER: (&str, &str) = ("T3 Code Rune machines", "tokens");

impl Secrets {
    pub fn new(home: &Home) -> Self {
        Self(Arc::new(if cfg!(debug_assertions) {
            Store::File { path: home.state.join("rune-tokens.json"), lock: Mutex::new(()) }
        } else if cfg!(target_os = "macos") {
            Store::Together { keychain: Credentials::system(), known: Mutex::new(None) }
        } else {
            Store::System(Credentials::system())
        }))
    }

    pub fn read(&self, environment: &str) -> Result<Option<String>, String> {
        match &*self.0 {
            Store::System(keyring) => read_item(keyring, SERVICE, environment),
            Store::Together { keychain, known } => {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                let tokens = open(keychain, &mut known)?;
                if let Some(token) = tokens.get(environment) {
                    return Ok(Some(token.clone()));
                }
                let Some(token) = read_item(keychain, SERVICE, environment)? else {
                    return Ok(None);
                };
                tokens.insert(environment.to_owned(), token.clone());
                // Without a save the old item stays, and is where the next start finds it.
                if save(keychain, tokens).is_ok() {
                    let _ = keychain.delete_account(SERVICE, environment);
                }
                Ok(Some(token))
            }
            Store::File { path, lock } => {
                let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(tokens(path).remove(environment))
            }
        }
    }

    pub fn write(&self, environment: &str, token: &str) -> Result<(), String> {
        match &*self.0 {
            Store::System(keyring) => keyring
                .write_account(SERVICE, environment, token.as_bytes())
                .map_err(|e| e.to_string()),
            Store::Together { keychain, known } => {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                let tokens = open(keychain, &mut known)?;
                let mut next = tokens.clone();
                next.insert(environment.to_owned(), token.to_owned());
                save(keychain, &next)?;
                *tokens = next;
                let _ = keychain.delete_account(SERVICE, environment);
                Ok(())
            }
            Store::File { .. } => self.edit(|tokens| {
                tokens.insert(environment.to_owned(), token.to_owned());
            }),
        }
    }

    pub fn delete(&self, environment: &str) -> Result<(), String> {
        match &*self.0 {
            Store::System(keyring) => {
                keyring.delete_account(SERVICE, environment).map(drop).map_err(|e| e.to_string())
            }
            Store::Together { keychain, known } => {
                let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                let tokens = open(keychain, &mut known)?;
                if tokens.contains_key(environment) {
                    let mut next = tokens.clone();
                    next.remove(environment);
                    save(keychain, &next)?;
                    *tokens = next;
                }
                keychain.delete_account(SERVICE, environment).map(drop).map_err(|e| e.to_string())
            }
            Store::File { .. } => self.edit(|tokens| {
                tokens.remove(environment);
            }),
        }
    }

    fn edit(&self, change: impl FnOnce(&mut BTreeMap<String, String>)) -> Result<(), String> {
        let Store::File { path, lock } = &*self.0 else { return Ok(()) };
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut all = tokens(path);
        change(&mut all);
        let text = serde_json::to_vec(&all).map_err(|e| e.to_string())?;
        write_private(path, &text).map_err(|e| e.to_string())
    }
}

fn read_item(store: &Credentials, service: &str, account: &str) -> Result<Option<String>, String> {
    let found = store.read_account(service, account).map_err(|e| e.to_string())?;
    Ok(found.map(|found| String::from_utf8_lossy(found.secret()).into_owned()))
}

/// The shared item, read once. One that is refused or makes no sense is an error, never an empty
/// list that the next save would keep.
fn open<'a>(
    keychain: &Credentials,
    known: &'a mut Option<BTreeMap<String, String>>,
) -> Result<&'a mut BTreeMap<String, String>, String> {
    if known.is_none() {
        let text = read_item(keychain, TOGETHER.0, TOGETHER.1)?;
        let tokens = text.map(|text| serde_json::from_str(&text)).transpose();
        *known = Some(tokens.map_err(|e| e.to_string())?.unwrap_or_default());
    }
    Ok(known.get_or_insert_default())
}

fn save(keychain: &Credentials, tokens: &BTreeMap<String, String>) -> Result<(), String> {
    let text = serde_json::to_vec(tokens).map_err(|e| e.to_string())?;
    keychain.write_account(TOGETHER.0, TOGETHER.1, &text).map_err(|e| e.to_string())
}

fn tokens(path: &PathBuf) -> BTreeMap<String, String> {
    std::fs::read(path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_saved_apart_move_into_one_item() {
        let keychain = Credentials::memory();
        for name in ["one", "two", "three"] {
            keychain.write_account(SERVICE, name, name.to_uppercase().as_bytes()).unwrap();
        }
        let start = || {
            let known = Mutex::new(None);
            Secrets(Arc::new(Store::Together { keychain: keychain.clone(), known }))
        };
        let secrets = start();
        assert_eq!(secrets.read("one").unwrap().as_deref(), Some("ONE"));
        assert_eq!(secrets.read("two").unwrap().as_deref(), Some("TWO"));
        secrets.write("four", "FOUR").unwrap();
        secrets.delete("two").unwrap();
        secrets.delete("three").unwrap();
        for name in ["one", "two", "three", "four"] {
            assert!(keychain.read_account(SERVICE, name).unwrap().is_none(), "{name}");
        }

        let again = start();
        let found = ["one", "two", "three", "four"].map(|name| again.read(name).unwrap());
        assert_eq!(found, [Some("ONE".into()), None, None, Some("FOUR".into())]);

        keychain.write_account(TOGETHER.0, TOGETHER.1, b"{\"one\":null}").unwrap();
        assert!(start().write("five", "FIVE").is_err());
        let kept = read_item(&keychain, TOGETHER.0, TOGETHER.1).unwrap();
        assert_eq!(kept.as_deref(), Some("{\"one\":null}"));
    }

    fn bearer(http_base: &str) -> Address {
        Address::Bearer { http_base: http_base.into() }
    }

    fn machine(id: &str, address: Address) -> Saved {
        let routes = vec![Route { address, credential: None }];
        Saved { environment_id: id.into(), label: id.into(), enabled: true, routes }
    }

    fn home() -> Home {
        Home::at(std::env::temp_dir().join(format!("t3-catalog-{}", crate::random::hex::<8>())))
    }

    /// What versions with one address per machine read, and write back.
    #[derive(Serialize, Deserialize)]
    struct OldFile {
        version: u32,
        environments: Vec<OldSaved>,
    }

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OldSaved {
        environment_id: String,
        label: String,
        #[serde(default = "yes")]
        enabled: bool,
        #[serde(flatten)]
        route: Address,
    }

    const OLD: &str = r#"{"version":1,"environments":[
        {"environmentId":"one","label":"Studio","enabled":true,
         "kind":"bearer","httpBase":"https://studio.example/"},
        {"environmentId":"two","label":"Box","enabled":false,"kind":"ssh",
         "target":{"alias":"box","hostname":"10.0.0.2","username":"me","port":2222}}]}"#;

    #[test]
    fn a_list_from_before_routes_keeps_every_machine_and_its_token() {
        let home = home();
        std::fs::create_dir_all(&home.state).unwrap();
        let file = home.state.join("rune-environments.json");
        std::fs::write(&file, OLD).unwrap();
        let catalog = Catalog::load(&home);
        let target = SshTarget {
            alias: "box".into(),
            hostname: "10.0.0.2".into(),
            username: Some("me".into()),
            port: Some(2222),
        };
        let studio = machine("one", bearer("https://studio.example/"));
        let two = machine("two", Address::Ssh { target });
        let expected = [
            Saved { label: "Studio".into(), ..studio },
            Saved { label: "Box".into(), enabled: false, ..two },
        ];
        // `None` is the environment's id, which is where the old version left the token.
        assert_eq!(catalog.environments, expected);
        catalog.save().unwrap();
        let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::remove_dir_all(&home.base).unwrap();
        assert_eq!(written, serde_json::from_str::<Value>(OLD).unwrap());
    }

    #[test]
    fn an_older_version_finds_an_address_with_its_own_token() {
        let home = home();
        let mut catalog = Catalog::load(&home);
        let far = bearer("https://far.example/");
        catalog.put(machine("one", far.clone()));
        let near = bearer("http://192.168.1.4:3773/");
        let credential = catalog.credential("one", &near);
        assert!(credential.as_deref().is_some_and(|name| name.starts_with("one@")));
        let mut paired = machine("one", near.clone());
        paired.routes[0].credential = credential;
        catalog.put(paired);
        catalog.save().unwrap();
        assert_eq!(Catalog::load(&home).environments, catalog.environments);

        let file = home.state.join("rune-environments.json");
        let old: OldFile = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        // The other one is first now, but its token is not where that version looks.
        assert_eq!(catalog.environments[0].routes[0].address, near);
        assert_eq!(old.environments[0].route, far);
        // Once the older version saves, only what it knew is left.
        std::fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
        let after = Catalog::load(&home).environments;
        std::fs::remove_dir_all(&home.base).unwrap();
        assert_eq!(after, [machine("one", far)]);
    }

    #[test]
    fn a_route_of_an_unknown_kind_costs_only_itself() {
        let read = |routes: Value| {
            let mut saved = serde_json::to_value(machine("one", bearer("https://a.b/"))).unwrap();
            saved["routes"] = routes;
            serde_json::from_value::<Saved>(saved).unwrap().routes
        };
        let known = serde_json::json!({ "kind": "bearer", "httpBase": "http://c.d/" });
        let new = serde_json::json!({ "kind": "pigeon", "loft": 3 });
        let route = |base| Route { address: bearer(base), credential: None };
        assert_eq!(read(serde_json::json!([new, known])), [route("http://c.d/")]);
        assert_eq!(read(serde_json::json!([new])), [route("https://a.b/")]);
        assert_eq!(read(Value::Null), [route("https://a.b/")]);
    }

    #[test]
    fn pairing_again_keeps_the_other_routes() {
        let mut catalog = Catalog::default();
        let far = bearer("https://far.example/");
        catalog.put(machine("one", far.clone()));
        catalog.environments[0].enabled = false;
        let near = bearer("http://192.168.1.4:3773/");
        let paired = |address: &Address, credential| Saved {
            label: "Renamed".into(),
            routes: vec![Route { address: address.clone(), credential }],
            ..machine("one", far.clone())
        };
        let own = catalog.credential("one", &near);
        catalog.put(paired(&near, own.clone()));
        // The same address again is the same route, with its token in the same place.
        assert_eq!(catalog.credential("one", &near), own);
        assert_eq!(catalog.credential("one", &far), None);
        catalog.put(paired(&near, own.clone()));
        let [saved] = &*catalog.environments else { panic!("one machine") };
        assert_eq!((&*saved.label, saved.enabled), ("Renamed", true));
        let routes =
            [Route { address: near, credential: own }, Route { address: far, credential: None }];
        assert_eq!(saved.routes, routes);
    }
}

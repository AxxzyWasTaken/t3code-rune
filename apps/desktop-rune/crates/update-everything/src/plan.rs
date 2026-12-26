//! What one press on "Update" does on every machine, and why it leaves some of them alone.

use std::collections::HashSet;

use t3_core::EnvironmentId;
use t3_server_updates::Offer;

/// How a machine is connected.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connected,
    TurnedOff,
    /// With the reason, when there is one.
    Down(Option<String>),
}

/// What is known about a machine before anything is updated.
#[derive(Clone, Debug)]
pub struct Machine {
    pub id: EnvironmentId,
    pub label: String,
    pub link: Link,
    /// This app runs its server, which comes along with the app's own update.
    pub is_own: bool,
    pub has_version: bool,
    /// `None` while its server is up to date.
    pub offer: Option<Offer>,
    pub is_updating: bool,
    /// The names of the providers that can be updated there.
    pub providers: Vec<String>,
    /// Threads with a turn under way.
    pub running: usize,
    /// Whether those go on by themselves after its server restarts.
    pub continues: bool,
}

/// Which part of T3 Code is updated on a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    ThisApp,
    Server,
    DesktopApp,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Skip {
    TurnedOff,
    NotConnected(Option<String>),
    Loading,
    NoPermission,
    Updating,
    Manual,
    OnThatMachine,
    OtherTrack(&'static str),
    Managed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// `None` for this app when it runs no server.
    pub id: Option<EnvironmentId>,
    pub label: Option<String>,
    pub part: Option<Part>,
    pub skip: Option<Skip>,
    pub providers: Vec<String>,
    /// Threads that stop, and whether they go on by themselves.
    pub running: usize,
    pub continues: bool,
}

impl Row {
    pub fn is_updated(&self) -> bool {
        self.part.is_some() || !self.providers.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The version this app moves to.
    pub app: Option<String>,
    /// This app's machines first, then servers, then the ones with only providers to update.
    pub rows: Vec<Row>,
}

/// Counts for a sentence.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub app: bool,
    pub servers: usize,
    /// Different ones, however many machines have them.
    pub providers: usize,
    pub provider_machines: usize,
}

impl Machine {
    fn standing(&self) -> Result<Option<Part>, Skip> {
        if self.is_own || (self.has_version && self.offer.is_none()) {
            return Ok(None);
        }
        match &self.link {
            Link::TurnedOff => return Err(Skip::TurnedOff),
            Link::Down(why) => return Err(Skip::NotConnected(why.clone())),
            Link::Connected if self.is_updating => return Err(Skip::Updating),
            Link::Connected => {}
        }
        match &self.offer {
            None => Err(Skip::Loading),
            Some(Offer::Update { closes_app: true }) => Ok(Some(Part::DesktopApp)),
            Some(Offer::Update { closes_app: false }) => Ok(Some(Part::Server)),
            Some(Offer::NotAllowed) => Err(Skip::NoPermission),
            Some(Offer::Command { .. }) => Err(Skip::Manual),
            Some(Offer::Managed(organization)) => Err(Skip::Managed(organization.clone())),
            Some(Offer::OnThatMachine) => Err(Skip::OnThatMachine),
            Some(Offer::OtherTrack(track)) => Err(Skip::OtherTrack(track)),
        }
    }
}

impl Plan {
    pub fn new(app: Option<String>, machines: Vec<Machine>) -> Self {
        let mut rows: Vec<Row> = machines
            .into_iter()
            .filter_map(|machine| {
                let comes_along = app.is_some() && machine.is_own;
                let (part, skip) = match machine.standing() {
                    _ if comes_along => (Some(Part::ThisApp), None),
                    Ok(part) => (part, None),
                    Err(skip) => (None, Some(skip)),
                };
                let is_listed = part.is_some() || skip.is_some() || !machine.providers.is_empty();
                is_listed.then_some(Row {
                    id: Some(machine.id),
                    label: Some(machine.label),
                    running: if part.is_some() { machine.running } else { 0 },
                    continues: machine.continues,
                    providers: machine.providers,
                    part,
                    skip,
                })
            })
            .collect();
        if app.is_some() && !rows.iter().any(|row| row.part == Some(Part::ThisApp)) {
            rows.push(Row {
                id: None,
                label: None,
                part: Some(Part::ThisApp),
                skip: None,
                providers: Vec::new(),
                running: 0,
                continues: false,
            });
        }
        rows.sort_by_key(|row| match row.part {
            Some(Part::ThisApp) => 0,
            Some(_) => 1,
            None if row.is_updated() => 2,
            None => 3,
        });
        Self { app, rows }
    }

    pub fn updated(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.is_updated())
    }

    pub fn skipped(&self) -> impl Iterator<Item = (&Row, &Skip)> {
        self.rows.iter().filter_map(|row| Some((row, row.skip.as_ref()?)))
    }

    /// Whether a server moves to the version servers are updated to. Desktop apps pick their own.
    pub fn updates_servers(&self) -> bool {
        self.rows.iter().any(|row| row.part == Some(Part::Server))
    }

    pub fn counts(&self) -> Counts {
        let with_providers = || self.rows.iter().filter(|row| !row.providers.is_empty());
        let is_server = |row: &&Row| matches!(row.part, Some(Part::Server | Part::DesktopApp));
        Counts {
            app: self.app.is_some(),
            servers: self.rows.iter().filter(is_server).count(),
            providers: with_providers()
                .flat_map(|row| &row.providers)
                .collect::<HashSet<_>>()
                .len(),
            provider_machines: with_providers().count(),
        }
    }

    /// How many running threads stop, and how many of those go on by themselves.
    pub fn running(&self) -> (usize, usize) {
        let all = self.rows.iter().map(|row| row.running).sum();
        let continuing = self.rows.iter().filter(|row| row.continues).map(|row| row.running).sum();
        (all, continuing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(label: &str, offer: Option<Offer>) -> Machine {
        Machine {
            id: label.into(),
            label: label.into(),
            link: Link::Connected,
            is_own: false,
            has_version: true,
            offer,
            is_updating: false,
            providers: Vec::new(),
            running: 0,
            continues: false,
        }
    }

    const SERVICE: Option<Offer> = Some(Offer::Update { closes_app: false });

    #[test]
    fn updates_what_it_can_and_says_why_it_skips_the_rest() {
        let down = |why: Option<&str>| Link::Down(why.map(str::to_owned));
        let command = Offer::Command { command: "npx t3".into(), updates: false };
        let machines = vec![
            machine("current", None),
            Machine { link: down(None), ..machine("current-offline", None) },
            Machine { link: down(Some("No route")), ..machine("offline", SERVICE) },
            Machine { link: Link::TurnedOff, ..machine("off", SERVICE) },
            Machine { has_version: false, ..machine("loading", None) },
            Machine { has_version: false, link: down(None), ..machine("never-seen", None) },
            machine("no-scope", Some(Offer::NotAllowed)),
            Machine { is_updating: true, ..machine("busy", SERVICE) },
            machine("manual", Some(command)),
            machine("wsl", Some(Offer::OnThatMachine)),
            machine("nightly", Some(Offer::OtherTrack("nightly"))),
            machine("managed", Some(Offer::Managed("Example".into()))),
            machine("desktop", Some(Offer::Update { closes_app: true })),
            machine("service", SERVICE),
        ];
        let plan = Plan::new(None, machines);
        let label = |row: &Row| row.label.clone().unwrap();
        let updated: Vec<_> = plan.updated().map(|row| (label(row), row.part)).collect();
        let expected =
            [("desktop".into(), Some(Part::DesktopApp)), ("service".into(), Some(Part::Server))];
        assert_eq!(updated, expected);
        let skipped: Vec<_> = plan.skipped().map(|(row, why)| (label(row), why.clone())).collect();
        let expected = [
            ("offline", Skip::NotConnected(Some("No route".into()))),
            ("off", Skip::TurnedOff),
            ("loading", Skip::Loading),
            ("never-seen", Skip::NotConnected(None)),
            ("no-scope", Skip::NoPermission),
            ("busy", Skip::Updating),
            ("manual", Skip::Manual),
            ("wsl", Skip::OnThatMachine),
            ("nightly", Skip::OtherTrack("nightly")),
            ("managed", Skip::Managed("Example".into())),
        ];
        assert_eq!(skipped, expected.map(|(label, why)| (label.to_owned(), why)));
    }

    #[test]
    fn this_app_takes_its_own_server_along_and_counts_only_threads_that_stop() {
        let own = Machine {
            is_own: true,
            running: 2,
            continues: true,
            providers: vec!["Codex".into()],
            ..machine("laptop", SERVICE)
        };
        let remote = Machine { running: 1, ..machine("studio", SERVICE) };
        // Its server stays up, so its threads go on.
        let providers = Machine {
            running: 4,
            providers: vec!["Codex".into(), "Claude".into()],
            ..machine("mini", None)
        };
        let machines = vec![providers, remote, own];

        let plan = Plan::new(Some("0.3.0".into()), machines.clone());
        let order: Vec<_> = plan.rows.iter().map(|row| (row.label.as_deref(), row.part)).collect();
        let expected = [
            (Some("laptop"), Some(Part::ThisApp)),
            (Some("studio"), Some(Part::Server)),
            (Some("mini"), None),
        ];
        assert_eq!(order, expected);
        assert_eq!(plan.running(), (3, 2));
        let counts = Counts { app: true, servers: 1, providers: 2, provider_machines: 2 };
        assert_eq!(plan.counts(), counts);

        // Without a new version of this app its server is left alone, and never listed as skipped.
        let plan = Plan::new(None, machines);
        assert_eq!(plan.running(), (1, 0));
        assert_eq!(plan.skipped().count(), 0);
    }

    #[test]
    fn an_app_without_a_server_still_has_a_row() {
        let plan = Plan::new(Some("0.3.0".into()), Vec::new());
        assert_eq!(plan.rows.len(), 1);
        assert_eq!((plan.rows[0].id.clone(), plan.rows[0].part), (None, Some(Part::ThisApp)));
    }
}

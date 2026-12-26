//! The sentences the dialog, the line and the notices share.

use t3_core::App;
use t3_prefs::{t, t_in};

use crate::plan::{Counts, Skip};
use crate::progress::Status;

/// "Update this app, 2 servers, and 3 providers". `None` when there is nothing.
pub fn update(counts: Counts) -> Option<&'static str> {
    Some(match counts {
        Counts { app: true, servers: 1.., providers: 1.., .. } => {
            "Update this app, {servers, plural, one {{servers} server} other {{servers} servers}}, and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { app: true, servers: 1.., .. } => {
            "Update this app and {servers, plural, one {{servers} server} other {{servers} servers}}"
        }
        Counts { app: true, providers: 1.., .. } => {
            "Update this app and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { app: true, .. } => "Update this app",
        Counts { servers: 1.., providers: 1.., .. } => {
            "Update {servers, plural, one {{servers} server} other {{servers} servers}} and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { servers: 1.., .. } => {
            "Update {servers, plural, one {{servers} server} other {{servers} servers}}"
        }
        Counts { providers: 1.., provider_machines: 2.., .. } => {
            "Update {providers, plural, one {{providers} provider} other {{providers} providers}} on {machines, plural, one {{machines} machine} other {{machines} machines}}"
        }
        Counts { providers: 1.., .. } => {
            "Update {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        _ => return None,
    })
}

/// The same about what is done: "Updated 2 servers".
pub fn updated(counts: Counts) -> Option<&'static str> {
    Some(match counts {
        Counts { app: true, servers: 1.., providers: 1.., .. } => {
            "Updated this app, {servers, plural, one {{servers} server} other {{servers} servers}}, and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { app: true, servers: 1.., .. } => {
            "Updated this app and {servers, plural, one {{servers} server} other {{servers} servers}}"
        }
        Counts { app: true, providers: 1.., .. } => {
            "Updated this app and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { app: true, .. } => "Updated this app",
        Counts { servers: 1.., providers: 1.., .. } => {
            "Updated {servers, plural, one {{servers} server} other {{servers} servers}} and {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        Counts { servers: 1.., .. } => {
            "Updated {servers, plural, one {{servers} server} other {{servers} servers}}"
        }
        Counts { providers: 1.., .. } => {
            "Updated {providers, plural, one {{providers} provider} other {{providers} providers}}"
        }
        _ => return None,
    })
}

pub fn sentence(app: &App, source: &str, counts: Counts) -> String {
    let args = [
        ("servers", counts.servers.into()),
        ("providers", counts.providers.into()),
        ("machines", counts.provider_machines.into()),
    ];
    t(app, source, &args)
}

pub fn skip(app: &App, why: &Skip) -> String {
    match why {
        Skip::TurnedOff => t_in(
            app,
            "why a server update was skipped: its saved connection is off",
            "turned off",
            &[],
        ),
        Skip::NotConnected(Some(reason)) => reason.clone(),
        Skip::NotConnected(None) => t(app, "not connected", &[]),
        Skip::Loading => {
            let context = "why a server update was skipped: its settings have not arrived yet";
            t_in(app, context, "still loading", &[])
        }
        Skip::NoPermission => t(app, "no permission", &[]),
        Skip::Updating => t(app, "already updating", &[]),
        Skip::Manual => t(app, "needs a manual update", &[]),
        Skip::OnThatMachine => t(app, "update T3 Code on that machine", &[]),
        Skip::OtherTrack(track) => {
            t(app, "on the {channel} channel", &[("channel", (*track).into())])
        }
        Skip::Managed(organization) => {
            let args = [("organization", organization.as_str().into())];
            t(app, "{organization} manages T3 Code Rune updates.", &args)
        }
    }
}

pub fn status(app: &App, status: Status) -> String {
    let words = match status {
        Status::Providers => "updating providers",
        Status::Waiting => "waiting",
        Status::Downloading => "downloading",
        Status::Restarting => "restarting",
        Status::Done => "done",
        Status::Failed => "failed",
    };
    t(app, words, &[])
}

pub fn elapsed(app: &App, ms: i64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        ..1 => t(app, "<1m", &[]),
        1..60 => t(app, "{minutes}m", &[("minutes", minutes.into())]),
        _ => {
            let args = [("hours", (minutes / 60).into()), ("minutes", (minutes % 60).into())];
            t(app, "{hours}h {minutes}m", &args)
        }
    }
}

#[cfg(test)]
mod tests {
    use t3_prefs::Translator;
    use t3_prefs::client::TimestampFormat;

    use super::*;

    #[test]
    fn every_mix_of_updates_has_a_translated_sentence() {
        let german = Translator::load("de", TimestampFormat::TwentyFourHour);
        for mix in 1..16 {
            let some = |bit: usize| usize::from(mix & bit != 0) * 2;
            let counts = Counts {
                app: mix & 1 != 0,
                servers: some(2),
                providers: some(4),
                provider_machines: some(8),
            };
            let sentences = (update(counts), updated(counts));
            let is_empty = mix & 7 == 0;
            assert_eq!((sentences.0.is_none(), sentences.1.is_none()), (is_empty, is_empty));
            for sentence in [sentences.0, sentences.1].into_iter().flatten() {
                assert!(german.knows(sentence), "{sentence}");
            }
        }
    }
}

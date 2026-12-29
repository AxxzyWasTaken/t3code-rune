//! Saved exceptions name a browser profile, an HTTPS origin (including its port) and the exact
//! self-signed leaf. Check the name, lifetime and usage again on every challenge.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Profile;
use rustls::client::{WebPkiServerVerifier, danger::ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use url::{Host, Url};

// A prompt open during a profile clear must not write back an old exception.
static REVISION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Certificate {
    origin: String,
    fingerprint: String,
    profile: Profile,
    revision: u64,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02X}")).collect()
}

// Only development sites can prompt. DNS lookups cannot turn a public host into a local one.
pub(crate) fn local(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else { return false };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(Host::Domain(name)) => {
            name == "localhost"
                || name.ends_with(".localhost")
                || name.ends_with(".local")
                || name.ends_with(".test")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        None => false,
    }
}

fn folder(profile: &Profile) -> Option<PathBuf> {
    let id = match profile {
        Profile::Main => "main".into(),
        Profile::Named(id) => digest(id.as_bytes()),
        Profile::Private(_) => return None,
    };
    Some(t3_prefs::state_dir().join("browser-certificates").join(id))
}

/// Forget any certificate approvals with this profile's cookies.
pub fn clear(profile: &Profile) -> std::io::Result<()> {
    REVISION.fetch_add(1, Ordering::Relaxed);
    if let Some(path) = folder(profile)
        && let Err(error) = std::fs::remove_dir_all(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error);
    }
    Ok(())
}

impl Certificate {
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn matches(&self, profile: &Profile, url: &str) -> bool {
        self.profile == *profile
            && Url::parse(url).is_ok_and(|url| url.origin().ascii_serialization() == self.origin)
    }

    pub(crate) fn checked(
        profile: &Profile,
        url: &str,
        host: &str,
        port: isize,
        der: &[u8],
    ) -> Option<Self> {
        if !local(url) {
            return None;
        }
        let url = Url::parse(url).ok()?;
        let name = url.host_str()?.trim_matches(['[', ']']);
        if !name.eq_ignore_ascii_case(host)
            || url.port_or_known_default()? as isize != port
            || matches!(profile, Profile::Private(_))
        {
            return None;
        }
        let cert = CertificateDer::from(der);
        let mut anchors = rustls::RootCertStore::empty();
        anchors.add(cert.clone()).ok()?;
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let verifier = WebPkiServerVerifier::builder_with_provider(anchors.into(), provider.into())
            .build()
            .ok()?;
        verifier
            .verify_server_cert(&cert, &[], &ServerName::try_from(name).ok()?, &[], UnixTime::now())
            .ok()?;
        Some(Self {
            profile: profile.clone(),
            revision: REVISION.load(Ordering::Relaxed),
            origin: url.origin().ascii_serialization(),
            fingerprint: digest(der),
        })
    }

    fn path(&self) -> Option<PathBuf> {
        Some(folder(&self.profile)?.join(digest(self.origin.as_bytes())))
    }

    pub(crate) fn trusted(&self) -> bool {
        self.path().is_some_and(|path| self.approved_at(&path))
    }

    fn approved_at(&self, path: &std::path::Path) -> bool {
        std::fs::read_to_string(path).is_ok_and(|saved| saved == self.fingerprint)
    }

    pub fn remember(&self) -> std::io::Result<()> {
        if self.revision != REVISION.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let Some(path) = self.path() else {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        };
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, &self.fingerprint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    // Public DER only. A self-signed P-256 leaf for localhost and studio.local, valid 2020-2050.
    const LEAF: &str = "MIIBTDCB86ADAgECAgEBMAoGCCqGSM49BAMCMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDAgFw0yMDAxMDEwMDAwMDBaGA8yMDUwMDEwMTAwMDAwMFowFDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEX+3EiR1/8CQL302N+GAGLLcOpNENxgv3s5QnebwE54oSNTUAfS5t2XcBbbZQFKKODKOM5G3a8POX21X5wlktbKM0MDIwIgYDVR0RBBswGYIJbG9jYWxob3N0ggxzdHVkaW8ubG9jYWwwDAYDVR0TAQH/BAIwADAKBggqhkjOPQQDAgNIADBFAiBXllSUTT/OMs0imEDj4J7PBcHVkkPDbpk/2TLIyg9M0QIhAIkH+9BFCunMfkFabbtwopAMkBlDNyRNgDhfoFCpJqlF";

    #[test]
    fn a_different_fingerprint_requires_a_new_approval() {
        let der = STANDARD.decode(LEAF).unwrap();
        let leaf =
            Certificate::checked(&Profile::Main, "https://localhost", "localhost", 443, &der)
                .unwrap();
        let path = std::env::temp_dir().join(format!("certificate-test-{}", std::process::id()));
        std::fs::write(&path, leaf.fingerprint()).unwrap();
        assert!(leaf.approved_at(&path));
        std::fs::write(&path, "different").unwrap();
        assert!(!leaf.approved_at(&path));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn approval_is_scoped_and_an_invalid_certificate_never_gets_a_prompt() {
        let mut der = STANDARD.decode(LEAF).unwrap();
        let profile = Profile::Main;
        let url = "https://localhost:8443/project";
        let leaf =
            Certificate::checked(&profile, url, "localhost", 8443, &der).expect("valid leaf");
        assert_eq!(leaf.origin(), "https://localhost:8443");
        assert!(leaf.matches(&profile, "https://localhost:8443/other"));
        assert!(!leaf.matches(&profile, "https://studio.local:8443/"));
        assert!(!leaf.matches(&profile, "https://localhost/"));
        assert!(!leaf.matches(&Profile::Named("work".into()), url));
        assert!(Certificate::checked(&profile, url, "localhost", 443, &der).is_none());
        assert!(Certificate::checked(&profile, url, "studio.local", 8443, &der).is_none());
        assert!(
            Certificate::checked(&profile, "https://wrong.local/", "wrong.local", 443, &der)
                .is_none()
        );
        assert!(
            Certificate::checked(&profile, "https://example.com/", "example.com", 443, &der)
                .is_none()
        );
        assert!(
            Certificate::checked(&Profile::Private("private".into()), url, "localhost", 8443, &der)
                .is_none()
        );
        assert!(
            Certificate::checked(&profile, "http://localhost/", "localhost", 80, &der).is_none()
        );
        *der.last_mut().unwrap() ^= 1;
        assert!(Certificate::checked(&profile, url, "localhost", 8443, &der).is_none());
    }
}

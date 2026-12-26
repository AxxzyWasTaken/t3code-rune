//! The only way out a framed page has. Its browser hands every connection to this SOCKS proxy,
//! which looks names up itself and connects to nothing on this machine or its network. A name that
//! leads here is no way around that, also when it led elsewhere a moment ago.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::rules;

const LIMIT: Duration = Duration::from_secs(10);
/// An address on this machine that only [`super::CLOSED`] asks for.
const CHECK: (IpAddr, u16) = (IpAddr::V4(Ipv4Addr::new(127, 84, 51, 67)), 47951);
static CHECKS: AtomicUsize = AtomicUsize::new(0);

/// The port it listens on, from the first call until the app ends.
pub fn port() -> Option<u16> {
    static PORT: OnceLock<Option<u16>> = OnceLock::new();
    *PORT.get_or_init(|| start().ok())
}

/// How often a browser asked for the closed address here.
pub fn checks() -> usize {
    CHECKS.load(Ordering::SeqCst)
}

fn start() -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let each = move || {
        for browser in listener.incoming().flatten() {
            // Without a thread the connection closes, as from a server that is gone.
            let _ = thread("page-relay", move || drop(serve(browser)));
        }
    };
    thread("page-relays", each)?;
    Ok(port)
}

fn thread(name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(run).map(drop)
}

fn serve(mut browser: TcpStream) -> io::Result<()> {
    const DONE: u8 = 0;
    const NOT_ALLOWED: u8 = 2;
    browser.set_read_timeout(Some(LIMIT))?;
    browser.set_nodelay(true)?;
    let [5, ways] = read(&mut browser)? else { return Ok(()) };
    io::copy(&mut (&browser).take(ways.into()), &mut io::sink())?;
    browser.write_all(&[5, 0])?;
    let [5, 1, _, kind] = read(&mut browser)? else { return Ok(()) };
    let host = match kind {
        1 => Ipv4Addr::from(read::<4>(&mut browser)?).to_string(),
        3 => {
            let [length] = read(&mut browser)?;
            let mut name = vec![0; length.into()];
            browser.read_exact(&mut name)?;
            String::from_utf8(name).map_err(|_| ErrorKind::InvalidData)?
        }
        4 => Ipv6Addr::from(read::<16>(&mut browser)?).to_string(),
        _ => return Ok(()),
    };
    let port = u16::from_be_bytes(read(&mut browser)?);
    let server = connect(&host, port);
    let answer = if server.is_ok() { DONE } else { NOT_ALLOWED };
    browser.write_all(&[5, answer, 0, 1, 0, 0, 0, 0, 0, 0])?;
    let server = server?;
    server.set_nodelay(true)?;
    browser.set_read_timeout(None)?;
    let (from, to) = (browser.try_clone()?, server.try_clone()?);
    thread("page-relay-up", move || pass(&from, &to))?;
    pass(&server, &browser);
    Ok(())
}

fn read<const N: usize>(from: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn pass(mut from: &TcpStream, mut to: &TcpStream) {
    if io::copy(&mut from, &mut to).is_ok() {
        // The other way may still have something to say.
        let _ = to.shutdown(Shutdown::Write);
    } else {
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    }
}

fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    if host.parse() == Ok(CHECK.0) && port == CHECK.1 {
        CHECKS.fetch_add(1, Ordering::SeqCst);
    }
    let mut problem = io::Error::from(ErrorKind::PermissionDenied);
    if rules::is_local_name(host) {
        return Err(problem);
    }
    for address in (host, port).to_socket_addrs()? {
        if !rules::is_outside(address.ip()) {
            continue;
        }
        match TcpStream::connect_timeout(&address, LIMIT) {
            // This machine can have an outside address too.
            Ok(server) if server.local_addr()?.ip() == server.peer_addr()?.ip() => {}
            Ok(server) => return Ok(server),
            Err(error) => problem = error,
        }
    }
    Err(problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_connects_to_nothing_on_this_machine() {
        let here = TcpListener::bind("0.0.0.0:0").unwrap();
        here.set_nonblocking(true).unwrap();
        let port = here.local_addr().unwrap().port();
        // A machine's own name leads to the machine.
        let own = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
        for host in ["localhost", "127.0.0.1", "::ffff:127.0.0.1", "0.0.0.0", own.trim()] {
            let mut browser = TcpStream::connect(("127.0.0.1", super::port().unwrap())).unwrap();
            browser.write_all(&[5, 1, 0]).unwrap();
            assert_eq!(read(&mut browser).unwrap(), [5, 0]);
            browser.write_all(&[5, 1, 0, 3, host.len() as u8]).unwrap();
            browser.write_all(host.as_bytes()).unwrap();
            browser.write_all(&port.to_be_bytes()).unwrap();
            let [5, answer, ..] = read::<10>(&mut browser).unwrap() else { panic!("no answer") };
            assert_ne!(answer, 0, "{host}");
        }
        assert!(here.accept().is_err());
    }
}

//! Who is on the other end of a connection to a forwarded port. A plain port cannot ask for a
//! sign-in, so it serves only this computer's user, as `apps/desktop/src/preview/LoopbackTunnel.ts`
//! does. Windows has no such check.

use std::net::TcpStream;

/// False also when the owner cannot be read.
pub fn is_mine(client: &TcpStream) -> bool {
    let (Ok(theirs), Ok(ours)) = (client.peer_addr(), client.local_addr()) else { return false };
    #[cfg(target_os = "linux")]
    {
        use std::io::BufReader;

        // SAFETY: `getuid` has no arguments and cannot fail.
        let me = unsafe { libc::getuid() };
        ["/proc/net/tcp", "/proc/net/tcp6"].into_iter().find_map(|path| {
            let table = std::fs::File::open(path).ok()?;
            linux_owner(BufReader::new(table), theirs, ours)
        }) == Some(me)
    }
    #[cfg(target_os = "macos")]
    {
        let socket = format!("-iTCP@{}:{}", theirs.ip(), theirs.port());
        // SAFETY: `getuid` has no arguments and cannot fail.
        let me = unsafe { libc::getuid() };
        lsof(&socket).and_then(|listed| mac_owner(&listed, theirs, ours)) == Some(me)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (theirs, ours);
        true
    }
}

/// The owner in the row whose local end is the client's. Rows read `sl local_address rem_address st
/// queues timer retransmits uid ..`, with addresses as `HEXIP:HEXPORT` and each four bytes in the
/// machine's own order. `tcp6` holds IPv4 as `::ffff:a.b.c.d`.
#[cfg(any(target_os = "linux", test))]
fn linux_owner(
    table: impl std::io::BufRead,
    client: std::net::SocketAddr,
    listener: std::net::SocketAddr,
) -> Option<u32> {
    let written = |address: std::net::SocketAddr| {
        let std::net::IpAddr::V4(ip) = address.ip() else { return None };
        let v4 = format!("{:08X}:{:04X}", u32::from_ne_bytes(ip.octets()), address.port());
        let prefix = format!("{:016X}{:08X}", 0, u32::from_ne_bytes([0, 0, 0xff, 0xff]));
        Some([format!("{prefix}{v4}"), v4])
    };
    let (client, listener) = (written(client)?, written(listener)?);
    table.lines().map_while(Result::ok).skip(1).find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let local = fields.next()?;
        let remote = fields.next()?;
        if client.iter().any(|end| end == local) && listener.iter().any(|end| end == remote) {
            return fields.nth(4)?.parse().ok();
        }
        None
    })
}

/// A slow lookup, or output too large to fit in the pipe, fails closed.
#[cfg(target_os = "macos")]
fn lsof(socket: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new("/usr/sbin/lsof")
        .args(["-nP", socket, "-F", "un"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return String::from_utf8(child.wait_with_output().ok()?.stdout).ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// The owner in `lsof -F un`, which prints a process as `p<pid>` and `u<uid>`, then each of its
/// sockets as `n<local>-><remote>`.
#[cfg(any(target_os = "macos", test))]
fn mac_owner(
    listed: &str,
    client: std::net::SocketAddr,
    listener: std::net::SocketAddr,
) -> Option<u32> {
    let socket = format!("n{client}->{listener}");
    let mut owner = None;
    for line in listed.lines() {
        match line.as_bytes().first() {
            Some(b'p') => owner = None,
            Some(b'u') => owner = line[1..].parse().ok(),
            _ if line == socket => return owner,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_endian = "little")]
    fn reads_the_clients_row_and_not_the_listeners() {
        let (client, listener) =
            ("127.0.0.1:50000".parse().unwrap(), "127.0.0.1:3000".parse().unwrap());
        let table =
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid
   0: 0100007F:0BB8 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 1
   1: 0100007F:C350 0100007F:0BB8 01 00000000:00000000 00:00000000 00000000  1001        0 2";
        assert_eq!(linux_owner(table.as_bytes(), client, listener), Some(1001));
        let mapped = "header
   0: 0000000000000000FFFF00000100007F:C350 0000000000000000FFFF00000100007F:0BB8 01 0:0 0:0 0 1002 0 3";
        assert_eq!(linux_owner(mapped.as_bytes(), client, listener), Some(1002));
        assert_eq!(linux_owner(table.as_bytes(), listener, "127.0.0.1:1".parse().unwrap()), None);
    }

    #[test]
    fn reads_the_owner_of_a_socket_in_lsof() {
        let (client, listener) =
            ("127.0.0.1:50000".parse().unwrap(), "127.0.0.1:3000".parse().unwrap());
        let listed = "p10\nu501\nf5\nn127.0.0.1:3000->127.0.0.1:50000\np11\nu502\nf9\nn127.0.0.1:50000->127.0.0.1:3000\n";
        assert_eq!(mac_owner(listed, client, listener), Some(502));
        assert_eq!(mac_owner("p10\nu501\n", client, listener), None);
    }
}

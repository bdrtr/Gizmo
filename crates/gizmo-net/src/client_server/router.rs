//! Asking the home's router to let a friend in: UPnP, which most have and many have on.
//!
//! What a person was told to do by hand — find the router's page, its password, "port forwarding", this
//! machine's number — is a few messages on the home's own network. Nothing here leaves it.

use renet_netcode::generate_random_bytes;
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where every UPnP device of a network listens.
const EVERYONE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
/// Seconds the router is asked to keep the way open; asked again at half of it.
const LEASE: u64 = 3600;
const PATIENCE: Duration = Duration::from_secs(2);

/// A way in, held open until dropped.
pub(super) struct Opening {
    done: Option<Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// (Locked so that a session can be a `World` resource: a bare receiver is not `Sync`.)
    found: Mutex<Receiver<std::io::Result<SocketAddrV4>>>,
    /// Whether the router has answered.
    known: bool,
}

impl Opening {
    /// Asks, on a thread of its own, for UDP `port` of this machine, `lan`, to be reached from outside.
    pub(super) fn ask(lan: Ipv4Addr, port: u16) -> Self {
        Self::ask_at(EVERYONE, lan, port)
    }

    fn ask_at(devices: SocketAddrV4, lan: Ipv4Addr, port: u16) -> Self {
        let (done, stop) = channel::<()>();
        let (tell, found) = channel();
        let thread = std::thread::Builder::new()
            .name("gizmo-net router".to_owned())
            .spawn(move || {
                let opened = Router::find(devices, lan).and_then(|r| {
                    let outside = r.open(lan, port)?;
                    Ok((r, outside))
                });
                let (router, outside) = match opened {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = tell.send(Err(e));
                        return;
                    }
                };
                let _ = tell.send(Ok(outside));
                while stop.recv_timeout(Duration::from_secs(LEASE / 2))
                    == Err(RecvTimeoutError::Timeout)
                {
                    let _ = router.map(lan, port, outside.port(), LEASE);
                }
                let _ = router.unmap(outside.port());
            })
            .ok();
        Self {
            done: Some(done),
            thread,
            found: Mutex::new(found),
            known: false,
        }
    }

    /// The address it is reached at from outside, or why there is none, once: `None` until it is known.
    pub(super) fn found(&mut self) -> Option<std::io::Result<SocketAddrV4>> {
        let found = self.found.get_mut().ok()?.try_recv().ok();
        self.known |= found.is_some();
        found
    }
}

/// The router is asked to close it again; a program that is killed leaves it to the lease. While the
/// router has yet to answer nobody waits for it — it takes seconds, and this may be a game's frame: the
/// thread closes by itself what it finds it has opened.
impl Drop for Opening {
    fn drop(&mut self) {
        drop(self.done.take());
        if let Some(thread) = self.thread.take().filter(|_| self.known) {
            let _ = thread.join();
        }
    }
}

/// Whether `ip` can be somebody's address on the internet. A router that says otherwise is itself behind
/// another: its provider's, usually.
pub(super) fn is_on_the_internet(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || shared
        || a == 0
        || a >= 224)
}

#[derive(Debug)]
struct Router {
    at: SocketAddr,
    path: String,
    /// The service that maps ports, by its full name.
    service: String,
}

fn failed(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, what.into())
}

impl Router {
    fn find(devices: SocketAddrV4, lan: Ipv4Addr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((lan, 0))?;
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let end = Instant::now() + PATIENCE;
        let mut asked = 0;
        let mut buffer = [0u8; 2048];
        while Instant::now() < end {
            // Twice: it is one datagram.
            if asked == 0 || (asked == 1 && end - Instant::now() < PATIENCE / 2) {
                asked += 1;
                for kind in [
                    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
                    "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
                ] {
                    let search = format!(
                        "M-SEARCH * HTTP/1.1\r\nHOST: {EVERYONE}\r\nMAN: \"ssdp:discover\"\r\n\
                         MX: 1\r\nST: {kind}\r\n\r\n"
                    );
                    socket.send_to(search.as_bytes(), devices)?;
                }
            }
            let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                continue;
            };
            let answer = String::from_utf8_lossy(&buffer[..length]);
            let location = answer.lines().find_map(|l| {
                let (name, value) = l.split_once(':')?;
                name.eq_ignore_ascii_case("location").then(|| value.trim())
            });
            // Only what the answering machine says of itself: not an address somewhere else.
            let place = location
                .and_then(url)
                .filter(|(at, _)| at.ip() == from.ip());
            if let Some(router) = place.and_then(|(at, path)| Self::read(at, &path).ok()) {
                return Ok(router);
            }
        }
        Err(failed("no router answered that opens ports (UPnP)"))
    }

    fn read(at: SocketAddr, path: &str) -> std::io::Result<Self> {
        let about = http(at, "GET", path, "", "")?;
        for block in about.split("<service>").skip(1) {
            let Some(service) = tag(block, "serviceType") else {
                continue;
            };
            if !service.contains(":WANIPConnection:") && !service.contains(":WANPPPConnection:") {
                continue;
            }
            let control = tag(block, "controlURL").ok_or_else(|| failed("no control address"))?;
            let (at, path) = match url(control) {
                Some((to, path)) if to.ip() == at.ip() => (to, path),
                Some(_) => return Err(failed("the control address is another machine's")),
                None if control.starts_with('/') => (at, control.to_owned()),
                None => (at, format!("/{control}")),
            };
            return Ok(Self {
                at,
                path,
                service: service.to_owned(),
            });
        }
        Err(failed("the router opens no ports"))
    }

    fn call(&self, action: &str, arguments: &str) -> std::io::Result<String> {
        let service = &self.service;
        let body = format!(
            "<?xml version=\"1.0\"?>\r\n<s:Envelope \
             xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <u:{action} xmlns:u=\"{service}\">{arguments}</u:{action}></s:Body></s:Envelope>\r\n"
        );
        let headers = format!(
            "Content-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{service}#{action}\"\r\n"
        );
        http(self.at, "POST", &self.path, &headers, &body)
    }

    /// The router's own address on the outside.
    fn outside(&self) -> std::io::Result<Ipv4Addr> {
        let answer = self.call("GetExternalIPAddress", "")?;
        tag(&answer, "NewExternalIPAddress")
            .and_then(|ip| ip.parse().ok())
            .ok_or_else(|| failed("the router says no address of its own"))
    }

    fn map(&self, lan: Ipv4Addr, port: u16, outside: u16, lease: u64) -> std::io::Result<()> {
        let arguments = format!(
            "<NewRemoteHost></NewRemoteHost><NewExternalPort>{outside}</NewExternalPort>\
             <NewProtocol>UDP</NewProtocol><NewInternalPort>{port}</NewInternalPort>\
             <NewInternalClient>{lan}</NewInternalClient><NewEnabled>1</NewEnabled>\
             <NewPortMappingDescription>game</NewPortMappingDescription>\
             <NewLeaseDuration>{lease}</NewLeaseDuration>"
        );
        self.call("AddPortMapping", &arguments).map(drop)
    }

    fn unmap(&self, outside: u16) -> std::io::Result<()> {
        let arguments = format!(
            "<NewRemoteHost></NewRemoteHost><NewExternalPort>{outside}</NewExternalPort>\
             <NewProtocol>UDP</NewProtocol>"
        );
        self.call("DeletePortMapping", &arguments).map(drop)
    }

    fn open(&self, lan: Ipv4Addr, port: u16) -> std::io::Result<SocketAddrV4> {
        let ip = self.outside()?;
        if !is_on_the_internet(ip) {
            return Err(failed(
                "the router has no address of its own on the internet",
            ));
        }
        // The same number outside, unless another machine of the home has it.
        let mut outside = port;
        let mut last = failed("no port was opened");
        for _ in 0..4 {
            // (Some routers know only ways that stay open.)
            for lease in [LEASE, 0] {
                match self.map(lan, port, outside, lease) {
                    Ok(()) => return Ok(SocketAddrV4::new(ip, outside)),
                    Err(e) => last = e,
                }
            }
            outside = 20_000 + u16::from_le_bytes(generate_random_bytes()) % 40_000;
        }
        Err(last)
    }
}

/// `http://192.168.1.1:5000/x` as an address and a path. Names are not looked up: a router gives numbers.
fn url(text: &str) -> Option<(SocketAddr, String)> {
    let rest = text.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let at = match host.parse::<SocketAddrV4>() {
        Ok(at) => at,
        Err(_) => SocketAddrV4::new(host.parse().ok()?, 80),
    };
    let path = format!("/{path}");
    let clean = path.chars().all(|c| c.is_ascii_graphic());
    clean.then_some((at.into(), path))
}

/// The text of the first `<name>` in `xml`, whatever prefix it has none of.
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let after = xml.split_once(&format!("<{name}>"))?.1;
    Some(after.split_once("</")?.0.trim())
}

/// One request and its answer's body; an answer that is not "200" is an error with what the router said.
fn http(
    at: SocketAddr,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
) -> std::io::Result<String> {
    const LARGEST: u64 = 256 * 1024;
    if !path.chars().all(|c| c.is_ascii_graphic()) {
        return Err(failed("an address with spaces in it"));
    }
    let mut stream = TcpStream::connect_timeout(&at, PATIENCE)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let request = format!(
        "{method} {path} HTTP/1.0\r\nHost: {at}\r\nConnection: close\r\n{headers}\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = Instant::now() + 2 * PATIENCE;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
            // One that does not close: what it has said is judged below.
            Err(_) if !answer.is_empty() => break,
            Err(e) => return Err(e),
        }
        if answer.len() as u64 > LARGEST || Instant::now() > end {
            return Err(failed("the router says too much"));
        }
        if whole(&answer) {
            break;
        }
    }
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| failed("not an answer"))?;
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let body = if chunked {
        unchunked(body)
    } else {
        body.to_owned()
    };
    if head.split_whitespace().nth(1) == Some("200") {
        return Ok(body);
    }
    let why = tag(&body, "errorDescription").unwrap_or_else(|| head.lines().next().unwrap_or(""));
    Err(failed(format!("the router refused: {why}")))
}

/// Whether an answer has all its head says it has.
fn whole(answer: &[u8]) -> bool {
    let Some(head) = answer.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let text = String::from_utf8_lossy(&answer[..head]).to_ascii_lowercase();
    let length = text.lines().find_map(|l| {
        let value = l.strip_prefix("content-length:")?;
        value.trim().parse::<usize>().ok()
    });
    length.is_some_and(|l| answer.len() - head - 4 >= l)
}

fn unchunked(mut body: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = body.split_once("\r\n") {
        let size = size.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size, 16).unwrap_or(0);
        let Some(chunk) = rest.get(..size).filter(|c| !c.is_empty()) else {
            break;
        };
        out.push_str(chunk);
        body = rest[size..].trim_start_matches("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;

    /// A router that answers as real ones do, and keeps what it was asked. It refuses the first port and
    /// a way with an end, and is at `outside`.
    fn router(outside: &'static str) -> (SocketAddrV4, Arc<Mutex<Vec<String>>>) {
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let web_at = web.local_addr().unwrap();
        let ssdp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(at) = ssdp.local_addr().unwrap() else {
            unreachable!()
        };
        std::thread::spawn(move || {
            let mut b = [0u8; 1024];
            while let Ok((n, from)) = ssdp.recv_from(&mut b) {
                assert!(b[..n].starts_with(b"M-SEARCH"));
                let answer = format!("HTTP/1.1 200 OK\r\nLocation: http://{web_at}/d.xml\r\n\r\n");
                let _ = ssdp.send_to(answer.as_bytes(), from);
            }
        });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in web.incoming() {
                let mut s = stream.unwrap();
                let mut got = Vec::new();
                let mut b = [0u8; 1024];
                while !whole(&got) {
                    let n = s.read(&mut b).unwrap();
                    got.extend_from_slice(&b[..n]);
                }
                let got = String::from_utf8(got).unwrap();
                log.lock().unwrap().push(got.clone());
                let service = "urn:schemas-upnp-org:service:WANIPConnection:1";
                let (status, body) = if got.starts_with("GET /d.xml ") {
                    let about = format!(
                        "<root><service><serviceType>urn:x:service:Other:1</serviceType>\
                         <controlURL>/no</controlURL></service><service><serviceType>{service}\
                         </serviceType><controlURL>/ctl</controlURL></service></root>"
                    );
                    // In two chunks, cut inside a word.
                    let (a, b) = about.split_at(100);
                    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
                    let all = format!(
                        "{head}{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n",
                        100,
                        b.len()
                    );
                    s.write_all(all.as_bytes()).unwrap();
                    continue;
                } else if got.contains("#GetExternalIPAddress\"") {
                    let ip = format!("<NewExternalIPAddress>{outside}</NewExternalIPAddress>");
                    ("200 OK", ip)
                } else if got.contains("#AddPortMapping\"")
                    && (tag(&got, "NewExternalPort") == tag(&got, "NewInternalPort")
                        || tag(&got, "NewLeaseDuration") != Some("0"))
                {
                    let why = "<errorDescription>ConflictInMappingEntry</errorDescription>";
                    ("500 Internal Server Error", why.to_owned())
                } else {
                    ("200 OK", String::new())
                };
                let length = body.len();
                let all = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n{body}");
                s.write_all(all.as_bytes()).unwrap();
            }
        });
        (at, asked)
    }

    fn wait(opening: &mut Opening) -> std::io::Result<SocketAddrV4> {
        loop {
            if let Some(found) = opening.found() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_router_is_asked_and_asked_to_close_it_again() {
        let (at, asked) = router("81.2.69.160");
        let mut opening = Opening::ask_at(at, Ipv4Addr::LOCALHOST, 5017);
        let outside = wait(&mut opening).unwrap();
        assert_eq!(*outside.ip(), Ipv4Addr::new(81, 2, 69, 160));
        assert_ne!(outside.port(), 5017, "that one was taken");
        drop(opening);
        let asked = asked.lock().unwrap();
        let last = asked.last().unwrap();
        assert!(last.contains("#DeletePortMapping\""), "{last}");
        let port = outside.port().to_string();
        assert_eq!(tag(last, "NewExternalPort"), Some(port.as_str()));
    }

    /// Given up before the router has said anything: whoever does is not kept, in the middle of a game's
    /// frame, and what is opened after all is closed.
    #[test]
    fn giving_up_waits_for_no_router() {
        let (at, asked) = router("81.2.69.160");
        let start = Instant::now();
        drop(Opening::ask_at(at, Ipv4Addr::LOCALHOST, 5017));
        // (One that does not answer at all takes `PATIENCE`.)
        let nobody = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9);
        drop(Opening::ask_at(nobody, Ipv4Addr::LOCALHOST, 5017));
        assert!(start.elapsed() < PATIENCE / 4);
        while !(asked.lock().unwrap().last()).is_some_and(|a| a.contains("#DeletePortMapping\"")) {
            assert!(start.elapsed() < 5 * PATIENCE, "left open");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A provider that puts many homes behind one address: nothing is opened that leads nowhere.
    #[test]
    fn a_router_behind_another_opens_nothing() {
        let (at, asked) = router("100.71.3.4");
        let mut opening = Opening::ask_at(at, Ipv4Addr::LOCALHOST, 5017);
        assert!(wait(&mut opening).is_err());
        drop(opening);
        let asked = asked.lock().unwrap();
        assert!(!asked.iter().any(|a| a.contains("AddPortMapping")));
    }

    /// The router of the network this runs in: only asked what it is, nothing is opened.
    /// `cargo test -p gizmo-net --features client-server -- --ignored --nocapture this_homes`
    #[test]
    #[ignore = "asks the router of the network it runs in"]
    fn this_homes_router_is_understood() {
        let lan = super::super::invite::lan_address().expect("a network");
        let router = Router::find(EVERYONE, lan).expect("a router");
        // (A mobile provider's says none: it is behind the provider's.)
        let outside = router.outside().map(is_on_the_internet);
        println!("{} on the internet itself: {outside:?}", router.service);
    }
}

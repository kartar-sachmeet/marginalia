//! The wire between the tablet and the computer: one JSON [`Change`] per line
//! over TCP, read and written on background threads so neither screen waits.
//!
//! The tablet listens ([`Listener`]) while a board is open; the computer keeps
//! trying to connect ([`Connector`]) and reconnects when the cable comes back.

use super::Change;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

/// How often the background threads look up from waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
#[cfg(any(test, feature = "emulator"))]
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
#[cfg(any(test, feature = "emulator"))]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the tablet may take to say hello with its board.
#[cfg(any(test, feature = "emulator"))]
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// One live connection to the other side.
pub struct Link {
    incoming: Receiver<Change>,
    outgoing: Sender<Change>,
    alive: Arc<AtomicBool>,
}

impl Link {
    pub fn over(stream: TcpStream) -> std::io::Result<Self> {
        // Strokes are small and frequent; send each one now.
        stream.set_nodelay(true)?;
        let alive = Arc::new(AtomicBool::new(true));
        let (to_app, incoming) = mpsc::channel();
        let (outgoing, from_app) = mpsc::channel::<Change>();
        let reader = BufReader::new(stream.try_clone()?);
        let reader_alive = alive.clone();
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Change>(&line) {
                    Ok(change) => {
                        if to_app.send(change).is_err() {
                            break;
                        }
                    }
                    Err(error) => eprintln!("marginalia: board: ignoring a message: {error}"),
                }
            }
            reader_alive.store(false, Ordering::SeqCst);
        });
        let writer_alive = alive.clone();
        let mut writer = stream;
        std::thread::spawn(move || {
            for change in from_app {
                let Ok(mut line) = serde_json::to_string(&change) else { continue };
                line.push('\n');
                if writer.write_all(line.as_bytes()).and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
            writer_alive.store(false, Ordering::SeqCst);
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        Ok(Self { incoming, outgoing, alive })
    }

    pub fn send(&self, change: Change) {
        if self.outgoing.send(change).is_err() {
            self.alive.store(false, Ordering::SeqCst);
        }
    }

    /// Everything the other side sent since the last call.
    pub fn received(&self) -> Vec<Change> {
        let mut changes = Vec::new();
        loop {
            match self.incoming.try_recv() {
                Ok(change) => changes.push(change),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.alive.store(false, Ordering::SeqCst);
                    break;
                }
            }
        }
        changes
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

/// The tablet's side: accepts the computer while a board is open.
pub struct Listener {
    accepted: Receiver<Link>,
    stop: Arc<AtomicBool>,
}

impl Listener {
    pub fn start(address: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (hand_over, accepted) = mpsc::channel();
        let stopping = stop.clone();
        std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let link = stream.set_nonblocking(false).and_then(|()| Link::over(stream));
                        if let Ok(link) = link {
                            if hand_over.send(link).is_err() {
                                break;
                            }
                        }
                    }
                    Err(_) => std::thread::sleep(POLL_INTERVAL),
                }
            }
        });
        Ok(Self { accepted, stop })
    }

    /// The newest computer to connect, if one did.
    pub fn accepted(&self) -> Option<Link> {
        self.accepted.try_iter().last()
    }

    /// The port it listens on (tests listen on any free port).
    #[cfg(test)]
    fn bound(address: SocketAddr) -> std::io::Result<(Self, u16)> {
        let probe = TcpListener::bind(address)?;
        let port = probe.local_addr()?.port();
        drop(probe);
        Ok((Self::start(SocketAddr::new(address.ip(), port))?, port))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// The computer's side: keeps connecting to the tablet, and again after a drop.
#[cfg(any(test, feature = "emulator"))]
pub struct Connector {
    links: Receiver<Link>,
}

#[cfg(any(test, feature = "emulator"))]
impl Connector {
    pub fn start(address: SocketAddr) -> Self {
        let (hand_over, links) = mpsc::channel();
        std::thread::spawn(move || loop {
            let link = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).and_then(greeted).and_then(Link::over);
            match link {
                Ok(link) => {
                    let alive = link.alive.clone();
                    if hand_over.send(link).is_err() {
                        return;
                    }
                    while alive.load(Ordering::SeqCst) {
                        std::thread::sleep(POLL_INTERVAL);
                    }
                }
                Err(_) => std::thread::sleep(RETRY_INTERVAL),
            }
        });
        Self { links }
    }

    /// A new connection, when one was made.
    pub fn connected(&self) -> Option<Link> {
        self.links.try_iter().last()
    }
}

/// Waits for the tablet's first words, which it sends on connecting. Through an
/// SSH tunnel every connection is accepted, even with no board open behind it.
#[cfg(any(test, feature = "emulator"))]
fn greeted(stream: TcpStream) -> std::io::Result<TcpStream> {
    stream.set_read_timeout(Some(HELLO_TIMEOUT))?;
    if stream.peek(&mut [0])? == 0 {
        return Err(std::io::ErrorKind::ConnectionAborted.into());
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Board, PenColor};
    use crate::ink::StrokePoint;
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::Instant;

    fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn changes_cross_both_ways() {
        let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let (listener, port) = Listener::bound(local).unwrap();
        let connector = Connector::start(SocketAddr::new(local.ip(), port));
        let tablet = wait_for(|| listener.accepted());
        tablet.send(Change::Snapshot(Board { top: 300.0, ..Board::default() }));
        let computer = wait_for(|| connector.connected());

        let point = StrokePoint { x: 1.0, y: 2.0, pressure: 0.5 };
        computer.send(Change::Begin { id: "d1".into(), color: PenColor::Green, width: 4.0, point });

        let at_computer = wait_for(|| computer.received().pop());
        assert!(matches!(at_computer, Change::Snapshot(board) if board.top == 300.0));
        let at_tablet = wait_for(|| tablet.received().pop());
        assert!(matches!(at_tablet, Change::Begin { color: PenColor::Green, .. }));

        drop(computer);
        wait_for(|| (!tablet.is_alive()).then_some(()));
    }

    #[test]
    fn a_tunnel_to_a_closed_board_is_no_connection() {
        let tunnel = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let connector = Connector::start(tunnel.local_addr().unwrap());
        drop(tunnel.accept().unwrap());
        tunnel.accept().unwrap(); // it is trying again
        assert!(connector.connected().is_none());
    }
}

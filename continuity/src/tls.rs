//! One RPC per authenticated TLS 1.3 connection. The local operator pins
//! both ends out of band. A failed exchange is never retried implicitly.
use super::{wire, Channel, Error, Handle, Head, Record, Result, Witness, WitnessId};
use rustls::{
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
    server::WebPkiClientVerifier,
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    cell::RefCell,
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Cert = CertificateDer<'static>;
const PROTOCOL: &[u8] = if super::SMALL_FIXTURE {
    b"raspel-witness-lab-4k/1"
} else {
    b"raspel-witness/1"
};

struct Identity {
    roots: RootCertStore,
    leaf: Cert,
    key: PrivateKeyDer<'static>,
    peer: Cert,
}

impl Identity {
    fn load(dir: &Path) -> Result<Self> {
        let read = |name: &str| fs::read(dir.join(name)).map_err(|_| Error::Invalid);
        let mut roots = RootCertStore::empty();
        roots
            .add(read("ca.der")?.into())
            .map_err(|_| Error::Invalid)?;
        let leaf = read("cert.der")?.into();
        let key = Zeroizing::new(read("key.der")?);
        let key = PrivateKeyDer::try_from(key.as_slice())
            .map_err(|_| Error::Invalid)?
            .clone_key();
        let peer = Cert::from(read("peer.der")?);
        if peer.is_empty() || leaf == peer {
            return Err(Error::Invalid);
        }
        Ok(Self {
            roots,
            leaf,
            key,
            peer,
        })
    }
}

// The deadline covers connect, handshake and every partial read/write.
// A peer sending an occasional byte cannot reset the budget.
struct Socket(TcpStream, Instant);
impl Socket {
    fn remaining(&self) -> io::Result<Duration> {
        self.1
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}
impl Read for Socket {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(Some(self.remaining()?))?;
        self.0.read(bytes)
    }
}
impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.set_write_timeout(Some(self.remaining()?))?;
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

// The existing wire codec alternates between its two halves. Both must
// use the very same TLS state, including buffered authenticated plaintext.
struct Half<'a, T>(&'a RefCell<T>);
impl<T: Read> Read for Half<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}
impl<T: Write> Write for Half<'_, T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

fn check(state: &rustls::CommonState, peer: &Cert) -> Result<()> {
    if state.is_handshaking()
        || state.alpn_protocol() != Some(PROTOCOL)
        || state.peer_certificates().and_then(|c| c.first()) != Some(peer)
    {
        return Err(Error::Integrity);
    }
    Ok(())
}

fn deadline(timeout: Duration) -> Result<Instant> {
    if timeout.is_zero() {
        return Err(Error::Invalid);
    }
    Instant::now().checked_add(timeout).ok_or(Error::Invalid)
}

/// Pin one server name, leaf and destination for this roster position.
/// Provision a separate identity directory for each independent witness.
#[derive(Clone)]
pub struct Remote {
    addr: SocketAddr,
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
    peer: Cert,
    timeout: Duration,
}

impl Remote {
    pub fn new(addr: SocketAddr, name: &str, dir: &Path, timeout: Duration) -> Result<Self> {
        deadline(timeout)?;
        let name = ServerName::try_from(name.to_owned()).map_err(|_| Error::Invalid)?;
        let id = Identity::load(dir)?;
        let mut config = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Invalid)?
        .with_root_certificates(id.roots)
        .with_client_auth_cert(vec![id.leaf], id.key)
        .map_err(|_| Error::Invalid)?;
        config.alpn_protocols = vec![PROTOCOL.to_vec()];
        config.resumption = rustls::client::Resumption::disabled();
        Ok(Self {
            addr,
            name,
            config: Arc::new(config),
            peer: id.peer,
            timeout,
        })
    }

    fn exchange<T>(&self, rpc: impl FnOnce(&mut dyn Witness) -> Result<T>) -> Result<T> {
        let end = deadline(self.timeout)?;
        let socket =
            TcpStream::connect_timeout(&self.addr, self.timeout).map_err(|_| Error::Unavailable)?;
        let mut socket = Socket(socket, end);
        let mut conn = ClientConnection::new(self.config.clone(), self.name.clone())
            .map_err(|_| Error::Invalid)?;
        conn.complete_io(&mut socket)
            .map_err(|_| Error::Unavailable)?;
        check(&conn, &self.peer)?;
        let tls = RefCell::new(StreamOwned::new(conn, socket));
        let result = rpc(&mut Channel::new(Half(&tls), Half(&tls)));
        if Instant::now() >= end {
            return Err(Error::Unavailable);
        }
        result
    }
}
impl Witness for Remote {
    fn load(&mut self, db: WitnessId, handle: Handle) -> Result<Record> {
        self.exchange(|c| c.load(db, handle))
    }
    fn commit(
        &mut self,
        db: WitnessId,
        handle: Handle,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<()> {
        self.exchange(|c| c.commit(db, handle, expected, next))
    }
}

/// Server endpoint for one authorized client certificate. The application
/// controls listener exposure, maximum concurrency and storage placement.
pub struct Server {
    config: Arc<ServerConfig>,
    peer: Cert,
}
impl Server {
    pub fn new(dir: &Path) -> Result<Self> {
        let id = Identity::load(dir)?;
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(id.roots),
            Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .build()
        .map_err(|_| Error::Invalid)?;
        let mut config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Invalid)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![id.leaf], id.key)
        .map_err(|_| Error::Invalid)?;
        config.alpn_protocols = vec![PROTOCOL.to_vec()];
        config.send_tls13_tickets = 0;
        Ok(Self {
            config: Arc::new(config),
            peer: id.peer,
        })
    }

    pub fn serve_one(
        &self,
        db: &mut impl Witness,
        stream: TcpStream,
        timeout: Duration,
    ) -> Result<()> {
        let mut socket = Socket(stream, deadline(timeout)?);
        let mut conn = ServerConnection::new(self.config.clone()).map_err(|_| Error::Invalid)?;
        conn.complete_io(&mut socket)
            .map_err(|_| Error::Unavailable)?;
        check(&conn, &self.peer)?;
        let tls = RefCell::new(StreamOwned::new(conn, socket));
        wire::serve_requests(db, Half(&tls), Half(&tls), true)
    }
}

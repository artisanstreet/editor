use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

#[derive(Debug)]
pub struct ClosingListener {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ClosingListener {
    pub fn bind() -> Self {
        Self::bind_at(SocketAddr::from(([127, 0, 0, 1], 0)))
    }

    pub fn bind_at(address: SocketAddr) -> Self {
        let listener = TcpListener::bind(address).expect("bind a loopback listener");
        let address = listener
            .local_addr()
            .expect("read the loopback listener's address");
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let worker = std::thread::spawn(move || {
            for connection in listener.incoming() {
                drop(connection);
                if stop.load(Ordering::SeqCst) {
                    return;
                }
            }
        });
        Self {
            address,
            stopping,
            worker: Some(worker),
        }
    }

    pub const fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for ClosingListener {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        match TcpStream::connect_timeout(&self.address, crate::wait::LIVENESS) {
            Ok(wake) => drop(wake),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                ) => {}
            Err(error) => panic!("the closing listener's wake-up connection failed: {error}"),
        }
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .expect("invariant: the closing listener's worker exits cleanly");
        }
    }
}

#[derive(Debug)]
pub struct SilentListener {
    _listener: TcpListener,
    address: SocketAddr,
}

impl SilentListener {
    pub fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback listener");
        let address = listener
            .local_addr()
            .expect("read the loopback listener's address");
        Self {
            _listener: listener,
            address,
        }
    }

    pub const fn address(&self) -> SocketAddr {
        self.address
    }
}

#[cfg(unix)]
#[derive(Debug)]
pub struct PortReservation {
    _socket: socket2::Socket,
    _claim: std::net::UdpSocket,
    address: SocketAddr,
}

#[cfg(unix)]
impl PortReservation {
    pub fn loopback() -> Self {
        probed_ports(RESERVED_PORTS)
            .find_map(Self::at)
            .expect("invariant: 256 probes found no free loopback port to reserve below 20 000")
    }

    pub fn at(port: u16) -> Option<Self> {
        use socket2::{Domain, Socket, Type};
        let claim = match std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, port)) {
            Ok(claim) => claim,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return None,
            Err(error) => panic!("claim port {port} against other reservations: {error}"),
        };
        let socket =
            Socket::new(Domain::IPV4, Type::STREAM, None).expect("open a port reservation socket");
        socket
            .set_reuse_address(true)
            .expect("let the reserved port's owner bind beside the reservation");
        let address = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        match socket.bind(&SocketAddr::from(([0, 0, 0, 0], port)).into()) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return None,
            Err(error) => panic!("reserve port {port} on every address: {error}"),
        }
        match TcpListener::bind(address) {
            Ok(owner) => drop(owner),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return None,
            Err(error) => {
                panic!("check that {address} can take the reserved port's owner: {error}")
            }
        }
        Some(Self {
            _socket: socket,
            _claim: claim,
            address,
        })
    }

    pub const fn address(&self) -> SocketAddr {
        self.address
    }
}

#[derive(Clone, Copy)]
struct PortRange {
    first: u16,
    slots: u16,
    width: u16,
}

#[cfg(unix)]
const RESERVED_PORTS: PortRange = PortRange {
    first: 10_000,
    slots: 10_000,
    width: 1,
};

const PORT_PAIRS: PortRange = PortRange {
    first: 20_000,
    slots: 6_000,
    width: 2,
};

fn probed_ports(range: PortRange) -> impl Iterator<Item = u16> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seed = std::process::id().wrapping_mul(2_654_435_761).wrapping_add(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos()),
    );
    (0..256).map(move |_| {
        let step = NEXT.fetch_add(1, Ordering::Relaxed);
        let slot = seed.wrapping_add(step.wrapping_mul(131)) % u32::from(range.slots);
        u16::try_from(u32::from(range.first) + slot * u32::from(range.width))
            .expect("invariant: every probed port range ends below 32 000")
    })
}

pub fn free_port_pair() -> SocketAddr {
    for port in probed_ports(PORT_PAIRS) {
        let Ok(primary) = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)) else {
            continue;
        };
        let address = primary
            .local_addr()
            .expect("read the probe listener's address");
        if TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port + 1)).is_ok() {
            return address;
        }
    }
    panic!("invariant: 256 probes found no free adjacent loopback port pair below 32 000");
}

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
    address: SocketAddr,
}

#[cfg(unix)]
impl PortReservation {
    pub fn loopback() -> Self {
        use socket2::{Domain, Socket, Type};
        let socket =
            Socket::new(Domain::IPV4, Type::STREAM, None).expect("open a port reservation socket");
        socket
            .set_reuse_address(true)
            .expect("let the reserved port's owner bind beside the reservation");
        socket
            .bind(&SocketAddr::from(([0, 0, 0, 0], 0)).into())
            .expect("reserve a port on every address");
        let port = socket
            .local_addr()
            .expect("read the reserved address")
            .as_socket()
            .expect("invariant: an IPv4 reservation has a socket address")
            .port();
        Self {
            _socket: socket,
            address: SocketAddr::from(([127, 0, 0, 1], port)),
        }
    }

    pub const fn address(&self) -> SocketAddr {
        self.address
    }
}

pub fn free_port_pair() -> SocketAddr {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    const BELOW_EPHEMERAL_PORTS: u32 = 20_000;
    const PAIRS: u32 = 6_000;
    let seed = std::process::id().wrapping_mul(2_654_435_761).wrapping_add(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos()),
    );
    for _ in 0..256 {
        let step = NEXT.fetch_add(1, Ordering::Relaxed);
        let pair = seed.wrapping_add(step.wrapping_mul(131)) % PAIRS;
        let port = u16::try_from(BELOW_EPHEMERAL_PORTS + pair * 2)
            .expect("invariant: every pair starts below 32 000");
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

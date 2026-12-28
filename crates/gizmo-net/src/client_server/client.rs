use super::error::NetError;
use super::protocol::{
    connection_config, ClientChannel, ClientMessage, ServerChannel, ServerMessage, PROTOCOL_ID,
};
use super::server::CODED_ADDRESS;
use super::session::JoinCode;
use renet::RenetClient;
use renet_netcode::{
    ClientAuthentication, ConnectToken, NetcodeClientTransport, NetcodeTransportError,
};
use std::io::ErrorKind;
use std::net::UdpSocket;
use std::time::{Duration, SystemTime};

/// A renet-based client: bundles the [`RenetClient`] with its netcode transport.
pub struct NetworkClient {
    /// The underlying renet client (message queues, connection state).
    pub client: RenetClient,
    /// The netcode UDP transport driving the connection.
    pub transport: NetcodeClientTransport,
}

impl NetworkClient {
    /// Creates a client that will connect to a server.
    ///
    /// `client_id` must be supplied by the caller, unique and ideally unpredictable. (The
    /// "current millisecond" that used to be baked in here was open to both collisions and
    /// prediction.)
    ///
    /// Returns an error rather than panicking if address parsing, socket binding or transport
    /// setup fails.
    pub fn new(server_addr: &str, client_id: u64) -> Result<Self, NetError> {
        let server_addr: std::net::SocketAddr = server_addr.parse()?;
        let authentication = ClientAuthentication::Unsecure {
            client_id,
            protocol_id: PROTOCOL_ID,
            server_addr,
            user_data: None,
        };
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        Self::open(server_addr, client_id, authentication, socket)
    }

    /// [`new`](Self::new) for a server opened with a [`JoinCode`]
    /// ([`ServerOptions::code`](super::server::ServerOptions::code)): what the two send each other is
    /// encrypted, and with another code the server does not answer at all.
    ///
    /// Such a connection is given up after eight seconds of silence, on both ends, not fifteen: the
    /// server frees a lost player's id sooner, for [`Rejoin`](super::session::Rejoin) to come back
    /// under.
    pub fn with_code(server_addr: &str, client_id: u64, code: &JoinCode) -> Result<Self, NetError> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        Self::coded(server_addr.parse()?, client_id, code, socket)
    }

    pub(super) fn coded(
        server_addr: std::net::SocketAddr,
        client_id: u64,
        code: &JoinCode,
        socket: UdpSocket,
    ) -> Result<Self, NetError> {
        /// The netcode's own clocks differ by at most this between two players' machines: a token is
        /// refused once it has expired by the server's clock.
        const EXPIRES_SECS: u64 = 24 * 60 * 60;
        const TIMEOUT_SECS: i32 = 8;
        let connect_token = ConnectToken::generate(
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?,
            PROTOCOL_ID,
            EXPIRES_SECS,
            client_id,
            TIMEOUT_SECS,
            vec![server_addr, CODED_ADDRESS],
            None,
            &code.key(),
        )
        .map_err(|e| NetError::Transport(Box::new(e)))?;
        let authentication = ClientAuthentication::Secure { connect_token };
        Self::open(server_addr, client_id, authentication, socket)
    }

    fn open(
        server_addr: std::net::SocketAddr,
        client_id: u64,
        authentication: ClientAuthentication,
        socket: UdpSocket,
    ) -> Result<Self, NetError> {
        let client = RenetClient::new(connection_config());
        let current_time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let transport = NetcodeClientTransport::new(current_time, authentication, socket)
            .map_err(|e| NetError::Transport(Box::new(e)))?;

        tracing::info!(server = %server_addr, client_id, "Netcode istemcisi oluşturuldu, sunucuya bağlanılıyor");
        Ok(Self { client, transport })
    }

    /// Advances the client by `dt_secs`, processing incoming packets. Call once per frame.
    ///
    /// Both halves — see `NetworkServer::update` for what the missing one cost. `RenetClient::update`
    /// is the connection clock (reliability, resend timers, RTT); `NetcodeClientTransport::update`
    /// is the netcode. Only the second was being called.
    ///
    /// A connection that is over ([`is_disconnected`](Self::is_disconnected)) is left alone: the
    /// transport answers every call on one with an error, and a game that went on driving a
    /// client that had timed out — it has no reason not to — was warned about it twice a frame
    /// for as long as it ran (Tepiş, 2026-12-22). The end of a connection is said once.
    pub fn update(&mut self, dt_secs: f64) {
        if self.client.is_disconnected() {
            return;
        }
        let dt = Duration::from_secs_f64(dt_secs);
        // Connection clock first, then the netcode transport — the order renet's own examples use.
        self.client.update(dt);
        if let Err(e) = self.transport.update(dt, &mut self.client) {
            // Windows says so when nobody is at the address yet, for every datagram sent there.
            if matches!(&e, NetcodeTransportError::IO(e) if e.kind() == ErrorKind::ConnectionReset)
            {
                return;
            }
            if !self.ended(&e) {
                tracing::warn!(error = %e, "İstemci taşıma güncellemesi başarısız");
            }
        }
    }

    /// Whether an error from the transport is the connection ending, which is said once and is
    /// not a fault. The netcode gives a connection up on its own and tells the renet half on its
    /// next call; that call is not going to come, so it is told here.
    fn ended(&mut self, error: &dyn std::fmt::Display) -> bool {
        let over = self.transport.disconnect_reason().is_some() || self.client.is_disconnected();
        if over {
            self.client.disconnect_due_to_transport();
            tracing::info!(reason = %error, "İstemcinin bağlantısı bitti");
        }
        over
    }

    /// Flushes queued messages out over the network. Call after enqueuing this frame's messages.
    /// Does nothing on a connection that is over.
    pub fn send_packets(&mut self) {
        if self.client.is_disconnected() {
            return;
        }
        if let Err(e) = self.transport.send_packets(&mut self.client) {
            if !self.ended(&e) {
                tracing::warn!(error = %e, "İstemci paket gönderimi başarısız");
            }
        }
    }

    /// Whether the connection to the server is up.
    pub fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    /// Whether the connection is over: refused, timed out (15 s without a word from the server),
    /// closed by the server, or left with [`disconnect`](Self::disconnect). Neither this nor
    /// [`is_connected`](Self::is_connected) while the handshake is still under way.
    ///
    /// A client that is over stays over: to try again, make a new one.
    pub fn is_disconnected(&self) -> bool {
        self.client.is_disconnected()
    }

    /// Seconds since anything was last heard from the server. A connection is given up at 15;
    /// long before that this is how a game knows to say so and stop predicting.
    pub fn silence(&self) -> f64 {
        self.transport
            .time_since_last_received_packet()
            .as_secs_f64()
    }

    /// Leaves: tells the server, which frees the client's place at once. Dropping the client
    /// does this too.
    ///
    /// Without it the server learns that a client has gone only by not hearing from it, fifteen
    /// seconds later — its player stood on the pitch that long after the window was closed
    /// (Tepiş, 2026-12-22).
    pub fn disconnect(&mut self) {
        if !self.client.is_disconnected() {
            self.transport.disconnect();
            self.client.disconnect();
        }
    }

    /// Queues `message` for the server; it leaves with the next
    /// [`send_packets`](Self::send_packets). See [`NetworkServer::send`](super::server::NetworkServer::send)
    /// for why these exist. On the unreliable [`ClientChannel::Command`], for inputs: what may not go
    /// missing is for [`send_reliable`](Self::send_reliable).
    pub fn send(&mut self, message: &ClientMessage) -> Result<(), NetError> {
        let bytes = message.encode()?;
        self.client.send_message(ClientChannel::Command, bytes);
        Ok(())
    }

    /// Queues one message on [`ClientChannel::Reliable`]: it arrives, once, and in the order it was sent
    /// among those sent this way, however many datagrams the network loses. For what may not go missing: a
    /// door closed, a dose given, an answer. [`send`](Self::send) had the only channel, and that one drops.
    ///
    /// It says nothing about the inputs, which travel apart and may overtake it: a message that belongs to
    /// one says its tick. What is still on its way when the connection ends is lost with it.
    pub fn send_reliable(&mut self, message: &ClientMessage) -> Result<(), NetError> {
        let bytes = message.encode()?;
        self.client.send_message(ClientChannel::Reliable, bytes);
        Ok(())
    }

    /// Everything the server sent since the last call, reliable channel first. A malformed
    /// message is dropped with a warning.
    pub fn receive(&mut self) -> Vec<ServerMessage> {
        let mut out = Vec::new();
        for channel in [ServerChannel::Reliable, ServerChannel::Unreliable] {
            let id: u8 = channel.into();
            while let Some(bytes) = self.client.receive_message(id) {
                out.extend(ServerMessage::decode(&bytes));
            }
        }
        out
    }
}

/// A client that goes away says so ([`NetworkClient::disconnect`]).
impl Drop for NetworkClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

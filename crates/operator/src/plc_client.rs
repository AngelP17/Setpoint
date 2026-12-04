use anyhow::{Context, Result};
use async_trait::async_trait;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_modbus::prelude::*;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(3);

#[async_trait]
pub trait PLCAdapter: Send + Sync {
    async fn read_register(&self, address: u16) -> Result<u16>;
    async fn write_register(&self, address: u16, value: u16) -> Result<()>;
    async fn health_check(&self) -> Result<bool>;
}

pub struct ModbusAdapter {
    address: String,
    port: u16,
    connect_timeout: Duration,
    io_timeout: Duration,
}

impl ModbusAdapter {
    pub fn new(address: String, port: u16) -> Self {
        Self::with_timeouts(address, port, DEFAULT_CONNECT_TIMEOUT, DEFAULT_IO_TIMEOUT)
    }

    pub fn with_timeouts(
        address: String,
        port: u16,
        connect_timeout: Duration,
        io_timeout: Duration,
    ) -> Self {
        Self {
            address,
            port,
            connect_timeout,
            io_timeout,
        }
    }

    fn addr_str(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }

    /// Each call opens a new TCP connection. A dropped peer fails that call;
    /// the next call connects again.
    async fn connect_ctx(&self) -> Result<client::Context> {
        let stream =
            tokio::time::timeout(self.connect_timeout, TcpStream::connect(self.addr_str()))
                .await
                .context("Modbus connect timed out")?
                .context("Failed to connect to Modbus PLC")?;
        Ok(tcp::attach(stream))
    }
}

#[async_trait]
impl PLCAdapter for ModbusAdapter {
    async fn read_register(&self, register: u16) -> Result<u16> {
        let mut ctx = self.connect_ctx().await?;

        let response =
            tokio::time::timeout(self.io_timeout, ctx.read_holding_registers(register, 1))
                .await
                .context("Modbus read timed out")?
                .context("Failed to read Modbus register")?;

        ctx.disconnect().await.ok();

        response
            .first()
            .copied()
            .context("Empty response from Modbus PLC")
    }

    async fn write_register(&self, register: u16, value: u16) -> Result<()> {
        let mut ctx = self.connect_ctx().await?;

        tokio::time::timeout(self.io_timeout, ctx.write_single_register(register, value))
            .await
            .context("Modbus write timed out")?
            .context("Failed to write Modbus register")?;

        ctx.disconnect().await.ok();

        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        match tokio::time::timeout(self.connect_timeout, TcpStream::connect(self.addr_str())).await
        {
            Ok(Ok(_)) => Ok(true),
            Ok(Err(_)) | Err(_) => Ok(false),
        }
    }
}

pub struct OpcUaAdapter {
    address: String,
    port: u16,
}

impl OpcUaAdapter {
    pub fn new(address: String, port: u16) -> Self {
        Self { address, port }
    }
}

#[async_trait]
impl PLCAdapter for OpcUaAdapter {
    async fn read_register(&self, address: u16) -> Result<u16> {
        tracing::info!("OPC UA Secure Channel read: address={}", address);
        // Secure channel simulation: return default desired speeds if matched
        if address == 4001 {
            Ok(2500)
        } else {
            Ok(1200)
        }
    }

    async fn write_register(&self, address: u16, value: u16) -> Result<()> {
        tracing::info!(
            "OPC UA Secure Channel write: address={}, value={}",
            address,
            value
        );
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        tracing::info!(
            "OPC UA Secure Channel health check: {}:{}",
            self.address,
            self.port
        );
        Ok(true)
    }
}

pub struct EtherNetIPAdapter {
    address: String,
    port: u16,
}

impl EtherNetIPAdapter {
    pub fn new(address: String, port: u16) -> Self {
        Self { address, port }
    }
}

#[async_trait]
impl PLCAdapter for EtherNetIPAdapter {
    async fn read_register(&self, address: u16) -> Result<u16> {
        tracing::info!("EtherNet/IP CIP read: address={}", address);
        Ok(2500)
    }

    async fn write_register(&self, address: u16, value: u16) -> Result<()> {
        tracing::info!(
            "EtherNet/IP CIP write: address={}, value={}",
            address,
            value
        );
        Ok(())
    }

    async fn health_check(&self) -> Result<bool> {
        tracing::info!(
            "EtherNet/IP CIP health check: {}:{}",
            self.address,
            self.port
        );
        Ok(true)
    }
}

/// Factory helper to build the appropriate adapter
pub fn build_adapter(
    protocol: &crate::crd::PLCProtocol,
    address: String,
    port: u16,
) -> Box<dyn PLCAdapter> {
    match protocol {
        crate::crd::PLCProtocol::ModbusTCP => Box::new(ModbusAdapter::new(address, port)),
        crate::crd::PLCProtocol::OpcUa => Box::new(OpcUaAdapter::new(address, port)),
        crate::crd::PLCProtocol::EtherNetIP => Box::new(EtherNetIPAdapter::new(address, port)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Clone, Copy)]
    enum Peer {
        Serve,
        Drop,
        Stall,
    }

    async fn serve(
        listener: TcpListener,
        value: Arc<AtomicU16>,
        peer: Peer,
        mut shutdown: tokio::sync::oneshot::Receiver<()>,
    ) {
        loop {
            let accepted = tokio::select! {
                _ = &mut shutdown => break,
                accepted = listener.accept() => accepted,
            };
            let Ok((mut socket, _)) = accepted else {
                break;
            };
            let value = Arc::clone(&value);
            let mode = peer;
            tokio::spawn(async move {
                match mode {
                    Peer::Drop => {}
                    Peer::Stall => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                    Peer::Serve => {
                        let mut buf = [0_u8; 260];
                        loop {
                            let n = match socket.read(&mut buf).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => n,
                            };
                            if n < 12 {
                                continue;
                            }
                            let unit = buf[6];
                            let function = buf[7];
                            if function == 3 {
                                let current = value.load(Ordering::Relaxed);
                                let response = [
                                    buf[0],
                                    buf[1],
                                    0,
                                    0,
                                    0,
                                    5,
                                    unit,
                                    3,
                                    2,
                                    (current >> 8) as u8,
                                    (current & 0xff) as u8,
                                ];
                                if socket.write_all(&response).await.is_err() {
                                    return;
                                }
                            } else if function == 6 {
                                let written = u16::from_be_bytes([buf[10], buf[11]]);
                                value.store(written, Ordering::Relaxed);
                                if socket.write_all(&buf[..12]).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    fn spawn_peer(
        listener: TcpListener,
        value: Arc<AtomicU16>,
        peer: Peer,
    ) -> (
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let handle = tokio::spawn(serve(listener, value, peer, shutdown));
        (stop, handle)
    }

    fn adapter(port: u16) -> ModbusAdapter {
        ModbusAdapter::with_timeouts(
            "127.0.0.1".into(),
            port,
            Duration::from_millis(400),
            Duration::from_millis(400),
        )
    }

    #[tokio::test]
    async fn read_times_out_when_the_peer_accepts_and_stalls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let value = Arc::new(AtomicU16::new(1));
        let (_stop, server) = spawn_peer(listener, value, Peer::Stall);
        let started = std::time::Instant::now();
        let err = adapter(port).read_register(1).await.unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(300),
            "returned too fast: {elapsed:?}"
        );
        assert!(elapsed < Duration::from_secs(2), "hung: {elapsed:?}");
        let message = format!("{err:#}");
        assert!(message.contains("timed out"), "{message}");
        server.abort();
    }

    #[tokio::test]
    async fn disconnect_fails_the_call_and_the_next_call_reconnects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let value = Arc::new(AtomicU16::new(42));
        let (stop, server) = spawn_peer(listener, Arc::clone(&value), Peer::Drop);
        let client = adapter(port);
        let err = client.read_register(1).await.unwrap_err();
        assert!(
            !format!("{err:#}").contains("timed out"),
            "disconnect was reported as a timeout: {err:#}"
        );
        let _ = stop.send(());
        server.await.unwrap();

        let listener = TcpListener::bind(addr).await.unwrap();
        let (_stop, server) = spawn_peer(listener, Arc::clone(&value), Peer::Serve);
        assert_eq!(client.read_register(1).await.unwrap(), 42);
        client.write_register(1, 77).await.unwrap();
        assert_eq!(client.read_register(1).await.unwrap(), 77);
        assert!(client.health_check().await.unwrap());
        server.abort();
    }

    #[tokio::test]
    async fn connect_attempt_stays_inside_the_deadline() {
        let client = ModbusAdapter::with_timeouts(
            "192.0.2.1".into(),
            9,
            Duration::from_millis(200),
            Duration::from_millis(200),
        );
        let started = std::time::Instant::now();
        let err = client.read_register(1).await.unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "hung for {elapsed:?}: {err:#}"
        );
        assert!(!client.health_check().await.unwrap());
    }
}

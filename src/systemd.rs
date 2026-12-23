//! What systemd is told, when it is systemd that runs us.

/// `READY=1` once what comes after us may start, `WATCHDOG=1` as a sign of life.
pub fn tell(what: &str) -> anyhow::Result<()> {
    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET") {
        std::os::unix::net::UnixDatagram::unbound()?.send_to(what.as_bytes(), socket)?;
    }
    Ok(())
}

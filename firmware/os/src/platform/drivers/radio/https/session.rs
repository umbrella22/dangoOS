//! One origin per voice turn. Only the most recent TLS 1.3 ticket is retained.
use alloc::{string::String, sync::Arc};
use core::{cell::Cell, fmt};
use critical_section::Mutex;
use rustls::{
    client::{
        ClientSessionStore, Resumption, Tls12ClientSessionValue, Tls12Resumption,
        Tls13ClientSessionValue,
    },
    pki_types::ServerName,
    ClientConfig, NamedGroup,
};

#[derive(Default)]
pub(crate) struct TurnTls {
    origin: Option<(String, u16, Arc<ClientConfig>)>,
}

impl TurnTls {
    pub(super) fn get(&self, host: &str, port: u16) -> Option<Arc<ClientConfig>> {
        let (stored_host, stored_port, config) = self.origin.as_ref()?;
        (host == stored_host && port == *stored_port).then(|| Arc::clone(config))
    }
    pub(super) fn remember(&mut self, host: String, port: u16, config: Arc<ClientConfig>) {
        self.origin = Some((host, port, config));
    }
}

struct Ticket {
    name: ServerName<'static>,
    value: Mutex<Cell<Option<Tls13ClientSessionValue>>>,
}
impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TLS ticket store")
    }
}
pub(super) fn resumption(name: ServerName<'static>) -> Resumption {
    Resumption::store(Arc::new(Ticket {
        name,
        value: Mutex::new(Cell::new(None)),
    }))
    .tls12_resumption(Tls12Resumption::Disabled)
}
impl ClientSessionStore for Ticket {
    fn set_kx_hint(&self, _: ServerName<'static>, _: NamedGroup) {}
    fn kx_hint(&self, _: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }
    fn set_tls12_session(&self, _: ServerName<'static>, _: Tls12ClientSessionValue) {}
    fn tls12_session(&self, _: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        None
    }
    fn remove_tls12_session(&self, _: &ServerName<'static>) {}
    fn insert_tls13_ticket(&self, name: ServerName<'static>, value: Tls13ClientSessionValue) {
        if name == self.name {
            // Drop the old allocation after leaving the critical section.
            drop(critical_section::with(|cs| {
                self.value.borrow(cs).replace(Some(value))
            }));
        }
    }
    fn take_tls13_ticket(&self, name: &ServerName<'_>) -> Option<Tls13ClientSessionValue> {
        if name != &self.name {
            return None;
        }
        critical_section::with(|cs| self.value.borrow(cs).take())
    }
}

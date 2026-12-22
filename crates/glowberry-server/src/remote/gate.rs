//! Limits on who can hold a connection. Peers that haven't logged in have
//! their own allowance, so a flood of them can't push out an operator.

use std::{
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex},
};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_LOGINS: usize = 32;
const MAX_LOGINS_PER_ADDRESS: usize = 4;
const MAX_SESSIONS: usize = 16;

pub(super) struct Gate {
    logins: Mutex<Vec<IpAddr>>,
    sessions: Arc<Semaphore>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            logins: Mutex::default(),
            sessions: Arc::new(Semaphore::new(MAX_SESSIONS)),
        }
    }
}

impl Gate {
    pub fn admit(self: &Arc<Self>, ip: IpAddr) -> Option<Login> {
        let source = source(ip);
        let mut logins = self.logins.lock().expect("login lock poisoned");
        let same = logins.iter().filter(|other| **other == source).count();
        if logins.len() >= MAX_LOGINS || same >= MAX_LOGINS_PER_ADDRESS {
            return None;
        }
        logins.push(source);
        Some(Login {
            ip: ip.to_canonical(),
            source,
            gate: self.clone(),
        })
    }
}

/// One subscriber usually holds a whole IPv6 /64.
fn source(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & (u128::MAX << 64)).into(),
        ip => ip,
    }
}

/// A place among the peers still to log in, given up when dropped.
pub(super) struct Login {
    pub ip: IpAddr,
    source: IpAddr,
    gate: Arc<Gate>,
}

/// A place among the peers that have logged in.
pub(super) type Session = OwnedSemaphorePermit;

impl Login {
    /// `None` when too many are logged in already.
    pub fn accept(&self) -> Option<Session> {
        self.gate.sessions.clone().try_acquire_owned().ok()
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let mut logins = self.gate.logins.lock().expect("login lock poisoned");
        if let Some(at) = logins.iter().position(|ip| *ip == self.source) {
            logins.swap_remove(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_of_logins_leaves_room_for_others() {
        let gate = Arc::new(Gate::default());
        let from = |ip: &str| gate.admit(ip.parse().unwrap());
        let mut held: Vec<_> = (0..4).map(|n| from(&format!("2001:db8::{n}"))).collect();
        assert!(held.iter().all(Option::is_some));
        assert!(from("2001:db8::ffff").is_none());
        held.push(from("2001:db8:0:1::"));
        held.push(from("::ffff:192.0.2.1"));
        assert!(held.iter().all(Option::is_some));

        let session = held[0].as_ref().unwrap().accept().unwrap();
        held.remove(0);
        assert!(from("2001:db8::ffff").is_some());
        drop(session);

        held.extend(
            (0..)
                .map(|n| from(&format!("10.0.0.{n}")))
                .take(32 - held.len()),
        );
        assert!(held.iter().all(Option::is_some));
        assert!(from("198.51.100.1").is_none());
    }
}

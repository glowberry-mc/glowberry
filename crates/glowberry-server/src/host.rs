//! Sources of time and randomness used by gameplay. The standalone server
//! still uses the OS directly. A local server lends its own sources to the
//! game only while processing a call, including inline generation jobs.

use std::time::SystemTime;
use uuid::Uuid;

#[cfg(not(any(test, feature = "embedded")))]
pub use getrandom::u64 as entropy;
#[cfg(not(any(test, feature = "embedded")))]
pub use std::time::Instant;

#[cfg(any(test, feature = "embedded"))]
pub use local::*;

#[cfg(all(feature = "plugins", not(any(test, feature = "embedded"))))]
pub const fn embedded() -> bool {
    false
}

pub fn system_time() -> SystemTime {
    #[cfg(any(test, feature = "embedded"))]
    if let Some(now) = local::now() {
        return SystemTime::UNIX_EPOCH + now;
    }
    #[cfg(not(target_arch = "wasm32"))]
    return SystemTime::now();
    #[cfg(target_arch = "wasm32")]
    panic!("embedded clock used outside a host call")
}

pub fn uuid() -> Uuid {
    #[cfg(any(test, feature = "embedded"))]
    if let Some(bytes) = local::random_uuid() {
        return uuid::Builder::from_random_bytes(bytes).into_uuid();
    }
    #[cfg(not(target_arch = "wasm32"))]
    return Uuid::new_v4();
    #[cfg(target_arch = "wasm32")]
    panic!("embedded UUID requested outside a host call")
}

#[cfg(any(test, feature = "embedded"))]
mod local {
    use std::{cell::RefCell, ops::Sub, rc::Rc, time::Duration};

    use crate::rng::Rng;

    thread_local! {
        static ACTIVE: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
    }

    pub struct Host {
        clock: Box<dyn Fn() -> Duration>,
        random: RefCell<Rng>,
        stopped: std::cell::Cell<bool>,
    }

    impl Host {
        pub fn new(clock: Box<dyn Fn() -> Duration>, seed: u64) -> Rc<Self> {
            Rc::new(Self {
                clock,
                stopped: false.into(),
                random: RefCell::new(Rng::seeded(seed)),
            })
        }

        pub fn stopped(&self) -> bool {
            self.stopped.get()
        }

        pub fn run<T>(self: &Rc<Self>, run: impl FnOnce() -> T) -> T {
            struct Restore(Option<Rc<Host>>);
            impl Drop for Restore {
                fn drop(&mut self) {
                    ACTIVE.set(self.0.take());
                }
            }
            let _restore = Restore(ACTIVE.replace(Some(self.clone())));
            run()
        }
    }

    pub fn stop() {
        ACTIVE.with_borrow(|active| {
            if let Some(host) = active {
                host.stopped.set(true);
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn embedded() -> bool {
        ACTIVE.with_borrow(Option::is_some)
    }

    pub(super) fn now() -> Option<Duration> {
        ACTIVE.with_borrow(Clone::clone).map(|host| (host.clock)())
    }

    pub fn entropy() -> Result<u64, &'static str> {
        ACTIVE.with_borrow(|active| match active {
            Some(host) => Ok(host.random.borrow_mut().next_u64()),
            #[cfg(not(target_arch = "wasm32"))]
            None => getrandom::u64().map_err(|_| "OS entropy unavailable"),
            #[cfg(target_arch = "wasm32")]
            None => panic!("embedded entropy requested outside a host call"),
        })
    }

    pub(super) fn random_uuid() -> Option<[u8; 16]> {
        ACTIVE.with_borrow(|active| {
            let mut rng = active.as_ref()?.random.borrow_mut();
            Some(((u128::from(rng.next_u64()) << 64) | u128::from(rng.next_u64())).to_be_bytes())
        })
    }

    #[derive(Clone, Copy)]
    pub enum Instant {
        #[cfg(not(target_arch = "wasm32"))]
        Native(std::time::Instant),
        Local(Duration),
    }

    impl Instant {
        pub fn now() -> Self {
            #[cfg(not(target_arch = "wasm32"))]
            return now().map_or_else(|| Self::Native(std::time::Instant::now()), Self::Local);
            #[cfg(target_arch = "wasm32")]
            Self::Local(now().expect("embedded clock used outside a host call"))
        }

        pub fn elapsed(self) -> Duration {
            Self::now() - self
        }
    }

    #[cfg(test)]
    impl Sub<Duration> for Instant {
        type Output = Self;
        fn sub(self, duration: Duration) -> Self {
            match self {
                #[cfg(not(target_arch = "wasm32"))]
                Self::Native(now) => Self::Native(now - duration),
                Self::Local(now) => Self::Local(now.saturating_sub(duration)),
            }
        }
    }

    impl Sub for Instant {
        type Output = Duration;

        fn sub(self, earlier: Self) -> Duration {
            match (self, earlier) {
                #[cfg(not(target_arch = "wasm32"))]
                (Self::Native(now), Self::Native(then)) => now - then,
                (Self::Local(now), Self::Local(then)) => now.saturating_sub(then),
                #[cfg(not(target_arch = "wasm32"))]
                _ => unreachable!("a server keeps one clock"),
            }
        }
    }
}

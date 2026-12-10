use crate::Error;

///
/// Vanilla charges each tag an approximation of its JVM heap footprint while
/// decoding, and caps container nesting (`Compound` and `List`) at 512.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_depth: usize,
}

impl Limits {
    pub const DEFAULT_MAX_DEPTH: usize = 512;
    pub const NETWORK_QUOTA: u64 = 2 * 1024 * 1024;
    pub const LEVEL_DATA_QUOTA: u64 = 100 * 1024 * 1024;

    pub const fn new(max_bytes: u64, max_depth: usize) -> Self {
        Self {
            max_bytes,
            max_depth,
        }
    }

    pub const fn network() -> Self {
        Self::new(Self::NETWORK_QUOTA, Self::DEFAULT_MAX_DEPTH)
    }

    pub const fn level_data() -> Self {
        Self::new(Self::LEVEL_DATA_QUOTA, Self::DEFAULT_MAX_DEPTH)
    }

    pub const fn unlimited() -> Self {
        Self::new(u64::MAX, Self::DEFAULT_MAX_DEPTH)
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::network()
    }
}

pub(crate) mod cost {
    pub const BYTE: u64 = 9;
    pub const SHORT: u64 = 10;
    pub const INT: u64 = 12;
    pub const LONG: u64 = 16;
    pub const FLOAT: u64 = 12;
    pub const DOUBLE: u64 = 16;
    pub const BYTE_ARRAY: u64 = 24;
    pub const STRING: u64 = 36;
    pub const LIST: u64 = 36;
    pub const LIST_ELEMENT: u64 = 4;
    pub const COMPOUND: u64 = 48;
    pub const COMPOUND_KEY_BASE: u64 = 28;
    pub const COMPOUND_ENTRY: u64 = 36;
    pub const INT_ARRAY: u64 = 24;
    pub const LONG_ARRAY: u64 = 24;
    pub const UTF16_UNIT: u64 = 2;
}

/// Tracks byte usage and container nesting depth while decoding NBT.
#[derive(Clone, Debug)]
pub struct Accounter {
    limits: Limits,
    used: u64,
    depth: usize,
}

impl Accounter {
    pub const fn new(limits: Limits) -> Self {
        Self {
            limits,
            used: 0,
            depth: 0,
        }
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Total accounted bytes charged so far.
    pub const fn used(&self) -> u64 {
        self.used
    }

    /// Current container nesting depth.
    pub const fn depth(&self) -> usize {
        self.depth
    }

    /// Remaining byte budget before hitting `limits.max_bytes`.
    pub(crate) const fn remaining_bytes(&self) -> u64 {
        self.limits.max_bytes.saturating_sub(self.used)
    }

    pub(crate) fn account_bytes(&mut self, bytes: u64) -> Result<(), Error> {
        let next = self.used.checked_add(bytes);
        match next {
            Some(total) if total <= self.limits.max_bytes => {
                self.used = total;
                Ok(())
            }
            _ => Err(Error::QuotaExceeded {
                used: self.used,
                requested: bytes,
                limit: self.limits.max_bytes,
            }),
        }
    }

    pub(crate) fn account_elements(
        &mut self,
        bytes_per_element: u64,
        count: usize,
    ) -> Result<(), Error> {
        let Some(total) = bytes_per_element.checked_mul(count as u64) else {
            return Err(Error::QuotaExceeded {
                used: self.used,
                requested: u64::MAX,
                limit: self.limits.max_bytes,
            });
        };
        self.account_bytes(total)
    }

    pub(crate) fn push_depth(&mut self) -> Result<(), Error> {
        if self.depth >= self.limits.max_depth {
            return Err(Error::MaxDepthExceeded(self.limits.max_depth));
        }
        self.depth += 1;
        Ok(())
    }

    pub(crate) fn pop_depth(&mut self) {
        debug_assert!(self.depth > 0);
        self.depth -= 1;
    }

    pub(crate) fn set_depth(&mut self, depth: usize) {
        self.depth = depth;
    }
}

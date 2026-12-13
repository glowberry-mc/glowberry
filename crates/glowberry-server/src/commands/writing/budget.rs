//! One allowance per book or sign, including filtered text. The depth limit
//! alone cannot bound a separator copied into every gap in a list of names.

use glowberry_nbt::{Tag, mutf8};

use super::{Failure::Limit, Resolved};

pub(super) struct Budget {
    bytes: usize,
    lookups: usize,
}

impl Budget {
    pub fn new() -> Self {
        Self {
            bytes: 1024 * 1024,
            lookups: 128,
        }
    }

    /// Count selector searches and each source serialised for an NBT lookup,
    /// even if the path is missing or the result is plain text.
    pub fn lookup(&mut self) -> Resolved<()> {
        self.lookups = self.lookups.checked_sub(1).ok_or(Limit)?;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.bytes = 0;
    }

    pub fn spend(&mut self, bytes: usize) -> Resolved<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Limit)?;
        Ok(())
    }

    fn string(&mut self, value: &str) -> Resolved<()> {
        self.spend(value.len())?;
        if value.len() > u16::MAX as usize / 2 && mutf8::encoded_len(value) > u16::MAX as usize {
            return Err(Limit);
        }
        Ok(())
    }

    /// Charge the whole subtree before copying it. A fixed cost per tag
    /// covers its slot and container overhead even for empty strings.
    pub fn charge(&mut self, value: &Tag) -> Resolved<()> {
        self.visit(value, 0)
    }

    fn visit(&mut self, value: &Tag, depth: usize) -> Resolved<()> {
        // A resolved component level can add both a compound and an extra list.
        if depth > 128 {
            return Err(Limit);
        }
        self.spend(96)?;
        match value {
            Tag::String(s) => self.string(s)?,
            Tag::List(parts) => {
                for part in parts {
                    self.visit(part, depth + 1)?;
                }
            }
            Tag::Compound(fields) => {
                for (key, child) in fields.iter() {
                    self.string(key)?;
                    self.visit(child, depth + 1)?;
                }
            }
            Tag::ByteArray(a) => self.spend(size_of_val(a.as_ref()))?,
            Tag::IntArray(a) => self.spend(size_of_val(a.as_ref()))?,
            Tag::LongArray(a) => self.spend(size_of_val(a.as_ref()))?,
            _ => {}
        }
        Ok(())
    }

    pub fn copy(&mut self, value: &Tag) -> Resolved<Tag> {
        self.charge(value)?;
        Ok(value.clone())
    }
}

use std::{fmt, marker::PhantomData, str::FromStr};

use crate::{BlockId, BlockState};

include!(concat!(env!("OUT_DIR"), "/properties.rs"));

/// The typed key for a block state property.
#[derive(Clone, Copy, Debug)]
pub struct Property<T> {
    id: u8,
    value: PhantomData<fn() -> T>,
}

impl<T> Property<T> {
    const fn new(id: u8) -> Self {
        Self {
            id,
            value: PhantomData,
        }
    }
}

/// Values supported by the generated property keys.
pub trait PropertyValue: Copy {
    #[doc(hidden)]
    fn from_code(code: u8) -> Self;
    #[doc(hidden)]
    fn code(self) -> u8;
}

impl PropertyValue for bool {
    fn from_code(code: u8) -> Self {
        code != 0
    }

    fn code(self) -> u8 {
        u8::from(self)
    }
}

impl PropertyValue for u8 {
    fn from_code(code: u8) -> Self {
        code
    }

    fn code(self) -> u8 {
        self
    }
}

/// A digit in the mixed-radix state offset, with its block-specific value order.
#[derive(Debug)]
struct StateProperty {
    stride: u16,
    start: u16,
    len: u8,
    key: u8,
}

impl StateProperty {
    fn codes(&self) -> &'static [u8] {
        let start = usize::from(self.start);
        &VALUE_CODES[start..start + usize::from(self.len)]
    }

    fn digit(&self, offset: u16) -> usize {
        usize::from(offset / self.stride % u16::from(self.len))
    }

    fn change(&self, state: BlockState, offset: u16, code: u8) -> Option<BlockState> {
        let digit = self.codes().iter().position(|&allowed| allowed == code)? as u16;
        let unchanged = state.0 - self.digit(offset) as u16 * self.stride;
        Some(BlockState(unchanged + digit * self.stride))
    }

    fn name(&self) -> &'static str {
        PROPERTY_NAMES[usize::from(self.key)]
    }

    fn values(&self) -> &'static [&'static str] {
        PROPERTY_VALUES[usize::from(self.key)]
    }
}

impl BlockId {
    /// The highest allowed value of a numeric property on this block.
    pub fn max_value(self, property: Property<u8>) -> Option<u8> {
        self.properties()
            .iter()
            .find(|entry| entry.key == property.id)?
            .codes()
            .iter()
            .copied()
            .max()
    }

    /// Every property the block has, with the values it takes there.
    pub fn property_values(
        self,
    ) -> impl Iterator<Item = (&'static str, impl Iterator<Item = &'static str>)> {
        self.properties().iter().map(|entry| {
            let values = entry.codes().iter();
            (
                entry.name(),
                values.map(|&code| entry.values()[usize::from(code)]),
            )
        })
    }

    fn properties(self) -> &'static [StateProperty] {
        let index = usize::from(self.0);
        &STATE_PROPERTIES
            [usize::from(PROPERTY_OFFSETS[index])..usize::from(PROPERTY_OFFSETS[index + 1])]
    }
}

impl BlockState {
    /// Reads a property, returning `None` if the block lacks the typed key.
    pub fn get<T: PropertyValue>(self, property: Property<T>) -> Option<T> {
        let block = self.block();
        let entry = block
            .properties()
            .iter()
            .find(|entry| entry.key == property.id)?;
        let offset = self.0 - block.info().first_state;
        Some(T::from_code(entry.codes()[entry.digit(offset)]))
    }

    /// Changes one property, returning `None` if the block lacks the key or value.
    pub fn with<T: PropertyValue>(self, property: Property<T>, value: T) -> Option<Self> {
        let block = self.block();
        let entry = block
            .properties()
            .iter()
            .find(|entry| entry.key == property.id)?;
        entry.change(self, self.0 - block.info().first_state, value.code())
    }

    pub fn get_str(self, name: &str) -> Option<&'static str> {
        let block = self.block();
        let entry = block
            .properties()
            .iter()
            .find(|entry| entry.name() == name)?;
        let code = entry.codes()[entry.digit(self.0 - block.info().first_state)];
        Some(entry.values()[usize::from(code)])
    }

    /// Every property as name and value, in the block's declared order.
    pub fn properties(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let block = self.block();
        let offset = self.0 - block.info().first_state;
        block.properties().iter().map(move |entry| {
            let code = entry.codes()[entry.digit(offset)];
            (entry.name(), entry.values()[usize::from(code)])
        })
    }

    pub fn with_str(self, name: &str, value: &str) -> Option<Self> {
        let block = self.block();
        let entry = block
            .properties()
            .iter()
            .find(|entry| entry.name() == name)?;
        let code = entry.values().iter().position(|&name| name == value)? as u8;
        entry.change(self, self.0 - block.info().first_state, code)
    }
}

/// An invalid `name[prop=value,...]` block state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseBlockStateError {
    UnknownBlock,
    InvalidSyntax,
    UnknownProperty,
    DuplicateProperty,
    InvalidValue,
}

impl fmt::Display for ParseBlockStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownBlock => "unknown block",
            Self::InvalidSyntax => "invalid block state syntax",
            Self::UnknownProperty => "unknown block state property",
            Self::DuplicateProperty => "duplicate block state property",
            Self::InvalidValue => "invalid block state property value",
        })
    }
}

impl std::error::Error for ParseBlockStateError {}

/// A complete state in the same syntax accepted by setblock.
impl fmt::Display for BlockState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.block().name())?;
        let mut properties = self.properties();
        if let Some((key, value)) = properties.next() {
            write!(f, "[{key}={value}")?;
            for (key, value) in properties {
                write!(f, ",{key}={value}")?;
            }
            f.write_str("]")?;
        }
        Ok(())
    }
}

impl FromStr for BlockState {
    type Err = ParseBlockStateError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        use ParseBlockStateError::*;

        let input = input.trim();
        let (name, values) = match input.split_once('[') {
            Some((name, values)) => (name.trim(), values.strip_suffix(']').ok_or(InvalidSyntax)?),
            None => (input, ""),
        };
        let block = BlockId::from_name(name).ok_or(UnknownBlock)?;
        let mut state = block.default_state();
        if values.trim().is_empty() {
            return Ok(state);
        }

        let mut seen = 0u32;
        for pair in values.split(',') {
            let (key, value) = pair.split_once('=').ok_or(InvalidSyntax)?;
            let (index, entry) = block
                .properties()
                .iter()
                .enumerate()
                .find(|(_, entry)| entry.name() == key.trim())
                .ok_or(UnknownProperty)?;
            let bit = 1 << index;
            if seen & bit != 0 {
                return Err(DuplicateProperty);
            }
            seen |= bit;
            let code = entry
                .values()
                .iter()
                .position(|&name| name == value.trim())
                .ok_or(InvalidValue)?;
            state = entry
                .change(state, state.0 - block.info().first_state, code as u8)
                .ok_or(InvalidValue)?;
        }
        Ok(state)
    }
}

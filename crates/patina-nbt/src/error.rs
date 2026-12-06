use crate::TagKind;

/// Errors produced when reading or writing NBT data.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unexpected end of NBT input")]
    UnexpectedEof,
    #[error("unknown NBT tag type id: {0}")]
    UnknownTagType(u8),
    #[error("unexpected TAG_End at root")]
    UnexpectedEndTag,
    #[error("root tag must be a compound, got {0:?}")]
    RootNotCompound(TagKind),
    #[error("list of length {0} has TAG_End element type")]
    MissingListElementType(i32),
    #[error("negative collection length: {0}")]
    NegativeLength(i32),
    #[error("invalid modified UTF-8 string")]
    InvalidMutf8,
    #[error("string encodes to {0} bytes, exceeding the 65535 byte NBT limit")]
    StringTooLong(usize),
    #[error("collection length {0} exceeds i32::MAX")]
    LengthTooLong(usize),
    #[error("NBT nesting depth exceeded the limit of {0}")]
    MaxDepthExceeded(usize),
    #[error("NBT byte quota of {limit} exceeded (used {used}, requested {requested})")]
    QuotaExceeded {
        used: u64,
        requested: u64,
        limit: u64,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

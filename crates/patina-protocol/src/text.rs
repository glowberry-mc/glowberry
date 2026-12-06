//! Text components, the rich text used for chat, names and messages. On the
//! wire they are NBT.

use std::borrow::Cow;

use crate::nbt::{Compound, Tag};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: Cow<'static, str>,
    /// A named colour such as `"yellow"`, or `"#rrggbb"`.
    pub color: Option<Cow<'static, str>>,
    pub extra: Vec<Text>,
}

impl Text {
    pub fn plain(text: impl Into<Cow<'static, str>>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn color(mut self, color: impl Into<Cow<'static, str>>) -> Self {
        self.color = Some(color.into());
        self
    }

    pub fn append(mut self, child: Text) -> Self {
        self.extra.push(child);
        self
    }

    pub fn to_nbt(&self) -> Tag {
        // A bare string is a valid component and saves bytes.
        if self.color.is_none() && self.extra.is_empty() {
            return Tag::string(self.text.as_ref());
        }
        let mut fields = Compound::new();
        fields.insert("text", self.text.as_ref());
        if let Some(color) = &self.color {
            fields.insert("color", color.as_ref());
        }
        if !self.extra.is_empty() {
            // Children must all be the same tag kind, so always use compounds.
            let extra: Vec<Tag> = self.extra.iter().map(Text::to_compound).collect();
            fields.insert("extra", extra);
        }
        Tag::compound(fields)
    }

    fn to_compound(&self) -> Tag {
        match self.to_nbt() {
            Tag::String(text) => Tag::compound(Compound::new().with("text", text)),
            compound => compound,
        }
    }
}

impl From<&'static str> for Text {
    fn from(text: &'static str) -> Self {
        Self::plain(text)
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::plain(text)
    }
}

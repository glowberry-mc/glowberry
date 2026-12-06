//! Text components, the rich text used for chat, names and messages. On the
//! wire they are NBT.

use std::borrow::Cow;

use uuid::Uuid;

use crate::nbt::{Compound, Tag};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: Cow<'static, str>,
    translation: Option<(&'static str, Vec<TranslationArg>)>,
    /// A named colour such as `"yellow"`, or `"#rrggbb"`.
    pub color: Option<Cow<'static, str>>,
    pub extra: Vec<Text>,
    italic: bool,
    underlined: bool,
    insertion: Option<String>,
    suggest_command: Option<String>,
    hover_entity: Option<Box<HoverEntity>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationArg {
    Text(Text),
    String(Cow<'static, str>),
    Number(i32),
}

impl From<Text> for TranslationArg {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl From<String> for TranslationArg {
    fn from(text: String) -> Self {
        Self::String(text.into())
    }
}

impl From<i32> for TranslationArg {
    fn from(number: i32) -> Self {
        Self::Number(number)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct HoverEntity {
    kind: &'static str,
    uuid: Uuid,
    name: Text,
}

impl Text {
    pub fn plain(text: impl Into<Cow<'static, str>>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn translate(key: &'static str, args: impl Into<Vec<TranslationArg>>) -> Self {
        Self {
            translation: Some((key, args.into())),
            ..Self::default()
        }
    }

    pub fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub fn underlined(mut self) -> Self {
        self.underlined = true;
        self
    }

    pub fn insertion(mut self, insertion: String) -> Self {
        self.insertion = Some(insertion);
        self
    }

    pub fn suggest_command(mut self, command: String) -> Self {
        self.suggest_command = Some(command);
        self
    }

    pub fn hover_entity(mut self, kind: &'static str, uuid: Uuid, name: Text) -> Self {
        self.hover_entity = Some(Box::new(HoverEntity { kind, uuid, name }));
        self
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
        let mut fields = Compound::new();
        if let Some((key, args)) = &self.translation {
            fields.insert("translate", *key);
            if !args.is_empty() {
                let with: Vec<Tag> = args
                    .iter()
                    .map(|arg| match arg {
                        TranslationArg::Text(text) => text.to_nbt(),
                        TranslationArg::String(text) => Tag::string(text.as_ref()),
                        TranslationArg::Number(number) => Tag::Int(*number),
                    })
                    .collect();
                fields.insert("with", with);
            }
        }
        if !self.extra.is_empty() {
            let extra: Vec<Tag> = self
                .extra
                .iter()
                .map(|text| match text.to_nbt() {
                    Tag::String(text) => Tag::compound(Compound::new().with("text", text)),
                    compound => compound,
                })
                .collect();
            fields.insert("extra", extra);
        }
        if let Some(color) = &self.color {
            fields.insert("color", color.as_ref());
        }
        if self.italic {
            fields.insert("italic", Tag::Byte(1));
        }
        if self.underlined {
            fields.insert("underlined", Tag::Byte(1));
        }
        if let Some(insertion) = &self.insertion {
            fields.insert("insertion", insertion.as_str());
        }
        if let Some(command) = &self.suggest_command {
            fields.insert(
                "click_event",
                Compound::new()
                    .with("action", "suggest_command")
                    .with("command", command.as_str()),
            );
        }
        if let Some(entity) = &self.hover_entity {
            let uuid = entity.uuid.as_u128();
            let words: Vec<_> = [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32).into();
            fields.insert(
                "hover_event",
                Compound::new()
                    .with("action", "show_entity")
                    .with("id", entity.kind)
                    .with("uuid", Tag::IntArray(words.into_boxed_slice()))
                    .with("name", entity.name.to_nbt()),
            );
        }
        if fields.is_empty() {
            // A bare string is a valid component and saves bytes.
            return Tag::string(self.text.as_ref());
        }
        if self.translation.is_none() {
            fields.insert("text", self.text.as_ref());
        }
        Tag::compound(fields)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::{Limits, read_network};

    fn assert_vanilla(text: Text, fixture: &str) {
        let captured: Vec<_> = fixture
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let mut encoded = Vec::new();
        text.to_nbt().write_network(&mut encoded);
        // NBT compounds allow any field order. Vanilla uses a hash map.
        assert_eq!(
            read_network(encoded.as_slice(), Limits::network()).unwrap(),
            read_network(captured.as_slice(), Limits::network()).unwrap(),
        );
    }

    #[test]
    fn translated_join_with_interactive_name_matches_vanilla() {
        let name = Text::plain("Alice")
            .insertion("Alice".into())
            .suggest_command("/tell Alice ".into())
            .hover_entity(
                "minecraft:player",
                Uuid::from_u128(0x01234567_89ab_cdef_fedc_ba9876543210),
                Text::plain("Alice"),
            );
        assert_vanilla(
            Text::translate("multiplayer.player.joined", [name.into()]).color("yellow"),
            concat!(
                "0a090004776974680a000000010a000b636c69636b5f6576656e74080006616374696f6e000f",
                "737567676573745f636f6d6d616e64080007636f6d6d616e64000c2f74656c6c20416c6963652000",
                "080009696e73657274696f6e0005416c696365080004746578740005416c696365",
                "0a000b686f7665725f6576656e740800046e616d650005416c696365080006616374696f6e000b",
                "73686f775f656e74697479080002696400106d696e6563726166743a706c61796572",
                "0b000475756964000000040123456789abcdeffedcba98765432100000",
                "080005636f6c6f72000679656c6c6f770800097472616e736c61746500196d756c7469706c617965722e706c617965722e6a6f696e656400",
            ),
        );
    }

    #[test]
    fn mixed_translation_arguments_match_vanilla() {
        assert_vanilla(
            Text::translate(
                "commands.list.players",
                [1.into(), 20.into(), Text::plain("Alice").into()],
            ),
            concat!(
                "0a090004776974680a00000003030000000000010003000000000014000800000005416c69636500",
                "0800097472616e736c6174650015636f6d6d616e64732e6c6973742e706c617965727300",
            ),
        );
    }
}

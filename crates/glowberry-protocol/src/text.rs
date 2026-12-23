//! Text components, the rich text used for chat, names and messages. On the
//! wire they are NBT.

use std::borrow::Cow;

use uuid::Uuid;

use crate::nbt::{Compound, Tag};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: Cow<'static, str>,
    translation: Option<(Cow<'static, str>, Vec<TranslationArg>)>,
    /// A named colour such as `"yellow"`, or `"#rrggbb"`.
    pub color: Option<Cow<'static, str>>,
    pub extra: Vec<Text>,
    italic: bool,
    underlined: bool,
    insertion: Option<String>,
    click_event: Option<ClickEvent>,
    hover_event: Option<Box<HoverEvent>>,
    raw: Option<Box<Tag>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationArg {
    Text(Text),
    String(Cow<'static, str>),
    Number(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl From<Text> for TranslationArg {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl From<&'static str> for TranslationArg {
    fn from(text: &'static str) -> Self {
        Self::String(Cow::Borrowed(text))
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

impl From<i64> for TranslationArg {
    fn from(number: i64) -> Self {
        Self::Long(number)
    }
}

impl From<f32> for TranslationArg {
    fn from(number: f32) -> Self {
        Self::Float(number)
    }
}

impl From<f64> for TranslationArg {
    fn from(number: f64) -> Self {
        Self::Double(number)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ClickEvent {
    SuggestCommand(String),
    CopyToClipboard(String),
}

#[derive(Clone, Debug, PartialEq)]
enum HoverEvent {
    Entity {
        kind: &'static str,
        uuid: Uuid,
        name: Text,
    },
    Text(Text),
    /// A saved stack.
    Item(Compound),
}

/// Named colours stay as written. Hexadecimal input may have leading
/// zeroes, but vanilla saves the RGB value as six upper-case digits.
pub fn parse_color(color: &str) -> Option<Cow<'_, str>> {
    if let Some(hex) = color.strip_prefix('#') {
        let rgb = u32::from_str_radix(hex, 16).ok()?;
        return (rgb <= 0xff_ffff).then(|| Cow::Owned(format!("#{rgb:06X}")));
    }
    matches!(
        color,
        "black"
            | "dark_blue"
            | "dark_green"
            | "dark_aqua"
            | "dark_red"
            | "dark_purple"
            | "gold"
            | "gray"
            | "dark_gray"
            | "blue"
            | "green"
            | "aqua"
            | "red"
            | "light_purple"
            | "yellow"
            | "white"
    )
    .then_some(Cow::Borrowed(color))
}

impl Text {
    pub fn plain(text: impl Into<Cow<'static, str>>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Wraps a pre-built NBT text component (for `/tellraw` and `/title`).
    pub fn from_nbt(tag: Tag) -> Self {
        Self {
            raw: Some(Box::new(tag)),
            ..Self::default()
        }
    }

    pub fn translate(
        key: impl Into<Cow<'static, str>>,
        args: impl Into<Vec<TranslationArg>>,
    ) -> Self {
        Self {
            translation: Some((key.into(), args.into())),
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
        self.click_event = Some(ClickEvent::SuggestCommand(command));
        self
    }

    pub fn copy_to_clipboard(mut self, value: String) -> Self {
        self.click_event = Some(ClickEvent::CopyToClipboard(value));
        self
    }

    pub fn hover_entity(mut self, kind: &'static str, uuid: Uuid, name: Text) -> Self {
        self.hover_event = Some(Box::new(HoverEvent::Entity { kind, uuid, name }));
        self
    }

    pub fn hover_item(mut self, saved: Compound) -> Self {
        self.hover_event = Some(Box::new(HoverEvent::Item(saved)));
        self
    }

    pub fn hover_text(mut self, text: Text) -> Self {
        self.hover_event = Some(Box::new(HoverEvent::Text(text)));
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
            fields.insert("translate", key.as_ref());
            if !args.is_empty() {
                let with: Vec<Tag> = args
                    .iter()
                    .map(|arg| match arg {
                        TranslationArg::Text(text) => text.to_nbt(),
                        TranslationArg::String(text) => Tag::string(text.as_ref()),
                        TranslationArg::Number(number) => Tag::Int(*number),
                        TranslationArg::Long(number) => Tag::Long(*number),
                        TranslationArg::Float(number) => Tag::Float(*number),
                        TranslationArg::Double(number) => Tag::Double(*number),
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
        if let Some(click) = &self.click_event {
            let compound = match click {
                ClickEvent::SuggestCommand(command) => Compound::new()
                    .with("action", "suggest_command")
                    .with("command", command.as_str()),
                ClickEvent::CopyToClipboard(value) => Compound::new()
                    .with("action", "copy_to_clipboard")
                    .with("value", value.as_str()),
            };
            fields.insert("click_event", compound);
        }
        if let Some(hover) = &self.hover_event {
            let compound = match hover.as_ref() {
                HoverEvent::Entity { kind, uuid, name } => {
                    let uuid = uuid.as_u128();
                    let words: Vec<_> = [96, 64, 32, 0].map(|shift| (uuid >> shift) as i32).into();
                    Compound::new()
                        .with("action", "show_entity")
                        .with("id", *kind)
                        .with("uuid", Tag::IntArray(words.into_boxed_slice()))
                        .with("name", name.to_nbt())
                }
                HoverEvent::Text(text) => Compound::new()
                    .with("action", "show_text")
                    .with("value", text.to_nbt()),
                HoverEvent::Item(saved) => {
                    let mut shown = saved.clone();
                    if shown.int("count") == Some(1) {
                        shown.remove("count");
                    }
                    shown.with("action", "show_item")
                }
            };
            fields.insert("hover_event", compound);
        }
        // A saved entity name can carry its own formatting. Apply command
        // hover and insertion metadata without replacing the component.
        if let Some(raw) = self.raw.as_deref() {
            if fields.is_empty() {
                return raw.clone();
            }
            return match raw {
                Tag::String(text) => Tag::compound(fields.with("text", text.as_ref())),
                Tag::Compound(component) => {
                    let mut component = component.as_ref().clone();
                    for (key, value) in fields {
                        component.insert(key, value);
                    }
                    Tag::compound(component)
                }
                Tag::List(_) => Tag::compound(fields.with("text", "").with("extra", raw.clone())),
                _ => raw.clone(),
            };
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

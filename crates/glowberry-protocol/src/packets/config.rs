use bytes::{BufMut, BytesMut};
use glowberry_data::{
    SyncedRegistry, TagKey,
    packets::configuration::{clientbound, serverbound},
};
use glowberry_nbt::Tag;
use uuid::Uuid;

use crate::{
    Clientbound, DecodeError, Reader, WriteExt,
    packets::{
        commands::DeclareCommands,
        common::{PackAnswer, read_click, read_cookie, read_mod_list},
        split_id,
    },
};

/// A data pack both sides may already have. When the client knows the pack,
/// registry entries can be sent by name only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownPack {
    pub namespace: String,
    pub id: String,
    pub version: String,
}

impl KnownPack {
    /// Vanilla's built-in data pack for the version we target.
    pub fn vanilla_core() -> Self {
        Self {
            namespace: "minecraft".into(),
            id: "core".into(),
            version: glowberry_data::VERSION_NAME.into(),
        }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            namespace: r.string(32767)?.to_owned(),
            id: r.string(32767)?.to_owned(),
            version: r.string(32767)?.to_owned(),
        })
    }
}

#[derive(Debug)]
pub enum Serverbound<'a> {
    /// The settings, and the language the client is set to.
    ClientInformation(ClientInformation, &'a str),
    SelectKnownPacks(Vec<KnownPack>),
    AcceptCodeOfConduct,
    ResourcePack(PackAnswer),
    CookieResponse(super::common::Cookie),
    FinishConfiguration,
    KeepAlive(i64),
    ModList,
    Other(i32),
}

impl<'a> Serverbound<'a> {
    pub fn decode(body: &'a [u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        let packet = match id {
            serverbound::CLIENT_INFORMATION => {
                let (client, language) = ClientInformation::read_with_language(&mut r)?;
                Self::ClientInformation(client, language)
            }
            serverbound::SELECT_KNOWN_PACKS => {
                let count = r.varint()?;
                if !(0..=64).contains(&count) {
                    return Err(DecodeError::Invalid("too many known packs"));
                }
                let mut packs = Vec::new();
                for _ in 0..count {
                    packs.push(KnownPack::read(&mut r)?);
                }
                Self::SelectKnownPacks(packs)
            }
            serverbound::FINISH_CONFIGURATION => Self::FinishConfiguration,
            serverbound::KEEP_ALIVE => Self::KeepAlive(r.i64()?),
            serverbound::CUSTOM_PAYLOAD => {
                if read_mod_list(&mut r)? {
                    Self::ModList
                } else {
                    Self::Other(id)
                }
            }
            serverbound::ACCEPT_CODE_OF_CONDUCT => Self::AcceptCodeOfConduct,
            serverbound::RESOURCE_PACK => Self::ResourcePack(PackAnswer::read(&mut r)?),
            serverbound::COOKIE_RESPONSE => Self::CookieResponse(read_cookie(&mut r)?),
            serverbound::CUSTOM_CLICK_ACTION => {
                read_click(&mut r)?;
                Self::Other(id)
            }
            serverbound::PONG => return Ok(Self::Other(id)),
            _ => return Err(DecodeError::Invalid("unknown configuration packet")),
        };
        r.finish()?;
        Ok(packet)
    }
}

/// Client settings. Only the fields the server uses so far are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Full,
    Commands,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientInformation {
    pub visibility: Visibility,
    pub view_distance: u8,
    /// Which skin layers to show, one bit per part: cape, jacket, left and
    /// right sleeve, left and right trouser leg, hat.
    pub model_customisation: u8,
    pub main_hand: MainHand,
    pub text_filtering: bool,
    /// Whether server lists may name the player.
    pub listed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainHand {
    Left = 0,
    Right = 1,
}

impl Default for ClientInformation {
    /// What vanilla assumes until the client says otherwise: no skin layers.
    fn default() -> Self {
        Self {
            visibility: Visibility::Full,
            view_distance: 2,
            model_customisation: 0,
            main_hand: MainHand::Right,
            text_filtering: false,
            listed: false,
        }
    }
}

impl ClientInformation {
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self::read_with_language(r)?.0)
    }

    fn read_with_language<'a>(r: &mut Reader<'a>) -> Result<(Self, &'a str), DecodeError> {
        let language = r.string(16)?;
        let view_distance = (r.u8()? as i8).max(0) as u8;
        let visibility = match r.varint()? {
            1 => Visibility::Commands,
            2 => Visibility::Hidden,
            _ => Visibility::Full,
        };
        let _colours = r.bool()?;
        let model_customisation = r.u8()?;
        let main_hand = match r.varint()? {
            0 => MainHand::Left,
            _ => MainHand::Right,
        };
        let text_filtering = r.bool()?;
        let listed = r.bool()?;
        let _particles = r.varint()?;
        let client = Self {
            visibility,
            view_distance,
            model_customisation,
            main_hand,
            text_filtering,
            listed,
        };
        Ok((client, language))
    }
}

pub struct SelectKnownPacks<'a>(pub &'a [KnownPack]);

impl Clientbound for SelectKnownPacks<'_> {
    const ID: i32 = clientbound::SELECT_KNOWN_PACKS;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        for pack in self.0 {
            out.put_string(&pack.namespace);
            out.put_string(&pack.id);
            out.put_string(&pack.version);
        }
    }
}

/// Sends a registry. Clients that share vanilla's data pack only need entry
/// names, but for the entries packs brought; others get each entry's contents
/// as well.
pub struct RegistryData {
    pub registry: &'static SyncedRegistry,
    pub with_contents: bool,
}

impl Clientbound for RegistryData {
    const ID: i32 = clientbound::REGISTRY_DATA;
    fn write(&self, out: &mut BytesMut) {
        let registry = self.registry;
        let nbt = (self.with_contents || !registry.is_all_vanilla())
            .then(|| registry.nbt_section());
        out.put_string(registry.name);
        out.put_varint(registry.entries.len() as i32);
        for (index, entry) in registry.entries.iter().enumerate() {
            out.put_string(entry);
            let contents = self.with_contents || !registry.is_vanilla(index);
            out.put_bool(contents);
            if contents {
                out.extend_from_slice(nbt.as_ref().expect("opened above").entry(index));
            }
        }
    }
}

/// Every tag of every registry the client knows, each with its members in
/// vanilla's order: the client picks from some tags by index.
pub struct UpdateTags;

impl Clientbound for UpdateTags {
    const ID: i32 = clientbound::UPDATE_TAGS;
    fn write(&self, out: &mut BytesMut) {
        let registries = TagKey::registries();
        out.put_varint(registries.clone().count() as i32);
        for (registry, tags) in registries {
            out.put_string(registry);
            out.put_varint(tags.clone().count() as i32);
            for (name, ids) in tags {
                out.put_string(name);
                out.put_varint(ids.len() as i32);
                for &id in ids {
                    out.put_varint(i32::from(id));
                }
            }
        }
    }
}

/// The `minecraft:brand` plugin message, shown in the client's debug screen.
pub struct Brand<'a>(pub &'a str);

impl Clientbound for Brand<'_> {
    const ID: i32 = clientbound::CUSTOM_PAYLOAD;
    fn write(&self, out: &mut BytesMut) {
        out.put_string("minecraft:brand");
        out.put_string(self.0);
    }
}

pub struct ResetChat;
impl Clientbound for ResetChat {
    const ID: i32 = clientbound::RESET_CHAT;
    fn write(&self, _: &mut BytesMut) {}
}

pub struct FinishConfiguration;

impl Clientbound for FinishConfiguration {
    const ID: i32 = clientbound::FINISH_CONFIGURATION;
    fn write(&self, _: &mut BytesMut) {}
}

pub struct Disconnect<'a>(pub &'a crate::Text);

impl Clientbound for Disconnect<'_> {
    const ID: i32 = clientbound::DISCONNECT;
    fn write(&self, out: &mut BytesMut) {
        self.0.to_nbt().write_network(out);
    }
}

pub struct KeepAlive(pub i64);

impl Clientbound for KeepAlive {
    const ID: i32 = clientbound::KEEP_ALIVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0);
    }
}

/// The link the client offers on its bug report button and after a disconnect.
pub struct BugReportLink<'a>(pub &'a str);

impl Clientbound for BugReportLink<'_> {
    const ID: i32 = clientbound::SERVER_LINKS;
    fn write(&self, out: &mut BytesMut) {
        // One link, of a kind the client knows: the first is for bug reports.
        out.put_varint(1);
        out.put_bool(true);
        out.put_varint(0);
        out.put_string(self.0);
    }
}

pub struct CodeOfConduct<'a>(pub &'a str);

impl Clientbound for CodeOfConduct<'_> {
    const ID: i32 = clientbound::CODE_OF_CONDUCT;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.0);
    }
}

/// Offers a resource pack. The client answers with a [`PackAnswer`].
pub struct ResourcePackPush<'a> {
    pub id: Uuid,
    pub url: &'a str,
    /// Up to [`MAX_PACK_HASH`] characters. Empty when the operator gave none.
    pub hash: &'a str,
    pub required: bool,
    pub prompt: Option<&'a Tag>,
}

pub const MAX_PACK_HASH: usize = 40;

impl Clientbound for ResourcePackPush<'_> {
    const ID: i32 = clientbound::RESOURCE_PACK_PUSH;
    fn write(&self, out: &mut BytesMut) {
        out.put_uuid(self.id);
        out.put_string(self.url);
        out.put_string(self.hash);
        out.put_bool(self.required);
        out.put_bool(self.prompt.is_some());
        if let Some(prompt) = self.prompt {
            prompt.write_network(out);
        }
    }
}

/// Feature flags the world enables, such as `minecraft:vanilla`. Content
/// behind a flag the client wasn't told about is hidden.
pub struct UpdateEnabledFeatures<'a>(pub &'a [&'a str]);

impl Clientbound for UpdateEnabledFeatures<'_> {
    const ID: i32 = clientbound::UPDATE_ENABLED_FEATURES;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        self.0.iter().for_each(|flag| out.put_string(flag));
    }
}

/// Configuration and play send the same command graph under different packet IDs.
pub struct Commands<'a>(pub DeclareCommands<'a>);

impl Clientbound for Commands<'_> {
    const ID: i32 = clientbound::COMMANDS;

    fn write(&self, out: &mut BytesMut) {
        self.0.write(out);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bytes::BytesMut;

    use super::*;
    use crate::Reader;

    /// Registry to tag to members, in the order the packet lists the members.
    type Tags = BTreeMap<String, BTreeMap<String, Vec<i32>>>;

    fn read_tags(body: &[u8]) -> Tags {
        let mut reader = Reader::new(body);
        let mut count = || reader.varint().unwrap();
        let mut registries = Tags::new();
        for _ in 0..count() {
            let registry = reader.string(32767).unwrap().to_owned();
            let tags = registries.entry(registry).or_default();
            for _ in 0..reader.varint().unwrap() {
                let name = reader.string(32767).unwrap().to_owned();
                let members = (0..reader.varint().unwrap())
                    .map(|_| reader.varint().unwrap())
                    .collect();
                tags.insert(name, members);
            }
        }
        assert_eq!(reader.remaining(), 0, "bytes left after the last registry");
        registries
    }

    /// The whole packet against the one a vanilla server sends, recorded by
    /// `tools/datapack-probe`. Vanilla writes its registries and tags in hash
    /// map order, which means nothing, so both are read into sorted maps. A
    /// tag's members stay in the order sent.
    #[test]
    fn update_tags_match_vanilla() {
        let Some(dir) = std::env::var_os("GLOWBERRY_DATAPACK_PROBE") else {
            return;
        };
        let path = std::path::Path::new(&dir).join("update_tags.bin");
        let vanilla = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut ours = BytesMut::new();
        UpdateTags.write(&mut ours);

        let (vanilla_tags, our_tags) = (read_tags(&vanilla), read_tags(&ours));
        assert_eq!(
            our_tags.keys().collect::<Vec<_>>(),
            vanilla_tags.keys().collect::<Vec<_>>(),
            "registries with tags"
        );
        for (registry, tags) in &vanilla_tags {
            let ours = &our_tags[registry];
            assert_eq!(
                ours.keys().collect::<Vec<_>>(),
                tags.keys().collect::<Vec<_>>(),
                "tags of {registry}"
            );
            for (name, members) in tags {
                assert_eq!(&ours[name], members, "{registry} #{name}");
            }
        }
        // Vanilla's content written in our order is our packet byte for byte,
        // and no longer or shorter than vanilla's own.
        let mut sorted = BytesMut::new();
        sorted.put_varint(vanilla_tags.len() as i32);
        for (registry, tags) in &vanilla_tags {
            sorted.put_string(registry);
            sorted.put_varint(tags.len() as i32);
            for (name, members) in tags {
                sorted.put_string(name);
                sorted.put_varint(members.len() as i32);
                members.iter().for_each(|&id| sorted.put_varint(id));
            }
        }
        assert!(ours == sorted, "the packets differ in their bytes");
        assert_eq!(ours.len(), vanilla.len());
    }
}

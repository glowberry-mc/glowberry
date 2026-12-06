use bytes::BytesMut;
use patinamc_data::{
    RegistryTags, SyncedRegistry,
    packets::configuration::{clientbound, serverbound},
};

use crate::{Clientbound, DecodeError, Reader, WriteExt, packets::split_id};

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
            version: patinamc_data::VERSION_NAME.into(),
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
pub enum Serverbound {
    ClientInformation(ClientInformation),
    SelectKnownPacks(Vec<KnownPack>),
    FinishConfiguration,
    KeepAlive(i64),
    Other(i32),
}

impl Serverbound {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        Ok(match id {
            serverbound::CLIENT_INFORMATION => {
                Self::ClientInformation(ClientInformation::read(&mut r)?)
            }
            serverbound::SELECT_KNOWN_PACKS => {
                let count = r.varint()?;
                if !(0..=64).contains(&count) {
                    return Err(DecodeError::Invalid("too many known packs"));
                }
                Self::SelectKnownPacks(
                    (0..count)
                        .map(|_| KnownPack::read(&mut r))
                        .collect::<Result<_, _>>()?,
                )
            }
            serverbound::FINISH_CONFIGURATION => Self::FinishConfiguration,
            serverbound::KEEP_ALIVE => Self::KeepAlive(r.i64()?),
            other => Self::Other(other),
        })
    }
}

/// Client settings. Only the fields the server uses so far are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientInformation {
    pub view_distance: u8,
    /// Which skin layers to show, one bit per part: cape, jacket, left and
    /// right sleeve, left and right trouser leg, hat.
    pub model_customisation: u8,
    pub main_hand: MainHand,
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
            view_distance: 2,
            model_customisation: 0,
            main_hand: MainHand::Right,
        }
    }
}

impl ClientInformation {
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let _language = r.string(16)?;
        let view_distance = r.u8()?;
        let _chat_visibility = r.varint()?;
        let _chat_colours = r.bool()?;
        let model_customisation = r.u8()?;
        let main_hand = match r.varint()? {
            0 => MainHand::Left,
            _ => MainHand::Right,
        };
        Ok(Self {
            view_distance,
            model_customisation,
            main_hand,
        })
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
/// names; others get each entry's contents as well.
pub struct RegistryData {
    pub registry: &'static SyncedRegistry,
    pub with_contents: bool,
}

impl Clientbound for RegistryData {
    const ID: i32 = clientbound::REGISTRY_DATA;
    fn write(&self, out: &mut BytesMut) {
        let registry = self.registry;
        out.put_string(registry.name);
        out.put_varint(registry.entries.len() as i32);
        for (index, entry) in registry.entries.iter().enumerate() {
            out.put_string(entry);
            out.put_bool(self.with_contents);
            if self.with_contents {
                out.extend_from_slice(registry.entry_nbt(index));
            }
        }
    }
}

pub struct UpdateTags(pub &'static [RegistryTags]);

impl Clientbound for UpdateTags {
    const ID: i32 = clientbound::UPDATE_TAGS;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0.len() as i32);
        for registry in self.0 {
            out.put_string(registry.registry);
            out.put_varint(registry.tags.len() as i32);
            for tag in registry.tags {
                out.put_string(tag.name);
                out.put_varint(tag.ids.len() as i32);
                for &id in tag.ids {
                    out.put_varint(id as i32);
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

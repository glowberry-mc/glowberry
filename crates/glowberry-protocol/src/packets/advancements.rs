//! The client retains a visible subset of the forest. Each progress entry
//! replaces all of its criteria, including those with no date yet.

use bytes::{BufMut, BytesMut};
use glowberry_data::{advancements as tree, packets::play::clientbound};
use glowberry_nbt::{Limits, read_network};

use crate::{Clientbound, Text, WriteExt, item::ItemStack};

pub struct Display {
    pub title: Text,
    pub description: Text,
    pub frame: &'static str,
    pub announce: bool,
    icon: ItemStack,
    toast: bool,
    background: Option<String>,
}

impl Display {
    pub fn read(entry: tree::Advancement) -> Option<Self> {
        let bytes = entry.display();
        if bytes.is_empty() {
            return None;
        }
        let mut doc = read_network(bytes, Limits::network())
            .ok()?
            .into_compound()?;
        Some(Self {
            title: Text::from_nbt(doc.remove("title")?),
            description: Text::from_nbt(doc.remove("description")?),
            frame: match doc.str("frame") {
                Some("challenge") => "challenge",
                Some("goal") => "goal",
                _ => "task",
            },
            announce: doc.bool("announce_to_chat").unwrap_or(true),
            icon: ItemStack::from_nbt(doc.compound("icon")?).ok()?,
            toast: doc.bool("show_toast").unwrap_or(true),
            background: doc.str("background").map(str::to_owned),
        })
    }

    fn write(&self, out: &mut BytesMut, hidden: bool) {
        self.title.to_nbt().write_network(out);
        self.description.to_nbt().write_network(out);
        self.icon.write_template(out);
        out.put_varint(match self.frame {
            "challenge" => 1,
            "goal" => 2,
            _ => 0,
        });
        out.put_u32(
            u32::from(self.background.is_some())
                | (u32::from(self.toast) << 1)
                | (u32::from(hidden) << 2),
        );
        if let Some(id) = &self.background {
            out.put_string(id);
        }
    }
}

pub struct UpdateAdvancements<'a> {
    pub reset: bool,
    pub added: &'a [u16],
    pub removed: &'a [u16],
    pub changed: &'a [u16],
    pub date: &'a dyn Fn(u16) -> Option<i64>,
    pub show: bool,
}

impl Clientbound for UpdateAdvancements<'_> {
    const ID: i32 = clientbound::UPDATE_ADVANCEMENTS;
    fn write(&self, out: &mut BytesMut) {
        out.put_bool(self.reset);
        out.put_varint(self.added.len() as i32);
        for &i in self.added {
            let entry = tree::get(i);
            out.put_string(entry.id());
            out.put_bool(entry.parent().is_some());
            if let Some(parent) = entry.parent() {
                out.put_string(tree::get(parent).id());
            }
            let display = Display::read(entry);
            out.put_bool(display.is_some());
            if let Some(display) = display {
                display.write(out, entry.hidden());
            }
            out.put_varint(entry.requirements().count() as i32);
            for group in entry.requirements() {
                out.put_varint(group.len() as i32);
                for &c in group {
                    out.put_string(tree::criterion_name(c));
                }
            }
            out.put_bool(entry.telemetry());
            for coord in entry.position() {
                out.put_f32(coord);
            }
        }
        out.put_varint(self.removed.len() as i32);
        for &i in self.removed {
            out.put_string(tree::get(i).id());
        }
        out.put_varint(self.changed.len() as i32);
        for &i in self.changed {
            let entry = tree::get(i);
            out.put_string(entry.id());
            out.put_varint(entry.criteria().len() as i32);
            for c in entry.criteria() {
                out.put_string(tree::criterion_name(c));
                let time = (self.date)(c);
                out.put_bool(time.is_some());
                if let Some(ms) = time {
                    out.put_i64(ms);
                }
            }
        }
        out.put_bool(self.show);
    }
}

pub struct SelectAdvancementsTab(pub Option<u16>);
impl Clientbound for SelectAdvancementsTab {
    const ID: i32 = clientbound::SELECT_ADVANCEMENTS_TAB;
    fn write(&self, out: &mut BytesMut) {
        out.put_bool(self.0.is_some());
        if let Some(i) = self.0 {
            out.put_string(tree::get(i).id());
        }
    }
}

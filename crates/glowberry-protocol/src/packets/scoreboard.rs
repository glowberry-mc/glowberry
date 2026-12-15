//! The client knows an objective only while at least one slot displays it.
use crate::{Clientbound, WriteExt};
use bytes::{BufMut, BytesMut};
use glowberry_data::packets::play::clientbound;
use glowberry_nbt::Tag;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub enum Format<'a> {
    Blank,
    Styled(&'a Tag),
    Fixed(&'a Tag),
}
fn format(out: &mut BytesMut, style: Option<Format<'_>>) {
    out.put_bool(style.is_some());
    match style {
        None => (),
        Some(Format::Blank) => out.put_varint(0),
        Some(Format::Styled(tag)) => {
            out.put_varint(1);
            tag.write_network(out)
        }
        Some(Format::Fixed(tag)) => {
            out.put_varint(2);
            tag.write_network(out)
        }
    }
}
pub struct Objective<'a> {
    pub name: &'a str,
    pub change: Option<ObjectiveInfo<'a>>,
}
pub struct ObjectiveInfo<'a> {
    pub update: bool,
    pub title: &'a Tag,
    pub hearts: bool,
    pub format: Option<Format<'a>>,
}
impl Clientbound for Objective<'_> {
    const ID: i32 = clientbound::SET_OBJECTIVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.name);
        if let Some(info) = &self.change {
            out.put_u8(if info.update { 2 } else { 0 });
            info.title.write_network(out);
            out.put_varint(i32::from(info.hearts));
            format(out, info.format);
        } else {
            out.put_u8(1)
        }
    }
}
pub struct Display<'a>(pub i32, pub &'a str);
impl Clientbound for Display<'_> {
    const ID: i32 = clientbound::SET_DISPLAY_OBJECTIVE;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.0);
        out.put_string(self.1)
    }
}
pub struct Score<'a> {
    pub holder: &'a str,
    pub objective: &'a str,
    pub value: i32,
    pub display: Option<&'a Tag>,
    pub format: Option<Format<'a>>,
}
impl Clientbound for Score<'_> {
    const ID: i32 = clientbound::SET_SCORE;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.holder);
        out.put_string(self.objective);
        out.put_varint(self.value);
        out.put_bool(self.display.is_some());
        if let Some(tag) = self.display {
            tag.write_network(out)
        }
        format(out, self.format)
    }
}
pub struct Reset<'a>(pub &'a str, pub Option<&'a str>);
impl Clientbound for Reset<'_> {
    const ID: i32 = clientbound::RESET_SCORE;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.0);
        out.put_bool(self.1.is_some());
        if let Some(name) = self.1 {
            out.put_string(name)
        }
    }
}
pub struct BossEvent<'a>(pub Uuid, pub BossChange<'a>);
#[derive(Clone, Copy)]
pub enum BossChange<'a> {
    Add {
        title: &'a Tag,
        progress: f32,
        colour: i32,
        overlay: i32,
        flags: u8,
    },
    Remove,
    Progress(f32),
    Title(&'a Tag),
    Style(i32, i32),
    Flags(u8),
}
impl Clientbound for BossEvent<'_> {
    const ID: i32 = clientbound::BOSS_EVENT;
    fn write(&self, out: &mut BytesMut) {
        out.put_uuid(self.0);
        match self.1 {
            BossChange::Add {
                title,
                progress,
                colour,
                overlay,
                flags,
            } => {
                out.put_varint(0);
                title.write_network(out);
                out.put_f32(progress);
                out.put_varint(colour);
                out.put_varint(overlay);
                out.put_u8(flags)
            }
            BossChange::Remove => out.put_varint(1),
            BossChange::Progress(value) => {
                out.put_varint(2);
                out.put_f32(value)
            }
            BossChange::Title(title) => {
                out.put_varint(3);
                title.write_network(out)
            }
            BossChange::Style(colour, overlay) => {
                out.put_varint(4);
                out.put_varint(colour);
                out.put_varint(overlay)
            }
            BossChange::Flags(flags) => {
                out.put_varint(5);
                out.put_u8(flags)
            }
        }
    }
}

pub struct Team<'a>(pub &'a str, pub TeamChange<'a>);
pub enum TeamChange<'a> {
    Create(TeamInfo<'a>, &'a [&'a str]),
    Remove,
    Update(TeamInfo<'a>),
    Join(&'a [&'a str]),
    Leave(&'a [&'a str]),
}
pub struct TeamInfo<'a> {
    pub title: &'a Tag,
    pub prefix: &'a Tag,
    pub suffix: &'a Tag,
    pub visibility: i32,
    pub collision: i32,
    pub colour: Option<i32>,
    pub flags: u8,
}
impl Clientbound for Team<'_> {
    const ID: i32 = clientbound::SET_PLAYER_TEAM;
    fn write(&self, out: &mut BytesMut) {
        use TeamChange::*;
        out.put_string(self.0);
        out.put_u8(match self.1 {
            Create(..) => 0,
            Remove => 1,
            Update(_) => 2,
            Join(_) => 3,
            Leave(_) => 4,
        });
        if let Create(info, _) | Update(info) = &self.1 {
            info.title.write_network(out);
            info.prefix.write_network(out);
            info.suffix.write_network(out);
            out.put_varint(info.visibility);
            out.put_varint(info.collision);
            out.put_bool(info.colour.is_some());
            if let Some(colour) = info.colour {
                out.put_varint(colour)
            }
            out.put_u8(info.flags);
        }
        if let Create(_, members) | Join(members) | Leave(members) = self.1 {
            out.put_varint(members.len() as i32);
            for name in members {
                out.put_string(name)
            }
        }
    }
}

pub struct Waypoint<'a> {
    pub id: Uuid,
    pub style: &'a str,
    pub colour: Option<i32>,
    pub change: Location,
}
#[derive(Clone, Copy)]
pub enum Location {
    Add(Point),
    Remove,
    Move(Point),
}
#[derive(Clone, Copy, PartialEq)]
pub enum Point {
    Block([i32; 3]),
    Chunk(i32, i32),
    Azimuth(f32),
}
impl Clientbound for Waypoint<'_> {
    const ID: i32 = clientbound::WAYPOINT;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(match self.change {
            Location::Add(_) => 0,
            Location::Remove => 1,
            Location::Move(_) => 2,
        });
        out.put_bool(true);
        out.put_uuid(self.id);
        out.put_string(self.style);
        out.put_bool(self.colour.is_some());
        if let Some(rgb) = self.colour {
            out.put_slice(&rgb.to_be_bytes()[1..])
        }
        match self.change {
            Location::Remove => out.put_varint(0),
            Location::Add(point) | Location::Move(point) => match point {
                Point::Chunk(x, z) => {
                    out.put_varint(2);
                    out.put_varint(x);
                    out.put_varint(z)
                }
                Point::Azimuth(angle) => {
                    out.put_varint(3);
                    out.put_f32(angle)
                }
                Point::Block(pos) => {
                    out.put_varint(1);
                    for x in pos {
                        out.put_varint(x)
                    }
                }
            },
        }
    }
}

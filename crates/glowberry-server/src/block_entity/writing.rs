//! Sign faces and lecterns keep their text once per block. Metadata belongs to
//! the chunk. Sign updates send the faces, wax and operator flags.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;

fn strip_metadata(data: &mut Compound) {
    if data.compound("components").is_some_and(Compound::is_empty) {
        data.remove("components");
    }
    for key in ["id", "x", "y", "z", "keepPacked"] {
        data.remove(key);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Lectern {
    pub book: ItemStack,
    pub page: i32,
    pub(crate) extra: Compound,
}

impl Lectern {
    pub fn load(mut nbt: Compound) -> Self {
        strip_metadata(&mut nbt);
        let book = nbt
            .compound("Book")
            .and_then(|tag| ItemStack::from_nbt(tag).ok())
            .unwrap_or_default();
        // Leave an unknown book and its page intact on disk.
        let mut page = 0;
        if !book.is_empty() {
            nbt.remove("Book");
            page = nbt.remove("Page").and_then(|tag| tag.as_int()).unwrap_or(0);
        }
        let mut desk = Self {
            book,
            page,
            extra: nbt,
        };
        desk.page = page.clamp(0, desk.last_page());
        desk
    }

    pub fn last_page(&self) -> i32 {
        crate::books::pages(&self.book).saturating_sub(1) as i32
    }

    pub fn output(&self) -> u8 {
        if self.book.is_empty() {
            // The state claims a book, but there is no book to add the last point.
            return 14;
        }
        let last = self.last_page();
        if last == 0 {
            15
        } else {
            1 + (14.0 * (self.page as f32 / last as f32)) as u8
        }
    }

    pub fn save(&self, mut nbt: Compound) -> Compound {
        nbt.insert("components", Compound::new());
        for (k, v) in self.extra.iter() {
            nbt.insert(k, v.clone());
        }
        if let Some(book) = self.book.to_nbt(|_| {}) {
            nbt.insert("Book", book);
            nbt.insert("Page", self.page);
        }
        nbt
    }
}

#[derive(Clone, Debug)]
pub struct Sign {
    hanging: bool,
    pub waxed: bool,
    pub faces: [Compound; 2],
    pub(crate) extra: Compound,
}

const SIDES: [&str; 2] = ["back_text", "front_text"];

impl Sign {
    pub fn blank_face() -> Compound {
        Self::face_with_defaults(Compound::new())
    }

    fn face_with_defaults(mut face: Compound) -> Compound {
        if face.list("messages").is_none_or(|lines| lines.len() != 4) {
            face.insert(
                "messages",
                Tag::list(std::array::from_fn::<_, 4, _>(|_| Tag::string(""))),
            );
        }
        if !face.contains("color") {
            face.insert("color", "black");
        }
        if !face.contains("has_glowing_text") {
            face.insert("has_glowing_text", false);
        }
        face
    }

    pub fn load(mut nbt: Compound) -> Self {
        let hanging = nbt.str("id") == Some("minecraft:hanging_sign");
        strip_metadata(&mut nbt);
        let waxed = nbt
            .remove("is_waxed")
            .is_some_and(|v| v.as_bool() == Some(true));
        if nbt.bool("allow_op_features") == Some(false) {
            nbt.remove("allow_op_features");
        }
        let faces = SIDES.map(|name| {
            let face = nbt
                .remove(name)
                .and_then(Tag::into_compound)
                .unwrap_or_default();
            Self::face_with_defaults(face)
        });
        Self {
            hanging,
            waxed,
            faces,
            extra: nbt,
        }
    }

    pub fn allows_commands(&self) -> bool {
        self.extra.bool("allow_op_features") == Some(true)
    }

    pub fn id(&self) -> &'static str {
        if self.hanging {
            "minecraft:hanging_sign"
        } else {
            "minecraft:sign"
        }
    }

    pub fn save(&self, mut nbt: Compound) -> Compound {
        nbt.insert("components", Compound::new());
        for (k, v) in self.extra.iter() {
            nbt.insert(k, v.clone());
        }
        self.write(nbt)
    }

    fn write(&self, mut nbt: Compound) -> Compound {
        for (name, face) in SIDES.into_iter().zip(&self.faces) {
            nbt.insert(name, face.clone());
        }
        nbt.with("is_waxed", self.waxed)
    }

    pub fn update(&self) -> Tag {
        let mut data = self.write(Compound::new());
        if self.allows_commands() {
            data.insert("allow_op_features", true);
        }
        Tag::compound(data)
    }
}

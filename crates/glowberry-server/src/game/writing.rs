//! Sign editors, book edits and lectern readers. The dimension owns an edit
//! until the sign disappears, the player moves away or a reply consumes it.
use crate::{
    block::DirectionExt,
    block_entity::Sign,
    books,
    inventory::{HOTBAR, OFF_HAND},
};
use glowberry_data::{
    property::{FACING, ROTATION},
    tags,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::dye_id;

use super::*;

fn can_edit_actor(actor: &crate::block::Actor<'_>, pos: BlockPos) -> bool {
    actor.can_edit && actor.within_block_range(pos, 4.0)
}

fn can_edit(player: &Player, pos: BlockPos) -> bool {
    can_edit_actor(&player.actor(), pos)
}

/// Wall signs sit against their support. Other boards pivot around the centre.
fn front(state: BlockState, pos: BlockPos, position: [f64; 3]) -> bool {
    let x = position[0] - f64::from(pos.x) - 0.5;
    let z = position[2] - f64::from(pos.z) - 0.5;
    if let Some(facing) = state.get(FACING) {
        let [dx, _, dz] = facing.step();
        let offset = if tags::block::WALL_SIGNS.contains(state.block().0) {
            7.0 / 16.0
        } else {
            0.0
        };
        return x * f64::from(dx) + z * f64::from(dz) + offset >= 0.0;
    }
    let rotation = state.get(ROTATION).unwrap_or(0);
    // The vanilla probe puts the exact southern edge of a west-facing
    // board on the back. The other cardinal ties go to the front.
    if rotation == 4 && x == 0.0 && z > 0.0 {
        return false;
    }
    let angle = f64::from(rotation) * std::f64::consts::TAU / 16.0;
    z * angle.cos() - x * angle.sin() >= -1.0e-8
}

fn messages(face: &Compound, filtered: bool) -> &[Tag] {
    if filtered
        && let Some(lines) = face.list("filtered_messages")
        && lines.len() == 4
    {
        return lines;
    }
    face.list("messages").unwrap_or_default()
}

fn literal(line: &Tag) -> Option<&str> {
    line.as_str().or_else(|| line.as_compound()?.str("text"))
}

fn command(line: &Tag) -> Option<&str> {
    let event = line.as_compound()?.compound("click_event")?;
    (event.str("action")? == "run_command").then(|| event.str("command"))?
}

fn styled_line(old: &Tag, mut line: String) -> Tag {
    // Strip legacy formatting codes from player text. Only the server can
    // supply a style or click event, never the string in an edit packet.
    if line.contains('§') {
        let mut chars = line.chars().peekable();
        let mut clean = String::new();
        while let Some(ch) = chars.next() {
            if ch == '§'
                && chars
                    .next_if(
                        |c| matches!(c.to_ascii_lowercase(), '0'..='9'|'a'..='f'|'k'..='o'|'r'),
                    )
                    .is_some()
            {
                continue;
            }
            clean.push(ch);
        }
        line = clean;
    }
    let Some(fields) = old.as_compound() else {
        return Tag::string(line);
    };
    let mut style = fields.clone();
    style.remove("extra");
    style.insert("text", line);
    Tag::compound(style)
}

enum Treatment {
    Wax,
    Dye(&'static str),
    Glow(bool),
}

impl Treatment {
    fn for_item(item: &'static str) -> Option<Self> {
        Some(match item {
            "minecraft:honeycomb" => Self::Wax,
            "minecraft:glow_ink_sac" => Self::Glow(true),
            "minecraft:ink_sac" => Self::Glow(false),
            _ => {
                let colour = item.strip_prefix("minecraft:")?.strip_suffix("_dye")?;
                dye_id(colour)?;
                Self::Dye(colour)
            }
        })
    }

    fn changes(&self, face: &Compound, lines: &[Tag]) -> bool {
        let has_text = lines.iter().any(|l| literal(l) != Some(""));
        match self {
            Self::Wax => true,
            Self::Glow(on) => has_text && face.bool("has_glowing_text") != Some(*on),
            Self::Dye(colour) => has_text && face.str("color") != Some(*colour),
        }
    }

    fn apply(self, sign: &mut Sign, side: usize) -> &'static str {
        let face = &mut sign.faces[side];
        match self {
            Self::Wax => {
                sign.waxed = true;
                "minecraft:item.honeycomb.wax_on"
            }
            Self::Dye(colour) => {
                face.insert("color", colour);
                "minecraft:item.dye.use"
            }
            Self::Glow(on) => {
                face.insert("has_glowing_text", on);
                if on {
                    "minecraft:item.glow_ink_sac.use"
                } else {
                    "minecraft:item.ink_sac.use"
                }
            }
        }
    }
}

fn sign_treatment(
    world: &World,
    pos: BlockPos,
    state: BlockState,
    actor: &crate::block::Actor<'_>,
    item: &ItemStack,
) -> Option<Treatment> {
    let treatment = Treatment::for_item(item.item().name())?;
    if !can_edit_actor(actor, pos) {
        return None;
    }
    let sign = world.block_entity(pos).and_then(|be| be.sign())?;
    if sign.waxed
        || world
            .sign_editors
            .get(&pos)
            .is_some_and(|&(id, _)| id != actor.entity_id)
    {
        return None;
    }
    let face = &sign.faces[usize::from(front(state, pos, actor.position))];
    treatment
        .changes(face, messages(face, actor.text_filtering))
        .then_some(treatment)
}

/// Whether `item` can wax, dye or change the glow of the clicked sign face.
/// Anything else passes so off-hand block placement works on signs.
pub(crate) fn can_treat_sign(
    world: &World,
    pos: BlockPos,
    state: BlockState,
    actor: &crate::block::Actor<'_>,
    item: &ItemStack,
) -> bool {
    sign_treatment(world, pos, state, actor, item).is_some()
}

impl Game {
    pub(super) fn release_sign_editors(&mut self) {
        self.world.sign_editors.retain(|&pos, (id, _)| {
            self.players
                .iter()
                .any(|p| p.entity_id == *id && can_edit(p, pos))
        });
    }

    pub(super) fn open_sign(&mut self, index: usize, pos: BlockPos, front: bool) {
        let player = &self.players[index];
        if !can_edit(player, pos)
            || self
                .world
                .block_entity(pos)
                .and_then(|be| be.sign())
                .is_none_or(|s| s.waxed)
        {
            return;
        }
        let editors = &mut self.world.sign_editors;
        if editors
            .get(&pos)
            .is_some_and(|&(id, _)| id != player.entity_id)
        {
            return;
        }
        editors.retain(|_, (id, _)| *id != player.entity_id);
        editors.insert(pos, (player.entity_id, front));
        player.send(&play::OpenSignEditor { pos, front });
    }

    pub(super) fn finish_sign(
        &mut self,
        index: usize,
        pos: BlockPos,
        front: bool,
        lines: [String; 4],
    ) {
        let player = &self.players[index];
        if self.world.sign_editors.get(&pos) != Some(&(player.entity_id, front)) {
            return;
        }
        self.world.sign_editors.remove(&pos);
        if !can_edit(player, pos) || self.spawn_protects(index, pos) {
            return;
        }
        let Some(sign) = self.world.block_entity(pos).and_then(|be| be.sign()) else {
            return;
        };
        if sign.waxed {
            return;
        }
        let side = usize::from(front);
        let face = &sign.faces[side];
        let old = messages(face, player.client.text_filtering);
        let filtered = self.masks.as_ref().map(|masks| {
            old.iter()
                .zip(&lines)
                .zip(masks)
                .map(|((old, line), mask)| {
                    styled_line(old, mask.apply(line).unwrap_or_else(|| line.clone()))
                })
                .collect::<Vec<_>>()
        });
        let mut updated: Vec<Tag> = old
            .iter()
            .zip(lines)
            .map(|(old, line)| styled_line(old, line))
            .collect();
        let mut filtered = filtered.filter(|f| *f != updated);
        if player.client.text_filtering
            && let Some(clean) = filtered.take()
        {
            updated = clean
        }
        if filtered.is_none() && !face.contains("filtered_messages") && old == updated {
            return;
        }
        let Some(entity) = self.world.block_entity_mut(pos) else {
            return;
        };
        let BlockEntityData::Sign(sign) = &mut entity.data else {
            return;
        };
        let face = &mut sign.faces[side];
        face.insert("messages", updated);
        if let Some(clean) = filtered {
            face.insert("filtered_messages", clean);
        } else {
            face.remove("filtered_messages");
        }
        self.send_block_entity(pos);
    }

    pub(super) fn block_entity_packet(&self, pos: BlockPos) -> Option<Bytes> {
        let Some(entity) = self.world.block_entity(pos) else {
            let ty = self.world.block(pos).block().data().block_entity_type()?;
            let tag = self.rules.placement[usize::from(ty.0)]?.empty_update()?;
            return Some(encode(&play::BlockEntityUpdate {
                pos,
                kind: i32::from(ty.0),
                tag: &tag,
            }));
        };
        let (id, tag) = match &entity.data {
            BlockEntityData::Sign(sign) => (sign.id(), sign.update()),
            BlockEntityData::Brush(b) => (crate::block::brushable::ID, b.update()),
            BlockEntityData::Display(d) => {
                use crate::block_entity::display::Contents;
                if matches!(d.contents, Contents::Books { .. } | Contents::Disc { .. }) {
                    return None;
                }
                (d.contents.id(), d.update())
            }
            BlockEntityData::Campfire(fire) => (crate::block_entity::campfire::ID, fire.update()),
            data => {
                let (id, mut tag) = data.power_update()?;
                use glowberry_data::property::{TRIAL_SPAWNER_STATE, TrialPhase};
                if let Tag::Compound(fields) = &mut tag
                    && fields.contains("next_mob_spawns_at")
                    && self.world.block(pos).get(TRIAL_SPAWNER_STATE) != Some(TrialPhase::Active)
                {
                    fields.remove("next_mob_spawns_at");
                }
                (id, tag)
            }
        };
        let kind = StaticRegistry::get("minecraft:block_entity_type")
            .unwrap()
            .id_of(id)
            .unwrap();
        Some(encode(&play::BlockEntityUpdate {
            pos,
            kind: kind as i32,
            tag: &tag,
        }))
    }

    pub(super) fn send_block_entity(&self, pos: BlockPos) {
        let Some(body) = self.block_entity_packet(pos) else {
            return;
        };
        let chunk = ChunkPos::of_block(pos);
        for player in self
            .players
            .iter()
            .filter(|p| p.chunks.sent.contains(&chunk))
        {
            player.send_bytes(body.clone());
        }
    }

    pub(super) fn use_sign(&mut self, index: usize, pos: BlockPos, hand: Hand) {
        self.release_sign_editors();
        let player = &self.players[index];
        let Some(sign) = self.world.block_entity(pos).and_then(|be| be.sign()) else {
            return;
        };
        let state = self.world.block(pos);
        let actor = player.actor();
        let front = front(state, pos, actor.position);
        let side = usize::from(front);
        let face = &sign.faces[side];
        let lines = messages(face, actor.text_filtering);
        let busy = self
            .world
            .sign_editors
            .get(&pos)
            .is_some_and(|&(id, _)| id != actor.entity_id);
        let actions: Vec<_> = lines
            .iter()
            .filter_map(command)
            .map(str::to_owned)
            .collect();
        let allowed = sign.allows_commands();
        let held = player.inventory.slot(bows::hand_slot(player, hand));
        if let Some(treatment) = sign_treatment(&self.world, pos, state, &actor, held) {
            let Some(entity) = self.world.block_entity_mut(pos) else {
                return;
            };
            let BlockEntityData::Sign(sign) = &mut entity.data else {
                return;
            };
            let used = held.item();
            self.players[index].statistics.used(used);
            let sound = treatment.apply(sign, side);
            self.world.sign_editors.remove(&pos);
            self.players[index].inventory.consume(hand == Hand::Off, 1);
            let mut level = blocks!(self);
            level.play_sound(None, pos, sound, 1.0, 1.0);
            if sound == "minecraft:item.honeycomb.wax_on" {
                level.level_event(None, 3003, pos, 0);
            }
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
            let effects = level.effects;
            self.apply_effects(effects);
            self.send_block_entity(pos);
            self.run_sign_commands(index, pos, actions, allowed);
            return;
        }
        if hand != Hand::Main {
            return;
        }
        if !actions.is_empty() {
            self.run_sign_commands(index, pos, actions, allowed);
        } else if sign.waxed {
            let sound = if sign.id() == "minecraft:hanging_sign" {
                "minecraft:block.hanging_sign.waxed_interact_fail"
            } else {
                "minecraft:block.sign.waxed_interact_fail"
            };
            let mut level = blocks!(self);
            level.play_sound(None, pos, sound, 1.0, 1.0);
            let effects = level.effects;
            self.apply_effects(effects);
        } else if !busy && lines.iter().all(|line| literal(line).is_some()) {
            self.open_sign(index, pos, front);
        }
    }

    fn run_sign_commands(
        &mut self,
        index: usize,
        pos: BlockPos,
        actions: Vec<String>,
        allowed: bool,
    ) {
        if actions.is_empty() {
            return;
        }
        let player = &self.players[index];
        if !allowed {
            player.send(&play::SystemChat {
                text: &Text::translate("sign.click_actions_disabled", []).color("red"),
                overlay: true,
            });
            return;
        }
        let conn = player.conn;
        for action in actions {
            let Some(index) = self.players.iter().position(|p| p.conn == conn) else {
                break;
            };
            commands::sign_command(self, index, pos, &action);
        }
    }

    pub(super) fn edit_book(
        &mut self,
        index: usize,
        slot: i32,
        pages: Vec<String>,
        title: Option<String>,
    ) {
        let slot = match slot {
            0..=8 => HOTBAR.start + slot as usize,
            40 => OFF_HAND,
            _ => return,
        };
        let player = &mut self.players[index];
        let stack = player.inventory.slot(slot);
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || stack.item().name() != "minecraft:writable_book"
        {
            return;
        }
        let mut masks = self.masks.as_deref().unwrap_or_default().iter();
        let stack = books::edit(
            stack,
            pages,
            title,
            &player.name,
            |line| masks.next()?.apply(line),
            player.client.text_filtering,
        );
        player.inventory.set_slot(slot, stack);
    }

    pub(super) fn open_book(&mut self, index: usize, slot: usize, hand: Hand) {
        let player = &self.players[index];
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
        {
            return;
        }
        let book = commands::resolve_book(
            self,
            commands::Origin::Player(player),
            player.inventory.slot(slot),
        );
        let player = &mut self.players[index];
        if let Some(book) = book {
            player.inventory.set_slot(slot, book);
            player
                .inventory
                .send_changes(&mut Player::sink(&player.out));
        }
        player.send(&play::OpenBook(hand));
    }

    pub(super) fn put_book(&mut self, index: usize, pos: BlockPos, hand: Hand) {
        let player = &self.players[index];
        let held = player.inventory.slot(bows::hand_slot(player, hand));
        if !tags::item::LECTERN_BOOKS.contains(held.item().0) {
            return;
        }
        let book = commands::resolve_book(self, commands::Origin::Block(pos), held)
            .unwrap_or_else(|| held.clone());
        let mut level = blocks!(self);
        let placed = block::lectern::insert(&mut level, pos, book.with_count(1));
        let effects = level.effects;
        if placed {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        self.apply_effects(effects);
    }

    pub(super) fn lectern_button(&mut self, index: usize, pos: BlockPos, button: i32) {
        let mut level = blocks!(self);
        let taken = block::lectern::button(&mut level, pos, button);
        let effects = level.effects;
        self.apply_effects(effects);
        if let Some(book) = taken {
            self.players[index].inventory.add_or_throw(book);
            self.throw_from_inventory(index);
            for i in 0..self.players.len() {
                if matches!(&self.players[i].open_container, Some(c) if matches!(c.kind, ContainerKind::Lectern {pos: at, ..} if at == pos))
                {
                    self.close_open_container(i, true);
                }
            }
        }
    }
}

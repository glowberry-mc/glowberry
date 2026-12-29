//! Stationary area effect clouds. Only recent recipients need a cooldown entry.
use glowberry_data::Aabb;
use glowberry_protocol::item::ItemStack;

use super::saved::SavedFields;

pub const NAME: &str = "minecraft:area_effect_cloud";

#[derive(Clone)]
pub struct Cloud {
    pub id: i32,
    pub uuid: u128,
    pub owner: u128,
    pub pos: [f64; 3],
    pub rotation: [f32; 2],
    pub turned: bool,
    pub age: i32,
    pub wait: i32,
    pub duration: i32,
    pub delay: i32,
    pub duration_on_use: i32,
    pub radius: f32,
    pub shrink: f32,
    pub radius_on_use: f32,
    pub on_ground: bool,
    pub removed: bool,
    pub sent_velocity: [f32; 3],
    pub first_update: bool,
    /// Drawn as a dragon's breath.
    pub breath: bool,
    pub contents: ItemStack,
    pub saved: SavedFields,
    recipients: Vec<(i32, i32)>,
}

impl Cloud {
    pub fn new(uuid: u128, pos: [f64; 3], owner: u128, contents: ItemStack) -> Self {
        Self {
            id: 0,
            uuid,
            owner,
            pos,
            contents,
            rotation: [0.; 2],
            turned: false,
            age: 0,
            wait: 10,
            duration: 600,
            delay: 20,
            duration_on_use: 0,
            radius: 3.0,
            shrink: -0.005,
            radius_on_use: -0.5,
            on_ground: false,
            removed: false,
            sent_velocity: [0.; 3],
            first_update: true,
            breath: false,
            saved: SavedFields::default(),
            recipients: Vec::new(),
        }
    }

    pub fn waiting(&self) -> bool {
        self.age > 0 && self.age < self.wait
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let r = f64::from(self.radius);
        Aabb {
            min: [x - r, y, z - r],
            max: [x + r, y + 0.5, z + r],
        }
    }

    /// Returns true on a tick that can apply a dose.
    pub fn advance(&mut self) -> bool {
        self.age = self.age.saturating_add(1);
        if self.duration != -1 && self.age >= self.wait.saturating_add(self.duration) {
            self.removed = true;
            return false;
        }
        if self.waiting() {
            return false;
        }
        if self.shrink != 0.0 && !self.resize(self.shrink) {
            return false;
        }
        if self.age % 5 != 0 {
            return false;
        }
        self.recipients.retain(|&(_, next)| next > self.age);
        true
    }

    fn resize(&mut self, delta: f32) -> bool {
        let radius = self.radius + delta;
        if radius < 0.5 {
            self.removed = true;
            return false;
        }
        self.radius = radius.min(32.0);
        true
    }

    pub fn dose(&mut self, id: i32, [x, _, z]: [f64; 3]) -> bool {
        if self.removed
            || (x - self.pos[0]).powi(2) + (z - self.pos[2]).powi(2)
                > f64::from(self.radius).powi(2)
            || self.recipients.iter().any(|&(recent, _)| recent == id)
        {
            return false;
        }
        self.recipients
            .push((id, self.age.saturating_add(self.delay)));
        self.resize(self.radius_on_use);
        if self.duration != -1 {
            self.duration = self.duration.saturating_add(self.duration_on_use);
            self.removed |= self.duration <= 0;
        }
        true
    }
}

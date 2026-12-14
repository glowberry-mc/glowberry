use glowberry_anvil::PlayerData;
use glowberry_protocol::packets::play::SetExperience;

#[derive(Clone, Copy, Default)]
pub struct Experience {
    pub progress: f32,
    pub level: i32,
    pub total: i32,
}

impl Experience {
    pub fn load(data: &PlayerData) -> Self {
        let progress = data
            .data
            .float("XpP")
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        Self {
            progress: progress.clamp(0.0, 1.0),
            level: data.data.int("XpLevel").unwrap_or(0).max(0),
            total: data.data.int("XpTotal").unwrap_or(0).max(0),
        }
    }

    pub fn save(self, data: &mut PlayerData) {
        data.data.insert("XpP", self.progress);
        data.data.insert("XpLevel", self.level);
        data.data.insert("XpTotal", self.total);
    }

    pub fn packet(self) -> SetExperience {
        SetExperience {
            progress: self.progress,
            level: self.level,
            total_experience: self.total,
        }
    }

    pub fn spend_levels(&mut self, amount: i32) {
        self.add_levels(-amount);
    }

    pub fn points(self) -> i32 {
        (self.progress * self.next_level_cost()).floor() as i32
    }

    pub fn set_points(&mut self, amount: i32) -> bool {
        if amount as f32 >= self.next_level_cost() {
            return false;
        }
        self.progress = amount as f32 / self.next_level_cost();
        true
    }

    pub fn add_levels(&mut self, amount: i32) {
        self.level = self.level.saturating_add(amount);
        if self.level < 0 {
            self.level = 0;
            self.progress = 0.0;
            self.total = 0;
        }
    }

    fn next_level_cost(self) -> f32 {
        match self.level {
            0..=14 => (7 + self.level * 2) as f32,
            15..=29 => (37 + (self.level - 15) * 5) as f32,
            _ => (112 + (i64::from(self.level) - 30) * 9) as f32,
        }
    }

    pub fn add(&mut self, points: i32) {
        self.total = self.total.saturating_add(points).max(0);
        self.progress += points as f32 / self.next_level_cost();
        while self.progress < 0.0 {
            if self.level == 0 {
                *self = Self::default();
                return;
            }
            let deficit = self.progress * self.next_level_cost();
            self.level -= 1;
            self.progress = 1.0 + deficit / self.next_level_cost();
        }
        while self.progress >= 1.0 {
            let remaining = (self.progress - 1.0) * self.next_level_cost();
            self.level = self.level.saturating_add(1);
            self.progress = remaining / self.next_level_cost();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_thresholds_match_vanilla_and_survive_player_save() {
        let mut data = PlayerData::new(0, glowberry_data::WORLD_VERSION);
        data.data.insert("XpSeed", -123);
        let mut xp = Experience::default();
        xp.add(1396);
        assert_eq!(xp.level, 30);
        assert!((xp.progress - 1.0 / 112.0).abs() < 0.00001);
        xp.save(&mut data);
        let restored = Experience::load(&data);
        assert_eq!(restored.level, 30);
        assert_eq!(restored.total, 1396);
        assert_eq!(restored.progress, xp.progress);
        assert_eq!(data.data.int("XpSeed"), Some(-123));
    }
}

//! The overworld owns the wandering trader clock, including across restarts.
use glowberry_nbt::Compound;

pub(super) const FILE: &str = "data/minecraft/wandering_trader.dat";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TraderClock {
    delay: i32,
    pub chance: i32,
    ticks: u16,
    save: bool,
}
impl Default for TraderClock {
    fn default() -> Self {
        Self {
            delay: 24000,
            chance: 25,
            ticks: 0,
            save: true,
        }
    }
}
impl TraderClock {
    pub(super) fn load(data: Result<Option<Compound>, impl std::fmt::Display>) -> Self {
        let mut clock = Self::default();
        match data {
            Ok(Some(n)) => {
                clock.delay = n.int("spawn_delay").unwrap_or(clock.delay);
                clock.chance = n.int("spawn_chance").unwrap_or(clock.chance);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error,"cannot read wandering_trader.dat, using temporary clock");
                clock.save = false;
            }
        }
        clock
    }
    pub(super) fn snapshot(self) -> Option<Compound> {
        self.save.then(|| {
            let mut data = Compound::new();
            if self.delay != 24000 {
                data.insert("spawn_delay", self.delay);
            }
            if self.chance != 25 {
                data.insert("spawn_chance", self.chance);
            }
            data
        })
    }
    pub(crate) fn advance(&mut self) -> Option<i32> {
        self.ticks += 1;
        if self.ticks < 1200 {
            return None;
        }
        self.ticks = 0;
        self.delay = self.delay.saturating_sub(1200);
        if self.delay > 0 {
            return None;
        }
        self.delay = 24000;
        let chance = self.chance;
        self.chance = chance.saturating_add(25).clamp(25, 75);
        Some(chance)
    }
}
impl super::World {
    pub(crate) fn trader_clock(&mut self) -> &mut TraderClock {
        &mut self.state_mut().trader
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_trader_clock() {
        let Ok(file) = std::env::var("GLOWBERRY_TRADER_TRACE") else {
            return;
        };
        let mut clock = TraderClock::default();
        let mut prev = 0;
        let mut attempts = 0;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let row = line.split_ascii_whitespace().collect::<Vec<_>>();
            match row.as_slice() {
                ["initial", delay, chance] => assert_eq!(
                    (clock.delay, clock.chance),
                    (delay.parse().unwrap(), chance.parse().unwrap())
                ),
                ["clock", enabled, t, delay, chance, count] => {
                    if *enabled == "true" {
                        let tick = t.parse().unwrap();
                        for _ in prev..tick {
                            if clock.advance().is_some() {
                                attempts += 1;
                                if *count != "0" {
                                    clock.chance = 25;
                                }
                            }
                        }
                        prev = tick;
                    }
                    assert_eq!(
                        (clock.delay, clock.chance),
                        (delay.parse().unwrap(), chance.parse().unwrap()),
                        "{line}"
                    );
                    clock = TraderClock::load(Ok::<_, String>(clock.snapshot()));
                }
                _ => {}
            }
        }
        assert!(attempts >= 3);
    }
}

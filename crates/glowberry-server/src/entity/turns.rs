//! Passes over the tick list against a plain queue of who is still to come.
use std::collections::VecDeque;

use super::*;
use crate::checks::{Checked, compare};

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Starts a pass, or gives the next one its turn and ends the pass if
    /// nobody is left.
    Turn,
    Join {
        stand: bool,
    },
    /// Takes out some of those there, by their places in the list.
    Leave {
        first: usize,
        every: usize,
    },
    /// Brings the last one that left back, under the id it had.
    Return,
}

fn draw(rng: &mut Rng) -> Vec<Step> {
    let steps = 10 + rng.below(50);
    let step = |rng: &mut Rng| match rng.below(10) {
        0..=4 => Step::Turn,
        5..=7 => Step::Join {
            stand: rng.below(2) == 0,
        },
        8 => Step::Leave {
            first: rng.below(6) as usize,
            every: 1 + rng.below(9) as usize,
        },
        _ => Step::Return,
    };
    (0..steps).map(|_| step(rng)).collect()
}

fn add(entities: &mut Entities, id: i32, stand: bool) -> Slot {
    let (uuid, pos) = (id as u128, [f64::from(id * 9 % 40), 64., 0.]);
    if stand {
        let mut stand = stand::Stand::new(uuid, pos, 0.);
        stand.id = id;
        entities.add_stand(stand)
    } else {
        let mut tnt = PrimedTnt::new(uuid, pos, 80);
        tnt.id = id;
        entities.add_tnt(tnt)
    }
}

fn run(steps: &[Step]) -> Checked {
    let mut entities = Entities::default();
    let mut list: Vec<(i32, Slot)> = Vec::new();
    let mut waiting: Option<VecDeque<i32>> = None;
    // Those that left since the pass began, whose slots still have to answer.
    let mut gone: Vec<(i32, Slot)> = Vec::new();
    let mut last_gone = None;
    let mut last_id = 0;
    for (at, &step) in steps.iter().enumerate() {
        match step {
            Step::Turn => {
                let queue = waiting.get_or_insert_with(|| {
                    entities.begin_pass();
                    list.iter().map(|&(id, _)| id).collect()
                });
                let turn = entities.next_turn().map(|slot| entities.identity(slot).0);
                let expected = queue.pop_front();
                if turn != expected {
                    return Err(format!("step {at}: {turn:?} went, not {expected:?}"));
                }
                if turn.is_none() {
                    entities.end_pass();
                    waiting = None;
                    gone.clear();
                }
            }
            Step::Join { stand } => {
                last_id += 1;
                list.push((last_id, add(&mut entities, last_id, stand)));
            }
            Step::Leave { first, every } => {
                let leave: Vec<_> = list.iter().copied().skip(first).step_by(every).collect();
                let left = entities.remove_where(|_, slot| leave.iter().any(|l| l.1 == slot));
                if left != leave.iter().map(|l| l.0).collect::<Vec<_>>() {
                    return Err(format!("step {at}: {left:?} left, not {leave:?}"));
                }
                list.retain(|one| !leave.contains(one));
                if let Some(queue) = &mut waiting {
                    queue.retain(|id| !left.contains(id));
                    gone.extend(&leave);
                }
                last_gone = left.last().copied().or(last_gone);
            }
            Step::Return => {
                if let Some(id) = last_gone.take() {
                    list.push((id, add(&mut entities, id, id % 2 == 0)));
                }
            }
        }
        if !entities.all_slots().eq(list.iter().map(|l| l.1)) {
            return Err(format!("step {at}: the list isn't {list:?}"));
        }
        for &(id, slot) in &list {
            if entities.by_id(id) != Some(slot) || entities.removed(slot) || entities.has_left(slot)
            {
                return Err(format!("step {at}: {id} isn't there"));
            }
        }
        for &(id, slot) in &gone {
            if entities.identity(slot).0 != id || !entities.removed(slot) {
                return Err(format!("step {at}: {id} doesn't answer as gone"));
            }
        }
    }
    Ok(())
}

#[test]
fn a_pass_matches_a_queue_whoever_comes_and_goes() {
    compare(0..2_000, draw, |_| Vec::new(), run);
}

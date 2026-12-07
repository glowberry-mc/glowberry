//! The three stepped terraces, entrance and foundations shared by all monuments.

use super::{B, D, L, P, SeaFrame};
use crate::World;

pub(super) fn build(site: &mut SeaFrame<'_, impl World>) {
    let sea = site.world.sea_level();
    site.flood([0, 0, 0], [58, sea.max(64) - site.base_y(), 58]);

    for x in [0, 33] {
        front_wing(site, x);
    }
    entrance(site);
    spire(site);
    for tier in 0..3 {
        terrace(site, tier);
    }

    for x in 0..7 {
        for z in 0..7 {
            if (x != 0 && x != 6 && z != 0 && z != 6) || (x == 3 && z == 0) {
                continue;
            }
            let (x, z) = (9 * x, 9 * z);
            site.fill([x, 0, z], [x + 3, 0, z + 3], B);
            for x in x..x + 4 {
                for z in z..z + 4 {
                    site.support([x, -1, z]);
                }
            }
        }
    }
    for step in 1..=5 {
        let low = -step;
        let high = 57 + step;
        let y = 2 * (step - 1);
        for x in [low, high] {
            site.flood([x, y, low], [x, 23, high]);
        }
        for z in [low, high] {
            site.flood([low + 1, y, z], [high - 1, 23, z]);
        }
    }
}

fn front_wing(site: &mut SeaFrame<'_, impl World>, x: i32) {
    site.fill([x, 0, 0], [x + 24, 0, 20], P);
    for step in 0..4 {
        for (inset, high, front) in [(step, step + 1, step), (step + 7, step + 5, step + 7)] {
            let lo = x + inset;
            let hi = x + 24 - inset;
            site.fill([lo, high, front], [hi, high, front], B);
            for side in [lo, hi] {
                site.fill([side, high, front + 1], [side, high, 20], B);
            }
        }
    }

    for (lo, hi) in [(4, 6), (18, 20)] {
        site.fill([x + lo, 4, 4], [x + hi, 4, 20], P);
    }
    site.fill([x + 7, 4, 4], [x + 17, 4, 6], P);
    site.fill([x + 11, 8, 11], [x + 13, 8, 20], P);
    for z in (12..=18).step_by(3) {
        site.set([x + 12, 9, z], B);
    }
    let (outer, inner) = if x == 0 { (5, 19) } else { (19, 5) };
    for z in (5..=20).step_by(3) {
        site.set([x + outer, 5, z], B);
    }
    for z in (7..=19).step_by(3) {
        site.set([x + inner, 5, z], B);
    }
    let trim = if x == 0 { 8 } else { 7 };
    for inset in (trim..=trim + 9).step_by(3).chain([inner]) {
        site.set([x + inset, 5, 5], B);
    }
    site.fill([x + 11, 1, 12], [x + 13, 7, 12], P);
    site.fill([x + 12, 1, 11], [x + 12, 7, 13], P);
}

fn entrance(site: &mut SeaFrame<'_, impl World>) {
    for z in [5, 9, 13, 17] {
        for (post, overhang, shoulder, lamp) in [(24, 22, 25, 26), (33, 35, 32, 31)] {
            site.fill([post, 2, z], [post, 4, z], B);
            site.fill([post.min(overhang), 4, z], [post.max(overhang), 4, z], B);
            site.set([shoulder, 5, z], B);
            site.set([lamp, 5, z], L);
            site.set([lamp, 6, z], B);
        }
        site.fill([27, 6, z], [30, 6, z], P);
    }

    for (y, inset) in [
        (0, 15),
        (4, 21),
        (5, 17),
        (6, 16),
        (7, 15),
        (8, 15),
        (9, 15),
        (10, 16),
        (11, 17),
        (12, 21),
    ] {
        site.fill([inset, y, 21], [57 - inset, y, 21], P);
    }
    for y in 2..=3 {
        let (edge, inner) = (25 - y, 23 + y);
        site.fill([edge, y, 21], [inner, y, 21], P);
        site.fill([57 - inner, y, 21], [57 - edge, y, 21], P);
    }
    site.fill([28, 4, 20], [29, 4, 21], B);
    for (base, first_y, last_y, state) in [
        (25, 1, 3, B),
        (28, 6, 12, D),
        (28, 9, 12, D),
        (28, 12, 12, D),
    ] {
        for y in first_y..=last_y {
            let x = if state == B {
                base + y - first_y
            } else {
                base - (y - first_y)
            };
            site.set([x, y, 21], state);
            site.set([57 - x, y, 21], state);
        }
    }
    for x in [18, 20, 22, 35, 37, 39] {
        site.fill([x, 8, 21], [x, 9, 21], D);
    }
}

fn spire(site: &mut SeaFrame<'_, impl World>) {
    site.fill([21, 0, 22], [36, 0, 36], P);
    for lo in 21..=24 {
        let hi = 57 - lo;
        site.rim([lo, lo - 8, lo], [hi, lo - 8, hi], B);
    }
    site.fill([25, 16, 25], [32, 16, 32], P);
    for (edge, shoulder, tip) in [(25, 26, 27), (32, 31, 30)] {
        for (z_edge, z_shoulder, z_tip) in [(25, 26, 27), (32, 31, 30)] {
            site.fill([edge, 17, z_edge], [edge, 19, z_edge], B);
            site.set([shoulder, 20, z_shoulder], B);
            site.set([tip, 20, z_tip], L);
            site.set([tip, 21, z_tip], B);
        }
    }
    for side in [27, 30] {
        site.fill([side, 21, 28], [side, 21, 29], P);
        site.fill([28, 21, side], [29, 21, side], P);
    }
}

fn terrace(site: &mut SeaFrame<'_, impl World>, tier: i32) {
    let inset = tier * 7;
    let deck = (tier + 1) * 4;
    let rear = [57, 50, 43][tier as usize];

    for side in [false, true] {
        let x = |x| if side { 57 - x } else { x };
        let mut strip = |a, b, y, first_z, last_z, state| {
            let (a, b): (i32, i32) = (x(a), x(b));
            site.fill([a.min(b), y, first_z], [a.max(b), y, last_z], state);
        };
        strip(inset, inset + 6, 0, 21, rear, P);
        strip(
            inset + 4,
            inset + 6,
            deck,
            21,
            [53, 53, 39][tier as usize],
            P,
        );
        for step in 0..4 {
            let end = [57 - step, 54, 43 - step][tier as usize];
            strip(inset + step, inset + step, deck - 3 + step, 21, end, B);
        }
        if tier == 2 {
            strip(18, 20, deck, 21, 21, B);
        }
        let (first, last) = [(23, 50), (21, 45), (23, 38)][tier as usize];
        for z in (first..=last).step_by(3) {
            strip(inset + 5, inset + 5, deck + 1, z, z, B);
        }
        if tier == 0 {
            strip(5, 5, 5, 52, 52, B);
            for y in 1..=3 {
                strip(4, 6, y, 52, 52, P);
                strip(5, 5, y, 51, 53, P);
            }
        }
    }
    site.fill([inset + 7, 0, rear - 6], [50 - inset, 0, rear], P);
    match tier {
        0 => {
            for step in 0..4 {
                let z = 57 - step;
                site.fill([step + 1, step + 1, z], [56 - step, step + 1, z], B);
            }
        }
        1 => {
            for x in (12..=45).step_by(3) {
                for z in [45, 52] {
                    site.set([x, 9, z], B);
                }
                if x != 27 && x % 6 == if x <= 24 { 0 } else { 3 } {
                    for (y, lo, hi) in [
                        (9, 47, 47),
                        (9, 50, 50),
                        (10, 45, 46),
                        (10, 51, 52),
                        (11, 47, 47),
                        (11, 50, 50),
                        (12, 48, 49),
                    ] {
                        site.fill([x, y, lo], [x, y, hi], B);
                    }
                }
            }
            for step in 0..4 {
                site.fill(
                    [8 + step, 5 + step, 54],
                    [49 - step, 5 + step, 54],
                    if step == 3 { B } else { P },
                );
            }
            site.fill([14, 8, 44], [43, 8, 53], P);
        }
        _ => {
            site.fill([21, 12, 37], [36, 12, 39], P);
            for step in 0..4 {
                site.fill(
                    [15 + step, 9 + step, 43 - step],
                    [42 - step, 9 + step, 43 - step],
                    B,
                );
            }
            for x in (21..=36).step_by(3) {
                site.set([x, 13, 38], B);
            }
        }
    }
}

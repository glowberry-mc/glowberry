//! The ring of waypoints round the End's fountain and the ways between them.

/// Where each waypoint stands. The first twelve go round outside the spikes,
/// the next eight between them and the last four close in.
const SPOTS: [(i16, i16); 24] = [
    (60, 0),
    (51, 29),
    (29, 51),
    (0, 60),
    (-30, 51),
    (-52, 29),
    (-60, 0),
    (-52, -30),
    (-30, -52),
    (0, -60),
    (29, -52),
    (51, -30),
    (40, 0),
    (28, 28),
    (0, 40),
    (-29, 28),
    (-40, 0),
    (-29, -29),
    (0, -40),
    (28, -29),
    (20, 0),
    (0, 20),
    (-20, 0),
    (0, -20),
];

/// Bit `b` of entry `a` is set where the dragon flies straight from `a` to `b`.
const LINKS: [u32; 24] = {
    const fn to(list: &[u8]) -> u32 {
        let mut bits = 0;
        let mut i = 0;
        while i < list.len() {
            bits |= 1 << list[i];
            i += 1;
        }
        bits
    }
    [
        to(&[1, 11, 12]),
        to(&[0, 2, 13]),
        to(&[1, 3, 13]),
        to(&[2, 4, 14]),
        to(&[3, 5, 15]),
        to(&[4, 6, 15]),
        to(&[5, 7, 16]),
        to(&[6, 8, 17]),
        to(&[7, 9, 17]),
        to(&[8, 10, 18]),
        to(&[9, 11, 19]),
        to(&[0, 10, 19]),
        to(&[0, 13, 19, 20]),
        to(&[1, 2, 12, 14, 20, 21]),
        to(&[3, 13, 15, 21]),
        to(&[4, 5, 14, 16, 21, 22]),
        to(&[6, 15, 17, 22]),
        to(&[7, 8, 16, 18, 22, 23]),
        to(&[9, 17, 19, 23]),
        to(&[10, 11, 12, 18, 20, 23]),
        to(&[12, 13, 19, 21, 22, 23]),
        to(&[13, 14, 15, 20, 22, 23]),
        to(&[15, 16, 17, 20, 21, 23]),
        to(&[17, 18, 19, 20, 21, 22]),
    ]
};

const MIDDLE: std::ops::Range<usize> = 12..20;

/// The waypoints at the heights the ground gave them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waypoints([i16; 24]);

impl Waypoints {
    /// `ground` is the first free height in a column.
    pub fn over(ground: impl Fn(i32, i32) -> i32) -> Self {
        Self(std::array::from_fn(|i| {
            let (x, z) = SPOTS[i];
            let clearance = if MIDDLE.contains(&i) { 15 } else { 5 };
            (ground(x.into(), z.into()) + clearance).max(73) as i16
        }))
    }

    #[cfg(test)]
    pub fn set(&mut self, node: usize, y: i32) {
        self.0[node] = y as i16;
    }

    pub fn at(&self, node: usize) -> [i32; 3] {
        let (x, z) = SPOTS[node];
        [x.into(), self.0[node].into(), z.into()]
    }

    /// The waypoint nearest to `pos`. With every crystal gone the dragon
    /// keeps inside the outer ring.
    pub fn nearest(&self, pos: [f64; 3], crystals: u32) -> usize {
        let pos = pos.map(|v| v.floor() as i32);
        (first(crystals)..24)
            .min_by_key(|&node| apart(self.at(node), pos))
            .unwrap()
    }

    /// The shortest way from one waypoint to another, without the first. A
    /// goal it can't get to gives the way to the reachable waypoint nearest to
    /// that, and `None` means it is there already.
    pub fn route(&self, from: usize, to: usize, crystals: u32) -> Option<Vec<[i32; 3]>> {
        let goal = self.at(to);
        let gap = |a, b| (apart(a, b) as f32).sqrt();
        let mut far = [f32::INFINITY; 24];
        let mut back = [from; 24];
        let mut open = 1_u32 << from;
        far[from] = 0.;
        while open != 0 {
            // Looking towards the goal first, and at the last of two that are
            // equal, settles which of two equal ways it takes.
            let hope = |node: usize| far[node] + gap(self.at(node), goal);
            let here = (0..24)
                .rev()
                .filter(|&node| open & (1 << node) != 0)
                .min_by(|&a, &b| hope(a).total_cmp(&hope(b)))
                .unwrap();
            if here == to {
                break;
            }
            open &= !(1 << here);
            for next in first(crystals)..24 {
                if LINKS[here] & (1 << next) == 0 {
                    continue;
                }
                let way = far[here] + gap(self.at(here), self.at(next));
                if way < far[next] {
                    far[next] = way;
                    back[next] = here;
                    open |= 1 << next;
                }
            }
        }
        let end = (0..24)
            .filter(|&node| far[node].is_finite())
            .min_by_key(|&node| apart(self.at(node), goal))?;
        let mut way = Vec::new();
        let mut node = end;
        while node != from {
            way.push(self.at(node));
            node = back[node];
        }
        way.reverse();
        (!way.is_empty()).then_some(way)
    }
}

fn first(crystals: u32) -> usize {
    if crystals == 0 { MIDDLE.start } else { 0 }
}

fn apart(a: [i32; 3], b: [i32; 3]) -> i64 {
    (0..3).map(|i| i64::from(a[i] - b[i]).pow(2)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Record with `tools/dragon-probe` in `routes` mode.
    #[test]
    fn routes_match_vanilla() {
        let Ok(folder) = std::env::var("GLOWBERRY_DRAGON_TRACE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{folder}/routes/routes.txt")).unwrap();
        let ground = |heights: &str| {
            let heights: Vec<i32> = heights
                .lines()
                .filter_map(|l| l.strip_prefix("ground "))
                .map(|l| l.split(' ').nth(1).unwrap().parse().unwrap())
                .collect();
            Waypoints::over(|x, z| {
                let node = SPOTS.iter().position(|&s| s == (x as i16, z as i16));
                heights[node.unwrap()]
            })
        };
        let (fight, loose) = text.split_once("loose").unwrap();
        let points = ground(fight);
        let raised = ground(loose);
        for line in loose.lines().filter_map(|l| l.strip_prefix("route ")) {
            let mut row = line.split(' ');
            let node: usize = row.next().unwrap().parse().unwrap();
            let at = raised.at(node).map(|v| v.to_string()).join(",");
            assert_eq!(row.next_back().unwrap(), at);
        }
        let mut crystals = 0;
        let mut checked = 0;
        for line in fight.lines() {
            let row: Vec<&str> = line.split(' ').collect();
            match row[..] {
                ["crystals" | "bare", count] => crystals = count.parse().unwrap(),
                ["route", from, to, ref way @ ..] => {
                    let route = points
                        .route(from.parse().unwrap(), to.parse().unwrap(), crystals)
                        .unwrap_or_default();
                    let ours: Vec<String> = route
                        .iter()
                        .map(|at| at.map(|v| v.to_string()).join(","))
                        .collect();
                    let theirs = &way[1..];
                    assert_eq!(ours, theirs, "{line} with {crystals} crystals");
                    checked += 1;
                }
                ["closest", x, y, z, node] => {
                    let pos = [x, y, z].map(|v| v.parse().unwrap());
                    let nearest = points.nearest(pos, crystals);
                    assert_eq!(nearest, node.parse::<usize>().unwrap(), "{line}");
                }
                _ => {}
            }
        }
        assert_eq!(checked, 2 * 24 * 24);
    }
}

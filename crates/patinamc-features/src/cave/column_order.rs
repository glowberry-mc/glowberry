//! The order of the ground positions when a vegetation patch plants them.

type Column = ([i32; 3], usize);

fn hash([x, y, z]: [i32; 3]) -> i32 {
    let hash = (y.wrapping_add(z.wrapping_mul(31)))
        .wrapping_mul(31)
        .wrapping_add(x) as u32;
    (hash ^ (hash >> 16)) as i32
}

fn bucket(position: [i32; 3], capacity: usize) -> usize {
    hash(position) as usize & (capacity - 1)
}

pub(super) fn order_columns(columns: &mut [Column]) {
    // Most tables only have short chains. Counting them avoids allocating
    // buckets or moving positions on each resize.
    let limit = (columns.len() * 4).div_ceil(3).next_power_of_two().max(64);
    let mut inline = [0u8; 512];
    let mut overflow;
    let counts = if limit <= inline.len() {
        &mut inline[..limit]
    } else {
        overflow = vec![0; limit];
        &mut overflow
    };
    let mut capacity = 16;
    for (index, &(position, _)) in columns.iter().enumerate() {
        let count = &mut counts[bucket(position, capacity)];
        *count += 1;
        let crowded = *count > 8;
        if crowded && capacity >= 64 {
            order_tree_columns(columns);
            return;
        }
        if crowded || index + 1 > capacity * 3 / 4 {
            capacity *= 2;
            counts[..capacity].fill(0);
            for &(position, _) in &columns[..=index] {
                counts[bucket(position, capacity)] += 1;
            }
        }
    }
    columns
        .sort_unstable_by_key(|&(position, scan_order)| (bucket(position, capacity), scan_order));
}

#[derive(Default)]
struct Bin {
    entries: Vec<usize>,
    root: Option<usize>,
}

struct Node {
    hash: i32,
    parent: Option<usize>,
    children: [Option<usize>; 2],
    red: bool,
}

fn order_tree_columns(columns: &mut [Column]) {
    // A long chain becomes a red-black tree. Its linked traversal puts
    // the root first and inserts new entries immediately after their parent.
    let mut bins: Vec<_> = (0..16).map(|_| Bin::default()).collect();
    let mut nodes = Vec::with_capacity(columns.len());
    let mut order = Vec::with_capacity(columns.len());
    for (index, &(position, _)) in columns.iter().enumerate() {
        let capacity = bins.len();
        let bin = &mut bins[bucket(position, capacity)];
        nodes.push(Node {
            hash: hash(position),
            parent: None,
            children: [None; 2],
            red: false,
        });
        let mut grow = index + 1 > capacity * 3 / 4;
        if let Some(root) = bin.root {
            let (root, parent) = insert_node(&mut nodes, root, index);
            let at = bin
                .entries
                .iter()
                .position(|&entry| entry == parent)
                .unwrap();
            bin.entries.insert(at + 1, index);
            bin.set_root(root);
        } else {
            bin.entries.push(index);
            if bin.entries.len() > 8 {
                if capacity < 64 {
                    grow = true;
                } else {
                    bin.make_tree(&mut nodes);
                }
            }
        }
        if grow {
            let mut enlarged: Vec<_> = (0..capacity * 2).map(|_| Bin::default()).collect();
            for (at, bin) in bins.into_iter().enumerate() {
                let Bin { entries, root } = bin;
                for entry in entries {
                    let high = nodes[entry].hash as usize & capacity;
                    enlarged[at + high].entries.push(entry);
                }
                let split =
                    !enlarged[at].entries.is_empty() && !enlarged[at + capacity].entries.is_empty();
                if root.is_some() {
                    for side in [at, at + capacity] {
                        if enlarged[side].entries.len() > 6 {
                            if split {
                                enlarged[side].make_tree(&mut nodes);
                            } else {
                                enlarged[side].root = root;
                            }
                        }
                    }
                }
            }
            bins = enlarged;
        }
    }
    order.extend(
        bins.iter()
            .flat_map(|bin| bin.entries.iter().map(|&i| columns[i])),
    );
    columns.copy_from_slice(&order);
}

impl Bin {
    fn make_tree(&mut self, nodes: &mut [Node]) {
        let (&first, rest) = self.entries.split_first().unwrap();
        nodes[first].parent = None;
        nodes[first].children = [None; 2];
        nodes[first].red = false;
        let root = rest
            .iter()
            .fold(first, |root, &entry| insert_node(nodes, root, entry).0);
        self.set_root(root);
    }

    fn set_root(&mut self, root: usize) {
        let at = self
            .entries
            .iter()
            .position(|&entry| entry == root)
            .unwrap();
        self.entries[..=at].rotate_right(1);
        self.root = Some(root);
    }
}

fn insert_node(nodes: &mut [Node], mut root: usize, entry: usize) -> (usize, usize) {
    let mut parent = root;
    loop {
        let side = usize::from(nodes[entry].hash > nodes[parent].hash);
        if let Some(next) = nodes[parent].children[side] {
            parent = next;
        } else {
            nodes[entry].parent = Some(parent);
            nodes[entry].children = [None; 2];
            nodes[entry].red = true;
            nodes[parent].children[side] = Some(entry);
            break;
        }
    }

    let mut child = entry;
    while let Some(mut near) = nodes[child].parent {
        if !nodes[near].red {
            break;
        }
        let far = nodes[near].parent.unwrap();
        let outer = side_of(nodes, far, near);
        if let Some(sibling) = nodes[far].children[1 - outer]
            && nodes[sibling].red
        {
            nodes[near].red = false;
            nodes[sibling].red = false;
            nodes[far].red = true;
            child = far;
            continue;
        }
        if side_of(nodes, near, child) != outer {
            rotate(nodes, &mut root, near, 1 - outer);
            near = child;
        }
        nodes[near].red = false;
        nodes[far].red = true;
        rotate(nodes, &mut root, far, outer);
        break;
    }
    nodes[root].red = false;
    (root, parent)
}

fn side_of(nodes: &[Node], parent: usize, child: usize) -> usize {
    usize::from(nodes[parent].children[1] == Some(child))
}

fn rotate(nodes: &mut [Node], root: &mut usize, pivot: usize, side: usize) {
    let raised = nodes[pivot].children[side].unwrap();
    let parent = nodes[pivot].parent;
    let moved = nodes[raised].children[1 - side];
    nodes[pivot].children[side] = moved;
    if let Some(child) = moved {
        nodes[child].parent = Some(pivot);
    }
    if let Some(parent) = parent {
        let original_side = side_of(nodes, parent, pivot);
        nodes[parent].children[original_side] = Some(raised);
    } else {
        *root = raised;
    }
    nodes[raised].parent = parent;
    nodes[raised].children[1 - side] = Some(pivot);
    nodes[pivot].parent = Some(raised);
}

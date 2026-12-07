//! Bending trunks and scattered foliage, as traced on rooted azaleas.

use super::{Attachment, Growth, HORIZONTAL, Tree};

    growth: &mut Growth<'_, L>,
    random: &mut FeatureRandom,
    tree: &Tree,
    [mut x, y, mut z]: [i32; 3],
    height: i32,
    bend: &IntProvider,
    min_leaf_height: i32,
) -> Vec<Attachment> {
    let [dx, dz] = HORIZONTAL[random.below(4) as usize];
    growth.soil(random, tree, [x, y - 1, z]);
    let mut attachments = Vec::new();
    let attachment = |pos| Attachment {
        pos,
        radius_offset: 0,
        double: false,
    };
    for dy in 0..height {
        let early_bend = random.below(2) == 0;
        if dy >= height - 1 || early_bend && dy >= height - 2 {
            x += dx;
            z += dz;
        }
        let pos = [x, y + dy, z];
        growth.log(random, tree, pos, None);
        if dy >= min_leaf_height {
            attachments.push(attachment(pos));
        }
    }
    for _ in 0..=bend.sample(random) {
        let pos = [x, y + height, z];
        growth.log(random, tree, pos, None);
        attachments.push(attachment(pos));
        x += dx;
        z += dz;
    }
    attachments
}

    growth: &mut Growth<'_, L>,
    random: &mut FeatureRandom,
    tree: &Tree,
    [x, y, z]: [i32; 3],
    radius: i32,
    height: i32,
    attempts: i32,
) {
    for _ in 0..attempts {
        let dx = random.below(radius) - random.below(radius);
        let dy = random.below(height) - random.below(height);
        let dz = random.below(radius) - random.below(radius);
        growth.leaf(random, tree, [x + dx, y + dy, z + dz]);
    }
}

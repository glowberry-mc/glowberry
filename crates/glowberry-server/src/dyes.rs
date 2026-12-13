use glowberry_protocol::item::{
    Component, ComponentType, ComponentValue as Value, ItemStack, dye_id,
};

pub fn colour(stack: &ItemStack) -> Option<usize> {
    let ty = ComponentType::from_name("minecraft:dye")?;
    match stack.patch().and_then(|p| p.get(ty)) {
        Some(Some(Component::Other(Value::VarInt(id)))) if (0..16).contains(id) => {
            Some(*id as usize)
        }
        Some(_) => None,
        None => Some(dye_id(stack.item().dye()?)? as usize),
    }
}

/// Colour values for item dyeing, indexed by vanilla dye id.
pub const DYES: [u32; 16] = [
    0xF9FFFE, 0xF9801D, 0xC74EBD, 0x3AB3DA, 0xFED83D, 0x80C71F, 0xF38BAA, 0x474F52, 0x9D9D97,
    0x169C9C, 0x8932B8, 0x3C44AA, 0x835432, 0x5E7C16, 0xB02E26, 0x1D1D21,
];

/// Mixes dye colours as a dyed item does: the average colour, brightened
/// back to the average of each colour's brightest channel.
pub fn mix(dyes: &[u32]) -> i32 {
    let channels = |rgb: u32| [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff].map(|c| c as i32);
    let mut total = [0; 3];
    let mut intensity = 0;
    for &dye in dyes {
        let rgb = channels(dye);
        intensity += rgb.iter().copied().max().unwrap_or(0);
        for (sum, channel) in total.iter_mut().zip(rgb) {
            *sum += channel;
        }
    }
    let count = dyes.len() as i32;
    let average = total.map(|sum| sum / count);
    let average_intensity = intensity as f32 / count as f32;
    let result_intensity = average.iter().copied().max().unwrap_or(0) as f32;
    let [r, g, b] =
        average.map(|channel| (channel as f32 * average_intensity / result_intensity) as i32);
    (r << 16) | (g << 8) | b
}

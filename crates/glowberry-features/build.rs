//! Writes the quarter-wave sine table used by world generation.

use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

fn main() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_sine_table(&out_dir.join("sine_table.rs"));

    // The features image's key: its baker and layout.
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .watch("src/bake")
        .emit();
}

/// Emits a quarter-wave sine table (16,385 `f32` entries, 64 KiB in rodata)
/// covering Minecraft's 65,536-step quantised trig without calling `libm`.
fn write_sine_table(out_path: &Path) {
    let mut code = String::with_capacity(16_385 * 14 + 128);
    code.push_str("static QUARTER_SINE: [f32; 16385] = [\n");
    for i in 0..=16_384u32 {
        let bits = ((f64::from(i) * std::f64::consts::TAU / 65536.0).sin() as f32).to_bits();
        writeln!(code, "    f32::from_bits(0x{bits:08x}),").unwrap();
    }
    code.push_str("];\n");
    fs::write(out_path, code).unwrap();
}

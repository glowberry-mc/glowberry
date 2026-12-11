//! Fingerprint the structures image format and its baker.

fn main() {
    glowberry_bake::build::Fingerprint::new()
        .watch("src/bake.rs")
        .watch("src/bake/")
        .watch("src/definition.rs")
        .watch("../glowberry-features/src/block.rs")
        .emit();
}

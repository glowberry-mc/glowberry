fn main() {
    glowberry_bake::build::Fingerprint::new()
        .watch("src")
        .watch("Extract.java")
        .watch("Cargo.toml")
        .emit();
}

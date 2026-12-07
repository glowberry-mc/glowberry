use wasmtime::Config;

pub const MAX_WASM_BYTES: usize = 1024 * 1024;
pub const MAX_COMPILED_BYTES: u64 = 16 * 1024 * 1024;

pub fn config() -> wasmtime::Result<Config> {
    let mut config = Config::new();
    // An explicit target gives cached code the baseline CPU features.
    config.target(&target_lexicon::HOST.to_string())?;
    config
        .consume_fuel(true)
        .max_wasm_stack(256 * 1024)
        .wasm_memory64(false)
        .wasm_multi_memory(false);
    Ok(config)
}

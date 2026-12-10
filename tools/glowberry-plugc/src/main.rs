//! Reads core WebAssembly from stdin and writes a native Wasmtime artifact to stdout.

mod engine;

use std::io::{self, Read, Write};
use std::process::ExitCode;

fn compile() -> Result<(), Box<dyn std::error::Error>> {
    let mut wasm = Vec::new();
    io::stdin()
        .take(engine::MAX_WASM_BYTES as u64 + 1)
        .read_to_end(&mut wasm)?;
    if wasm.len() > engine::MAX_WASM_BYTES {
        return Err("WebAssembly module exceeds 1 MiB".into());
    }
    let compiled = wasmtime::Engine::new(&engine::config()?)?.precompile_module(&wasm)?;
    if compiled.len() as u64 > engine::MAX_COMPILED_BYTES {
        return Err("compiled WebAssembly module exceeds 16 MiB".into());
    }
    io::stdout().lock().write_all(&compiled)?;
    Ok(())
}

fn main() -> ExitCode {
    match compile() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("glowberry-plugc: {error:#}");
            ExitCode::FAILURE
        }
    }
}

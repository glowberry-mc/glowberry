//! Handing freed heap back to the operating system.

/// Reduces fragmentation when worldgen scratch and chunk data share an arena.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
pub fn configure_allocator() {
    use std::ffi::c_int;

    const M_TRIM_THRESHOLD: c_int = -1;
    const M_TOP_PAD: c_int = -2;
    const M_MMAP_THRESHOLD: c_int = -3;
    const M_ARENA_MAX: c_int = -8;
    unsafe extern "C" {
        fn mallopt(parameter: c_int, value: c_int) -> c_int;
    }

    // SAFETY: mallopt takes only integer parameters. We call it before
    // starting the game, network and worldgen threads.
    unsafe {
        mallopt(M_ARENA_MAX, 2);
        mallopt(M_MMAP_THRESHOLD, 16 * 1024);
        mallopt(M_TRIM_THRESHOLD, 16 * 1024);
        mallopt(M_TOP_PAD, 0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
#[cfg(not(target_arch = "wasm32"))]
pub fn configure_allocator() {}

/// Returns free heap pages to the OS.
///
/// glibc keeps freed memory resident in its arenas, so a burst of large
/// short-lived allocations (building the terrain generator, a worldgen
/// worker's scratch) stays in RSS after it is freed. Trimming walks every
/// arena, so it can run from any thread. It costs a few milliseconds, so
/// call it after a burst, not on a hot path.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)]
pub fn trim() {
    unsafe extern "C" {
        /// glibc's `malloc_trim(size_t pad)`; returns 1 if it released anything.
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: malloc_trim takes no pointers and is thread safe; it only takes
    // each arena's lock while it releases that arena's free pages.
    unsafe {
        malloc_trim(0);
    }
}

/// Other allocators return memory on their own, or have no equivalent.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim() {}

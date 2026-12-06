//! Handing freed heap back to the operating system.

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

#[cfg(all(unix, not(target_arch = "wasm32")))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Single-arena jemalloc configuration for the native Unix server binary.
/// A short 500 ms dirty decay and tiny 1 KiB tcache avoid madvise page-fault
/// storms during worldgen and chunk loads, while `purge_jemalloc` flushes
/// dirty extents immediately when idle.
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[allow(unsafe_code)]
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static MALLOC_CONF: &std::ffi::c_char = {
    const CONF: &std::ffi::CStr = c"narenas:1,dirty_decay_ms:500,muzzy_decay_ms:0,tcache:true,tcache_max:1024,thp:never,metadata_thp:disabled";
    // SAFETY: `CONF` is a non-empty static NUL-terminated C string, so its first
    // byte has `'static` lifetime and matches jemalloc's `const char *malloc_conf`.
    unsafe { &*CONF.as_ptr() }
};

#[cfg(all(unix, not(target_arch = "wasm32")))]
#[allow(unsafe_code)]
fn purge_jemalloc() {
    unsafe extern "C" {
        fn _rjem_mallctl(
            name: *const std::ffi::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> std::ffi::c_int;
    }
    // SAFETY: both mallctl names are static NUL-terminated C strings that take
    // no input or output buffers (`null_mut()`, `0`).
    unsafe {
        _rjem_mallctl(
            c"thread.tcache.flush".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
        _rjem_mallctl(
            c"arena.0.purge".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
    }
}

/// Runs before jemalloc's own `.init_array` constructor so `THP=always` Linux
/// kernels do not promote jemalloc's initial 2 MiB extents or `.bss` radix tree
/// into resident anonymous huge pages.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
#[used]
#[unsafe(link_section = ".init_array.00101")]
static DISABLE_THP_BEFORE_MAIN: extern "C" fn() = {
    extern "C" fn disable_thp() {
        const PR_SET_THP_DISABLE: std::ffi::c_int = 41;
        unsafe extern "C" {
            fn prctl(
                option: std::ffi::c_int,
                arg2: usize,
                arg3: usize,
                arg4: usize,
                arg5: usize,
            ) -> std::ffi::c_int;
        }
        // SAFETY: scalar-only syscall executed single-threaded before main.
        unsafe {
            prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0);
        }
    }
    disable_thp
};

fn main() -> std::process::ExitCode {
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    glowberry_server::set_trim_hook(purge_jemalloc);
    glowberry_server::launch(&[], None)
}

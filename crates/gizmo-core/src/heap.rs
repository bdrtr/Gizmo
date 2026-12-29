//! The C library's heap, told how a game uses it.

/// Has a large block go back to the system when it is freed. Called by the engine's hosts as they start;
/// more than once is as once. Only glibc (Linux) needs it, elsewhere it does nothing.
///
/// glibc gives large blocks a mapping of their own, and freeing one returns it whole. But it moves the
/// bar of "large" up to the largest it has seen freed, as far as 32 MiB: one chapter's models loaded and
/// let go, and the next chapter's are cut out of heaps, one per loading thread, that never shrink again
/// for what small block is left at their end. A game that kept nothing grew by 130 % over eight chapters
/// (Dipkent, 306 to 702 MB, 2026-12-29); with the bar held where it starts, by 29 %, and with [`trim`]
/// by 14 %, and it went on: 240 to 301 MB over sixteen. Those were the heaps themselves, up to eight for
/// each core, every one keeping its own small blocks and the holes between them; so there are two. With
/// that, and a trim when a model is released, it settles 9 to 14 % up at the sixth and stays there for the
/// next eighteen.
pub fn return_large_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn mallopt(param: core::ffi::c_int, value: core::ffi::c_int) -> core::ffi::c_int;
        }
        /// `malloc.h`: the size from which a block has a mapping of its own.
        const M_MMAP_THRESHOLD: core::ffi::c_int = -3;
        /// `malloc.h`: how many heaps the threads share.
        const M_ARENA_MAX: core::ffi::c_int = -8;
        // SAFETY: glibc's own function, declared as `malloc.h` has it; it takes two numbers, may be called
        // at any time from any thread, and on a number it does not take returns 0 and changes nothing.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 128 * 1024);
            mallopt(M_ARENA_MAX, 2);
        }
    }
}

/// Gives what the heaps hold and nobody uses back to the system: for a thread that has just loaded
/// something large. It takes milliseconds, and other threads that allocate meanwhile may wait for it.
/// Only glibc (Linux) needs it, elsewhere it does nothing.
///
/// A loading thread has a heap of its own, and what it leaves there between the small blocks that live on
/// is not used by the next one, which gets another: the same eight chapters still grew by 29 % with every
/// large block returned.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> core::ffi::c_int;
        }
        // SAFETY: glibc's own function, declared as `malloc.h` has it; it takes a number, may be called at
        // any time from any thread, and touches free memory only.
        unsafe {
            malloc_trim(0);
        }
    }
}

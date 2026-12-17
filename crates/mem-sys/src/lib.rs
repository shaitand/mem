// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The one call into the operating system that the memory program needs
//! and the standard library does not offer (SPEC.md section 22.3).
//!
//! A client that finds no store process starts one and leaves it running.
//! On Windows a new process is given every handle of its parent that is
//! marked as inheritable, and the handles a program was started with (its
//! standard input, output and error) are so marked. A store process
//! started by a hook would then hold the hook's output pipe open for as
//! long as it lives, and whoever reads that pipe would wait for it.
//! [`keep_standard_handles`] takes the mark off, so that the store process
//! gets none of them. Elsewhere there is nothing to do: the standard
//! library gives a new process only the three handles it is told to.

/// Marks this process's standard input, output and error so that
/// processes it starts from now on do not get them. The process itself
/// goes on using them as before. Does nothing where it is not needed, and
/// nothing for a handle the process does not have.
pub fn keep_standard_handles() {
    imp::keep_standard_handles();
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    /// The flag that says a handle is given to new processes.
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    #[allow(unsafe_code)]
    unsafe extern "system" {
        /// `SetHandleInformation` of the Windows API: changes the flags of
        /// a handle that are named in `mask` to those in `flags`.
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }

    pub(crate) fn keep_standard_handles() {
        let handles = [
            std::io::stdin().as_raw_handle(),
            std::io::stdout().as_raw_handle(),
            std::io::stderr().as_raw_handle(),
        ];
        for handle in handles {
            if handle.is_null() {
                continue;
            }
            // SAFETY: the call reads no memory through its arguments. It is
            // given a handle value and two flag words, and changes one
            // flag of that handle in this process's own handle table. A
            // value that is not a handle makes it fail and change nothing;
            // the failure is ignored, because the worst it leaves is what
            // was there before.
            #[allow(unsafe_code)]
            unsafe {
                SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(crate) fn keep_standard_handles() {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn r22_3_the_standard_handles_still_work_after_the_call() {
        super::keep_standard_handles();
        super::keep_standard_handles();
        println!("still printing");
        eprintln!("still printing");
    }
}

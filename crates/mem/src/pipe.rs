// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The local pipe between the store process and its clients (SPEC.md
//! section 22.3): one that only the same user can open.
//!
//! On Windows it is a named pipe whose name is made from the store's
//! folder and whose security descriptor grants access to its owner alone.
//! Elsewhere it is a socket file inside the store's folder, and the folder
//! is made searchable by its owner alone, so no other user can reach the
//! file.

use interprocess::local_socket::{ListenerOptions, Stream, prelude::*};
use std::io;
use std::path::Path;

/// The listening end.
pub type Listener = interprocess::local_socket::Listener;

/// 64-bit FNV-1a of a text.
fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The folder as one text that is the same for every process that names
/// it: absolute where it can be made so, with one kind of separator, and
/// in lower case on Windows.
fn folder_key(folder: &Path) -> String {
    let absolute = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let text = absolute.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/').to_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// The name of the pipe of the store in a folder, for messages.
pub fn name_of(folder: &Path) -> String {
    if cfg!(windows) {
        format!("mem-{:016x}", fnv(&folder_key(folder)))
    } else {
        folder.join("mem.sock").to_string_lossy().into_owned()
    }
}

#[cfg(windows)]
fn pipe_name(folder: &Path) -> io::Result<interprocess::local_socket::Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    name_of(folder).to_ns_name::<GenericNamespaced>()
}

#[cfg(not(windows))]
fn pipe_name(folder: &Path) -> io::Result<interprocess::local_socket::Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    name_of(folder).to_fs_name::<GenericFilePath>()
}

/// Access for the owner of the pipe and for nobody else: a protected
/// access list with one entry, all access to "owner rights".
#[cfg(windows)]
const OWNER_ONLY: &str = "D:P(A;;GA;;;OW)";

/// Starts listening for the store in a folder. The store process calls it
/// once it holds the store, so a name left by a dead process is taken
/// over.
#[cfg(windows)]
pub fn listen(folder: &Path) -> io::Result<Listener> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    let text = widestring::U16CString::from_str(OWNER_ONLY)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let descriptor = SecurityDescriptor::deserialize(&text)?;
    ListenerOptions::new()
        .name(pipe_name(folder)?)
        .security_descriptor(descriptor)
        .create_sync()
}

/// Starts listening for the store in a folder. The store process calls it
/// once it holds the store, so a socket file left by a dead process is
/// taken over.
#[cfg(not(windows))]
pub fn listen(folder: &Path) -> io::Result<Listener> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    ListenerOptions::new()
        .name(pipe_name(folder)?)
        .try_overwrite(true)
        .create_sync()
}

/// Connects to the store process of a folder. Fails at once when none is
/// listening.
pub fn connect(folder: &Path) -> io::Result<Stream> {
    Stream::connect(pipe_name(folder)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r22_3_the_name_of_the_pipe_depends_only_on_the_folder() {
        let a = name_of(Path::new("some/folder"));
        assert_eq!(a, name_of(Path::new("some/folder/")));
        assert_ne!(a, name_of(Path::new("some/other")));
        assert_eq!(fnv(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv("a"), 0xaf63_dc4c_8601_ec8c);
    }
}

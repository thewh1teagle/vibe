//! How much room a drive has left, asked before a large file is written to it.

use std::path::Path;

/// Bytes this user can still write to the drive holding `dir`, or `None` when the system does not
/// say; then nothing should be refused on its account.
pub fn free_space(dir: &Path) -> Option<u64> {
    let free = free_now(dir)?;
    // Finder counts what macOS removes by itself when a file needs the room (snapshots, caches);
    // the file system does not, and would have the user free space they can see they have.
    #[cfg(target_os = "macos")]
    let free = free.max(space_after_purge(dir).unwrap_or(0));
    Some(free)
}

/// Bytes free at this moment, without what macOS could still remove: the number that counts once a
/// write has failed for lack of room.
pub fn free_now(dir: &Path) -> Option<u64> {
    fs4::available_space(dir)
        .inspect_err(|error| tracing::debug!("could not read the free space of {}: {error}", dir.display()))
        .ok()
}

#[cfg(target_os = "macos")]
fn space_after_purge(dir: &Path) -> Option<u64> {
    use objc2_foundation::{NSNumber, NSString, NSURLVolumeAvailableCapacityForImportantUsageKey, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(dir.to_str()?));
    let mut value = None;
    // SAFETY: Foundation fills `value` with an object it owns for us; its class is checked below.
    unsafe { url.getResourceValue_forKey_error(&mut value, NSURLVolumeAvailableCapacityForImportantUsageKey) }.ok()?;
    let bytes = value?.downcast::<NSNumber>().ok()?.longLongValue();
    u64::try_from(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_folder_has_a_size_and_a_missing_one_does_not() {
        assert!(free_space(&std::env::temp_dir()).is_some_and(|bytes| bytes > 0));
        assert_eq!(free_space(Path::new("/no/such/folder/anywhere")), None);
    }
}

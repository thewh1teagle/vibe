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
    let stats = fs4::statvfs(dir)
        .inspect_err(|error| tracing::debug!("could not read the free space of {}: {error}", dir.display()))
        .ok()?;
    known_free(stats.total_space(), stats.available_space())
}

/// Some network and FUSE mounts answer the query with zeros instead of an error. A drive of no
/// size at all did not say how much is free.
fn known_free(total: u64, available: u64) -> Option<u64> {
    (total > 0).then_some(available)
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

    #[test]
    fn a_drive_that_reports_no_size_is_unknown_and_a_full_one_is_full() {
        assert_eq!(known_free(0, 0), None);
        assert_eq!(known_free(8_000_000, 0), Some(0));
    }
}

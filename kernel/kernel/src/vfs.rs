use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::ahci::AhciDisk;
use crate::fat32::Fat32;

pub const MAX_NAME_BYTES: usize = 765;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Includes write-capable filesystem outcomes for the planned VFS service layer.
pub enum FsError {
    InvalidPath,
    NotFound,
    NotDirectory,
    IsDirectory,
    ReadOnly,
    AlreadyExists,
    DirectoryNotEmpty,
    NameTooLong,
    OutOfSpace,
    FileTooLarge,
    CorruptFilesystem,
    Unsupported,
    IoError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
}

#[derive(Clone, Copy, Debug)]
pub struct Metadata {
    pub kind: NodeKind,
    pub size: u64,
    pub read_only: bool,
    /// Stable filesystem-specific object number for stat identity.
    pub inode: u64,
    /// Allocated 512-byte blocks, matching Linux `st_blocks` units.
    pub blocks_512: u64,
}

#[derive(Clone, Copy)]
pub struct DirectoryEntry {
    pub name: [u8; MAX_NAME_BYTES],
    pub name_len: u16,
    pub kind: NodeKind,
    pub size: u64,
    /// Stable filesystem-specific object number for getdents64 `d_ino`;
    /// 0 when the filesystem does not export one (ISO9660 slice).
    pub inode: u64,
}

impl DirectoryEntry {
    pub const fn empty() -> Self {
        Self {
            name: [0; MAX_NAME_BYTES],
            name_len: 0,
            kind: NodeKind::File,
            size: 0,
            inode: 0,
        }
    }

    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

/// Common interface implemented by native Aera filesystem drivers.
///
/// Paths are UTF-8, slash-separated, and relative to the mounted volume.
/// Operations use caller-provided buffers; no heap allocation is required.
#[allow(dead_code)] // Common read/write/flush interface; currently only read paths are mounted at boot.
pub trait FileSystem {
    fn filesystem_type(&self) -> &'static str;

    fn stat(&mut self, path: &str, metadata: &mut Metadata) -> Result<(), FsError>;

    fn read(&mut self, path: &str, offset: u64, buffer: &mut [u8]) -> Result<usize, FsError>;

    /// Returns false when the requested directory index is past its end.
    fn read_dir(
        &mut self,
        path: &str,
        index: u32,
        entry: &mut DirectoryEntry,
    ) -> Result<bool, FsError>;

    /// Drivers override this only when they implement safe write support.
    fn write(&mut self, _path: &str, _offset: u64, _data: &[u8]) -> Result<usize, FsError> {
        Err(FsError::ReadOnly)
    }

    /// Create a new empty regular file (D59 `O_CREAT`). The parent
    /// directory must already exist; an existing node is
    /// `AlreadyExists`. Drivers override this only with safe write
    /// support.
    fn create_file(&mut self, _path: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    /// Truncate an existing regular file to zero length, releasing its
    /// storage (D59 `O_TRUNC`).
    fn truncate(&mut self, _path: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    /// Delete a regular file, releasing its storage (D60 `unlinkat`).
    /// Directories are `IsDirectory`; use `rmdir` for those (D62).
    /// Drivers override this only with safe write support.
    fn unlink(&mut self, _path: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    /// Create a new subdirectory in an existing parent directory
    /// (D62 `mkdirat`). An existing node is `AlreadyExists`. Drivers
    /// override this only with safe write support.
    fn mkdir(&mut self, _path: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    /// Remove an empty directory, releasing its storage (D62
    /// `unlinkat` with `AT_REMOVEDIR` / legacy `rmdir`). A non-empty
    /// directory is `DirectoryNotEmpty`; a regular file is
    /// `NotDirectory`. Drivers override this only with safe write
    /// support.
    fn rmdir(&mut self, _path: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    /// Rename a regular file or directory within/across existing
    /// directories (D61/D63 `renameat2`). With `replace`, an
    /// existing destination of the same kind is replaced and its
    /// storage released (a replaced directory must be empty);
    /// without it, an existing destination is `AlreadyExists`.
    /// Drivers override this only with safe write support.
    fn rename(
        &mut self,
        _old_path: &str,
        _new_path: &str,
        _replace: bool,
    ) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    fn flush(&mut self) -> Result<(), FsError> {
        Ok(())
    }
}

// L3-A persistent root mount. The disk and FAT32 driver are retained after
// boot-time validation instead of being dropped when the probe scope ends.
// Access is serialized; the current process scheduler dispatches Ring-3 work
// on the BSP, and Linux SYSCALL entry masks interrupts while a syscall runs.
static ROOT_FS_INSTALLED: AtomicBool = AtomicBool::new(false);
static ROOT_FS_BORROWED: AtomicBool = AtomicBool::new(false);

struct PersistentRootMount(UnsafeCell<MaybeUninit<Fat32<AhciDisk>>>);
// SAFETY: every access is serialized by ROOT_FS_BORROWED. The current AERA
// Ring-3 scheduler is BSP-only; SMP filesystem dispatch is a later gate.
unsafe impl Sync for PersistentRootMount {}
static ROOT_FAT32: PersistentRootMount =
    PersistentRootMount(UnsafeCell::new(MaybeUninit::uninit()));

fn with_root_fs<R>(
    operation: impl FnOnce(&mut Fat32<AhciDisk>) -> Result<R, FsError>,
) -> Result<R, FsError> {
    if !ROOT_FS_INSTALLED.load(Ordering::Acquire) {
        return Err(FsError::NotFound);
    }
    if ROOT_FS_BORROWED
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err(FsError::IoError);
    }
    let result = unsafe { operation((&mut *ROOT_FAT32.0.get()).assume_init_mut()) };
    ROOT_FS_BORROWED.store(false, Ordering::Release);
    result
}

/// Install the already-probed FAT32 root volume as a persistent VFS mount.
/// Installation is one-shot; replacing a live mount is deliberately unsupported.
pub fn install_fat32_root(filesystem: Fat32<AhciDisk>) -> Result<(), FsError> {
    if ROOT_FS_INSTALLED.load(Ordering::Acquire) {
        return Err(FsError::Unsupported);
    }
    if ROOT_FS_BORROWED
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err(FsError::IoError);
    }
    unsafe {
        (*ROOT_FAT32.0.get()).write(filesystem);
    }
    ROOT_FS_INSTALLED.store(true, Ordering::Release);
    ROOT_FS_BORROWED.store(false, Ordering::Release);
    Ok(())
}

pub fn root_is_installed() -> bool {
    ROOT_FS_INSTALLED.load(Ordering::Acquire)
}

pub fn root_stat(path: &str, metadata: &mut Metadata) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::stat(filesystem, path, metadata))
}

/// Read one directory entry by visible index from the persistent root.
/// Returns false when `index` is past the end of the directory.
pub fn root_read_dir(
    path: &str,
    index: u32,
    entry: &mut DirectoryEntry,
) -> Result<bool, FsError> {
    with_root_fs(|filesystem| FileSystem::read_dir(filesystem, path, index, entry))
}

pub fn root_read(path: &str, offset: u64, buffer: &mut [u8]) -> Result<usize, FsError> {
    with_root_fs(|filesystem| FileSystem::read(filesystem, path, offset, buffer))
}

/// Write bytes to an existing writable regular file on the persistent root,
/// allocating FAT32 clusters and extending the file when the write crosses
/// EOF (D58).
pub fn root_write(path: &str, offset: u64, buffer: &[u8]) -> Result<usize, FsError> {
    with_root_fs(|filesystem| FileSystem::write(filesystem, path, offset, buffer))
}

/// Create a new empty regular file on the persistent root (D59).
pub fn root_create_file(path: &str) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::create_file(filesystem, path))
}

/// Truncate a regular file on the persistent root to zero length (D59).
pub fn root_truncate(path: &str) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::truncate(filesystem, path))
}

/// Delete a regular file on the persistent root (D60).
pub fn root_unlink(path: &str) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::unlink(filesystem, path))
}

/// Create a new subdirectory on the persistent root (D62).
pub fn root_mkdir(path: &str) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::mkdir(filesystem, path))
}

/// Remove an empty directory from the persistent root (D62).
pub fn root_rmdir(path: &str) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::rmdir(filesystem, path))
}

/// Rename a regular file or directory on the persistent root
/// (D61/D63).
pub fn root_rename(old_path: &str, new_path: &str, replace: bool) -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::rename(filesystem, old_path, new_path, replace))
}

/// Flush the mounted root filesystem's block device.
pub fn root_flush() -> Result<(), FsError> {
    with_root_fs(|filesystem| FileSystem::flush(filesystem))
}

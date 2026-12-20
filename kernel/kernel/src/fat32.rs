use crate::block::{BlockDevice, SECTOR_SIZE};
use crate::gpt::Partition;
use crate::vfs::FsError;

const FAT32_EOC: u32 = 0x0fff_fff8;
const FAT32_MASK: u32 = 0x0fff_ffff;
const FAT32_BAD_CLUSTER: u32 = 0x0fff_fff7;
const FAT32_RESERVED_START: u32 = 0x0fff_fff0;

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

pub struct Fat32<D: BlockDevice> {
    device: D,
    partition: Partition,
    sectors_per_cluster: u32,
    sectors_per_fat: u32,
    /// Sector of the active FAT (reads, and writes when not mirrored).
    first_fat_sector: u32,
    /// Sector of FAT #0; mirrored writes update every FAT from here.
    reserved_sectors: u32,
    fat_count: u32,
    active_fat: u32,
    fat_mirroring: bool,
    /// FSInfo sector within the reserved area, when the boot sector names
    /// one (0xFFFF means none). Its counts are advisory hints only.
    fsinfo_sector: Option<u32>,
    /// In-memory allocation search hint; never trusted for correctness.
    next_free_hint: u32,
    total_sectors: u32,
    first_data_sector: u32,
    cluster_count: u32,
    root_cluster: u32,
}

impl<D: BlockDevice> Fat32<D> {
    pub fn mount(mut device: D, partition: Partition) -> Result<Self, FsError> {
        if partition.first_lba > partition.last_lba || partition.last_lba >= device.sector_count() {
            return Err(FsError::CorruptFilesystem);
        }

        let mut boot = [0u8; SECTOR_SIZE];

        device
            .read_sector(partition.first_lba, &mut boot)
            .map_err(|_| FsError::IoError)?;

        if boot[510] != 0x55 || boot[511] != 0xAA {
            return Err(FsError::CorruptFilesystem);
        }

        let bytes_per_sector = u16_at(&boot, 11);
        let sectors_per_cluster = boot[13] as u32;
        let reserved_sectors = u16_at(&boot, 14) as u32;
        let fat_count = boot[16] as u32;
        let root_entries = u16_at(&boot, 17);
        let total16 = u16_at(&boot, 19);
        let fat16 = u16_at(&boot, 22);
        let total32 = u32_at(&boot, 32);
        let sectors_per_fat = u32_at(&boot, 36);
        let extended_flags = u16_at(&boot, 40);
        let root_cluster = u32_at(&boot, 44);
        let fsinfo_sector_raw = u16_at(&boot, 48);
        let fs_version = u16_at(&boot, 42);
        let total_sectors = total32;

        if bytes_per_sector as usize != SECTOR_SIZE
            || sectors_per_cluster == 0
            || !sectors_per_cluster.is_power_of_two()
            || sectors_per_cluster > 128
            || reserved_sectors == 0
            || !(1..=2).contains(&fat_count)
            || root_entries != 0
            || total16 != 0
            || fat16 != 0
            || sectors_per_fat == 0
            || fs_version != 0
            || total_sectors == 0
            || extended_flags & 0xFF70 != 0
            || (extended_flags & 0x0080 == 0 && extended_flags & 0x000F != 0)
        {
            return Err(FsError::CorruptFilesystem);
        }

        let active_fat = if extended_flags & 0x0080 != 0 {
            (extended_flags & 0x000F) as u32
        } else {
            0
        };

        if active_fat >= fat_count {
            return Err(FsError::CorruptFilesystem);
        }

        if total_sectors as u64 > partition.sector_count() {
            return Err(FsError::CorruptFilesystem);
        }

        let fat_area = fat_count
            .checked_mul(sectors_per_fat)
            .ok_or(FsError::CorruptFilesystem)?;

        let first_fat_sector = reserved_sectors
            .checked_add(
                active_fat
                    .checked_mul(sectors_per_fat)
                    .ok_or(FsError::CorruptFilesystem)?,
            )
            .ok_or(FsError::CorruptFilesystem)?;

        let first_data_sector = reserved_sectors
            .checked_add(fat_area)
            .ok_or(FsError::CorruptFilesystem)?;

        let selected_fat_end = first_fat_sector
            .checked_add(sectors_per_fat)
            .ok_or(FsError::CorruptFilesystem)?;

        if first_data_sector >= total_sectors || selected_fat_end > first_data_sector {
            return Err(FsError::CorruptFilesystem);
        }

        let cluster_count = (total_sectors - first_data_sector) / sectors_per_cluster;

        // Reject FAT12/FAT16 volumes and malformed FAT32 geometry.
        if cluster_count <= 65_525 || cluster_count > 0x0FFF_FFEE {
            return Err(FsError::Unsupported);
        }

        let max_cluster = cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)?;

        let fat_capacity = (sectors_per_fat as u64 * SECTOR_SIZE as u64) / 4;

        if fat_capacity < cluster_count as u64 + 2 {
            return Err(FsError::CorruptFilesystem);
        }

        if root_cluster < 2 || root_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }

        let fsinfo_sector = if fsinfo_sector_raw == 0xFFFF
            || fsinfo_sector_raw as u32 >= reserved_sectors
        {
            None
        } else {
            Some(fsinfo_sector_raw as u32)
        };

        Ok(Self {
            device,
            partition,
            sectors_per_cluster,
            sectors_per_fat,
            first_fat_sector,
            reserved_sectors,
            fat_count,
            active_fat,
            fat_mirroring: extended_flags & 0x0080 == 0,
            fsinfo_sector,
            next_free_hint: 2,
            total_sectors,
            first_data_sector,
            cluster_count,
            root_cluster,
        })
    }

    fn read_volume_sector(
        &mut self,
        relative_sector: u32,
        buffer: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), FsError> {
        if relative_sector >= self.total_sectors {
            return Err(FsError::CorruptFilesystem);
        }

        let lba = self
            .partition
            .first_lba
            .checked_add(relative_sector as u64)
            .ok_or(FsError::CorruptFilesystem)?;

        if lba > self.partition.last_lba {
            return Err(FsError::CorruptFilesystem);
        }

        self.device
            .read_sector(lba, buffer)
            .map_err(|_| FsError::IoError)
    }

    fn write_volume_sector(
        &mut self,
        relative_sector: u32,
        buffer: &[u8; SECTOR_SIZE],
    ) -> Result<(), FsError> {
        if relative_sector >= self.total_sectors {
            return Err(FsError::CorruptFilesystem);
        }
        let lba = self
            .partition
            .first_lba
            .checked_add(relative_sector as u64)
            .ok_or(FsError::CorruptFilesystem)?;
        if lba > self.partition.last_lba {
            return Err(FsError::CorruptFilesystem);
        }
        self.device
            .write_sector(lba, buffer)
            .map_err(|_| FsError::IoError)
    }

    pub fn cluster_count(&self) -> u32 {
        self.cluster_count
    }

    pub fn root_cluster(&self) -> u32 {
        self.root_cluster
    }

    pub fn volume_sectors(&self) -> u32 {
        self.total_sectors
    }
}

impl<D: BlockDevice> Fat32<D> {
    fn max_cluster(&self) -> Result<u32, FsError> {
        self.cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)
    }

    /// Locate a cluster's FAT entry: sector offset within one FAT and byte
    /// offset within that sector.
    fn fat_entry_location(&self, cluster: u32) -> Result<(u32, usize), FsError> {
        if cluster < 2 || cluster > self.max_cluster()? {
            return Err(FsError::CorruptFilesystem);
        }
        let fat_offset = (cluster as u64)
            .checked_mul(4)
            .ok_or(FsError::CorruptFilesystem)?;
        let sector_offset = u32::try_from(fat_offset / SECTOR_SIZE as u64)
            .map_err(|_| FsError::CorruptFilesystem)?;
        if sector_offset >= self.sectors_per_fat {
            return Err(FsError::CorruptFilesystem);
        }
        Ok((sector_offset, (fat_offset % SECTOR_SIZE as u64) as usize))
    }

    /// Raw (masked) FAT entry from the active FAT. 0 means free.
    fn fat_entry(&mut self, cluster: u32) -> Result<u32, FsError> {
        let (sector_offset, entry_offset) = self.fat_entry_location(cluster)?;
        let fat_sector = self
            .first_fat_sector
            .checked_add(sector_offset)
            .ok_or(FsError::CorruptFilesystem)?;
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_volume_sector(fat_sector, &mut sector)?;
        Ok(u32_at(&sector, entry_offset) & FAT32_MASK)
    }

    /// Write a FAT entry, preserving the reserved top nibble. When FAT
    /// mirroring is enabled every FAT is updated; otherwise only the
    /// active FAT named by the boot sector's extended flags.
    fn set_fat_entry(&mut self, cluster: u32, value: u32) -> Result<(), FsError> {
        let (sector_offset, entry_offset) = self.fat_entry_location(cluster)?;
        for fat_index in 0..self.fat_count {
            if !self.fat_mirroring && fat_index != self.active_fat {
                continue;
            }
            let fat_sector = self
                .reserved_sectors
                .checked_add(
                    fat_index
                        .checked_mul(self.sectors_per_fat)
                        .ok_or(FsError::CorruptFilesystem)?,
                )
                .and_then(|base| base.checked_add(sector_offset))
                .ok_or(FsError::CorruptFilesystem)?;
            let mut sector = [0u8; SECTOR_SIZE];
            self.read_volume_sector(fat_sector, &mut sector)?;
            let merged =
                (u32_at(&sector, entry_offset) & !FAT32_MASK) | (value & FAT32_MASK);
            sector[entry_offset..entry_offset + 4].copy_from_slice(&merged.to_le_bytes());
            self.write_volume_sector(fat_sector, &sector)?;
        }
        Ok(())
    }

    /// Count free clusters in `[first, last]`, stopping early at `limit`.
    fn count_free_in_range(
        &mut self,
        first: u32,
        last: u32,
        limit: u64,
    ) -> Result<u64, FsError> {
        let mut free = 0u64;
        let mut cluster = first;
        while cluster <= last && free < limit {
            let (sector_offset, _) = self.fat_entry_location(cluster)?;
            let fat_sector = self
                .first_fat_sector
                .checked_add(sector_offset)
                .ok_or(FsError::CorruptFilesystem)?;
            let mut sector = [0u8; SECTOR_SIZE];
            self.read_volume_sector(fat_sector, &mut sector)?;
            // Entries in this FAT sector cover a 128-cluster window.
            let window_first = sector_offset * (SECTOR_SIZE as u32 / 4);
            let window_last = window_first + (SECTOR_SIZE as u32 / 4) - 1;
            let scan_last = last.min(window_last);
            while cluster <= scan_last && free < limit {
                let entry_offset = ((cluster - window_first) as usize) * 4;
                if u32_at(&sector, entry_offset) & FAT32_MASK == 0 {
                    free += 1;
                }
                cluster += 1;
            }
        }
        Ok(free)
    }

    /// Free clusters on the volume, counting no further than `limit`.
    /// The D58 allocator pre-checks with this so an out-of-space growth
    /// write fails before any persistent byte changes.
    fn count_free_clusters(&mut self, limit: u64) -> Result<u64, FsError> {
        self.count_free_in_range(2, self.max_cluster()?, limit)
    }

    /// First free cluster at or after `start`, wrapping once to cluster 2.
    fn find_free_cluster(&mut self, start: u32) -> Result<Option<u32>, FsError> {
        let max_cluster = self.max_cluster()?;
        let start = start.clamp(2, max_cluster);
        for (first, last) in [(start, max_cluster), (2, start.saturating_sub(1))] {
            if first > last {
                continue;
            }
            let mut cluster = first;
            while cluster <= last {
                let (sector_offset, _) = self.fat_entry_location(cluster)?;
                let fat_sector = self
                    .first_fat_sector
                    .checked_add(sector_offset)
                    .ok_or(FsError::CorruptFilesystem)?;
                let mut sector = [0u8; SECTOR_SIZE];
                self.read_volume_sector(fat_sector, &mut sector)?;
                let window_first = sector_offset * (SECTOR_SIZE as u32 / 4);
                let window_last = window_first + (SECTOR_SIZE as u32 / 4) - 1;
                let scan_last = last.min(window_last);
                while cluster <= scan_last {
                    let entry_offset = ((cluster - window_first) as usize) * 4;
                    if u32_at(&sector, entry_offset) & FAT32_MASK == 0 {
                        return Ok(Some(cluster));
                    }
                    cluster += 1;
                }
            }
        }
        Ok(None)
    }

    /// After allocation, mark the FSInfo free count unknown rather than
    /// leaving a stale value other systems might trust, and record the
    /// next-free hint. A missing or signature-invalid FSInfo is left
    /// untouched; its contents are advisory only.
    fn invalidate_fsinfo(&mut self) -> Result<(), FsError> {
        let Some(fsinfo_sector) = self.fsinfo_sector else {
            return Ok(());
        };
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_volume_sector(fsinfo_sector, &mut sector)?;
        if u32_at(&sector, 0) != 0x4161_5252
            || u32_at(&sector, 484) != 0x6141_7272
            || u32_at(&sector, 508) != 0xAA55_0000
        {
            return Ok(());
        }
        sector[488..492].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        sector[492..496].copy_from_slice(&self.next_free_hint.to_le_bytes());
        self.write_volume_sector(fsinfo_sector, &sector)
    }

    /// Read the next cluster from the selected FAT.
    /// None means end-of-chain.
    pub fn next_cluster(&mut self, cluster: u32) -> Result<Option<u32>, FsError> {
        let max_cluster = self.max_cluster()?;
        let value = self.fat_entry(cluster)?;

        if value >= FAT32_EOC {
            return Ok(None);
        }

        if value == FAT32_BAD_CLUSTER
            || value >= FAT32_RESERVED_START
            || value < 2
            || value > max_cluster
        {
            return Err(FsError::CorruptFilesystem);
        }

        Ok(Some(value))
    }

    // Floyd's tortoise-and-hare check. `current` is the cluster
    // reached by the normal one-step traversal; `fast` advances twice.
    fn check_chain_cycle(&mut self, fast: &mut Option<u32>, current: u32) -> Result<(), FsError> {
        let first = match *fast {
            Some(cluster) => self.next_cluster(cluster)?,
            None => None,
        };

        *fast = match first {
            Some(cluster) => self.next_cluster(cluster)?,
            None => None,
        };

        if *fast == Some(current) {
            return Err(FsError::CorruptFilesystem);
        }

        Ok(())
    }

    /// Read one sector belonging to a data cluster.
    pub fn read_cluster_sector(
        &mut self,
        cluster: u32,
        sector_index: u32,
        buffer: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), FsError> {
        let max_cluster = self
            .cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)?;

        if cluster < 2 || cluster > max_cluster || sector_index >= self.sectors_per_cluster {
            return Err(FsError::CorruptFilesystem);
        }

        let relative = self
            .first_data_sector
            .checked_add(
                (cluster - 2)
                    .checked_mul(self.sectors_per_cluster)
                    .ok_or(FsError::CorruptFilesystem)?,
            )
            .and_then(|v| v.checked_add(sector_index))
            .ok_or(FsError::CorruptFilesystem)?;

        self.read_volume_sector(relative, buffer)
    }

    fn write_cluster_sector(
        &mut self,
        cluster: u32,
        sector_index: u32,
        buffer: &[u8; SECTOR_SIZE],
    ) -> Result<(), FsError> {
        let max_cluster = self
            .cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)?;
        if cluster < 2 || cluster > max_cluster || sector_index >= self.sectors_per_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let relative = self
            .first_data_sector
            .checked_add(
                (cluster - 2)
                    .checked_mul(self.sectors_per_cluster)
                    .ok_or(FsError::CorruptFilesystem)?,
            )
            .and_then(|v| v.checked_add(sector_index))
            .ok_or(FsError::CorruptFilesystem)?;
        self.write_volume_sector(relative, buffer)
    }

    pub fn cluster_size_bytes(&self) -> usize {
        self.sectors_per_cluster as usize * SECTOR_SIZE
    }
}

#[derive(Clone, Copy)]
struct FatDirRecord {
    name: [u8; 11],
    attributes: u8,
    cluster: u32,
    size: u32,
    inode: u64,
    long_name: [u8; crate::vfs::MAX_NAME_BYTES],
    long_name_len: u16,
    /// On-disk location of this entry, for in-place size/first-cluster
    /// updates when a file grows (D58). The root record has no entry;
    /// `dir_cluster` is 0 there.
    dir_cluster: u32,
    dir_sector_index: u32,
    dir_slot: u16,
    /// Location and length of the validated LFN entry sequence that
    /// immediately precedes this entry (D60 unlink deletes it with the
    /// short entry). `lfn_count` is 0 when there is no valid sequence;
    /// `lfn_cluster` is then 0.
    lfn_cluster: u32,
    lfn_sector_index: u32,
    lfn_slot: u16,
    lfn_count: u16,
}

impl FatDirRecord {
    fn from_bytes(data: &[u8]) -> Result<Self, FsError> {
        let cluster_high = u16_at(data, 20);

        if cluster_high & 0xF000 != 0 {
            return Err(FsError::CorruptFilesystem);
        }

        let mut name = [0u8; 11];
        name.copy_from_slice(&data[..11]);

        Ok(Self {
            name,
            attributes: data[11],
            cluster: ((cluster_high as u32) << 16) | u16_at(data, 26) as u32,
            size: u32_at(data, 28),
            inode: 0,
            long_name: [0; crate::vfs::MAX_NAME_BYTES],
            long_name_len: 0,
            dir_cluster: 0,
            dir_sector_index: 0,
            dir_slot: 0,
            lfn_cluster: 0,
            lfn_sector_index: 0,
            lfn_slot: 0,
            lfn_count: 0,
        })
    }

    fn is_directory(&self) -> bool {
        self.attributes & 0x10 != 0
    }

    fn is_dot(&self) -> bool {
        self.name == *b".          "
    }

    fn is_dotdot(&self) -> bool {
        self.name == *b"..         "
    }
}

impl<D: BlockDevice> Fat32<D> {
    fn root_record(&self) -> FatDirRecord {
        FatDirRecord {
            name: [b' '; 11],
            attributes: 0x10,
            cluster: self.root_cluster,
            size: 0,
            inode: (self.root_cluster as u64) << 32,
            long_name: [0; crate::vfs::MAX_NAME_BYTES],
            long_name_len: 0,
            dir_cluster: 0,
            dir_sector_index: 0,
            dir_slot: 0,
            lfn_cluster: 0,
            lfn_sector_index: 0,
            lfn_slot: 0,
            lfn_count: 0,
        }
    }

    fn short_name_matches(record: &FatDirRecord, requested: &str) -> bool {
        let mut name = [0u8; 13];
        let mut length = 0usize;

        let base_end = record.name[..8]
            .iter()
            .rposition(|&b| b != b' ')
            .map(|i| i + 1)
            .unwrap_or(0);

        let extension_end = record.name[8..11]
            .iter()
            .rposition(|&b| b != b' ')
            .map(|i| i + 1)
            .unwrap_or(0);

        for &byte in &record.name[..base_end] {
            name[length] = byte;
            length += 1;
        }

        if extension_end != 0 {
            name[length] = b'.';
            length += 1;

            for &byte in &record.name[8..8 + extension_end] {
                name[length] = byte;
                length += 1;
            }
        }

        name[..length].eq_ignore_ascii_case(requested.as_bytes())
    }

    /// Find a directory entry by index or short filename.
    /// LFN and volume-label entries are skipped.
    fn scan_directory(
        &mut self,
        directory_cluster: u32,
        target_index: Option<u32>,
        target_name: Option<&str>,
    ) -> Result<Option<FatDirRecord>, FsError> {
        let max_cluster = self
            .cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)?;

        if directory_cluster < 2 || directory_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }

        let mut cluster = directory_cluster;
        let mut fast = Some(directory_cluster);
        let mut ordinal = 0u32;
        let mut sector = [0u8; SECTOR_SIZE];
        let mut lfn = crate::fat32_lfn::LfnState::new();
        // Physical location of the LFN sequence currently being read,
        // so a validated sequence can be deleted with its short entry
        // (D60). Reset whenever anything else intervenes.
        let mut lfn_start: Option<(u32, u32, u16)> = None;
        let mut lfn_pending: u16 = 0;

        for _ in 0..self.cluster_count {
            for sector_index in 0..self.sectors_per_cluster {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;

                for slot in 0..16usize {
                    let offset = slot * 32;
                    let entry = &sector[offset..offset + 32];

                    if entry[0] == 0 {
                        lfn.reset();
                        return Ok(None);
                    }

                    if entry[0] == 0xE5 {
                        lfn.reset();
                        lfn_start = None;
                        lfn_pending = 0;
                        continue;
                    }

                    if entry[11] == 0x0F {
                        let lfn_entry: &[u8; 32] =
                            entry.try_into().map_err(|_| FsError::CorruptFilesystem)?;
                        // The last-flagged entry is physically first and
                        // starts a new sequence; later entries extend it.
                        if entry[0] & 0x40 != 0 || lfn_start.is_none() {
                            lfn_start = Some((cluster, sector_index, slot as u16));
                            lfn_pending = 1;
                        } else {
                            lfn_pending = lfn_pending.saturating_add(1);
                        }
                        lfn.push(lfn_entry);
                        continue;
                    }

                    let attributes = entry[11];

                    if attributes & 0xC0 != 0 || (attributes & 0x08 != 0 && attributes & 0x10 != 0)
                    {
                        return Err(FsError::CorruptFilesystem);
                    }

                    // Volume labels are not directory entries.
                    if attributes & 0x08 != 0 {
                        lfn.reset();
                        lfn_start = None;
                        lfn_pending = 0;
                        continue;
                    }

                    let mut record = FatDirRecord::from_bytes(entry)?;
                    record.inode = ((cluster as u64) << 32)
                        | ((((sector_index as u64) << 8) | slot as u64) + 1);
                    record.dir_cluster = cluster;
                    record.dir_sector_index = sector_index;
                    record.dir_slot = slot as u16;

                    if (record.is_dot() || record.is_dotdot()) && !record.is_directory() {
                        return Err(FsError::CorruptFilesystem);
                    }

                    if record.is_directory() {
                        if record.size != 0 {
                            return Err(FsError::CorruptFilesystem);
                        }

                        if record.cluster == 0 {
                            if !record.is_dotdot() {
                                return Err(FsError::CorruptFilesystem);
                            }
                        } else if record.cluster < 2 || record.cluster > max_cluster {
                            return Err(FsError::CorruptFilesystem);
                        }

                        if record.is_dot() && record.cluster != directory_cluster {
                            return Err(FsError::CorruptFilesystem);
                        }
                    } else if record.cluster == 0 {
                        if record.size != 0 {
                            return Err(FsError::CorruptFilesystem);
                        }
                    } else if record.cluster < 2 || record.cluster > max_cluster {
                        return Err(FsError::CorruptFilesystem);
                    }

                    if let Some(length) = lfn.finish(&record.name, &mut record.long_name) {
                        record.long_name_len = length;
                        // Only a sequence that validated against this
                        // short entry is recorded for D60 deletion;
                        // orphan/corrupt LFN entries are left alone.
                        if let Some((lfn_cluster, lfn_sector, lfn_slot)) = lfn_start {
                            record.lfn_cluster = lfn_cluster;
                            record.lfn_sector_index = lfn_sector;
                            record.lfn_slot = lfn_slot;
                            record.lfn_count = lfn_pending;
                        }
                    }
                    lfn_start = None;
                    lfn_pending = 0;

                    let matches = match target_name {
                        Some(name) => {
                            let long_match = record.long_name_len != 0
                                && record.long_name[..record.long_name_len as usize]
                                    .eq_ignore_ascii_case(name.as_bytes());

                            long_match || Self::short_name_matches(&record, name)
                        }
                        None => false,
                    };

                    if matches || target_index == Some(ordinal) {
                        return Ok(Some(record));
                    }

                    ordinal = ordinal.checked_add(1).ok_or(FsError::CorruptFilesystem)?;
                }
            }

            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => return Ok(None),
            }
        }

        Err(FsError::CorruptFilesystem)
    }

    fn find_child(&mut self, directory_cluster: u32, name: &str) -> Result<FatDirRecord, FsError> {
        self.scan_directory(directory_cluster, None, Some(name))?
            .ok_or(FsError::NotFound)
    }

    fn resolve_path(&mut self, path: &str) -> Result<FatDirRecord, FsError> {
        if path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }

        let mut current = self.root_record();

        for component in path.split('/').filter(|part| !part.is_empty()) {
            if !current.is_directory() {
                return Err(FsError::NotDirectory);
            }

            if component == "." {
                continue;
            }

            if component == ".." {
                if current.cluster == self.root_cluster {
                    current = self.root_record();
                    continue;
                }

                let parent = self.find_child(current.cluster, "..")?;

                if !parent.is_directory() {
                    return Err(FsError::CorruptFilesystem);
                }

                if parent.cluster == 0 {
                    current = self.root_record();
                } else if parent.cluster < 2
                    || parent.cluster
                        > self
                            .cluster_count
                            .checked_add(1)
                            .ok_or(FsError::CorruptFilesystem)?
                {
                    return Err(FsError::CorruptFilesystem);
                } else {
                    current = parent;
                }

                continue;
            }

            current = self.find_child(current.cluster, component)?;
        }

        Ok(current)
    }

    fn export_directory_entry(record: FatDirRecord, output: &mut crate::vfs::DirectoryEntry) {
        use crate::vfs::{DirectoryEntry, NodeKind};

        *output = DirectoryEntry::empty();

        if record.long_name_len != 0 {
            let length = record.long_name_len as usize;
            output.name[..length].copy_from_slice(&record.long_name[..length]);
            output.name_len = record.long_name_len;
        } else {
            let mut length = 0usize;

            let base_end = record.name[..8]
                .iter()
                .rposition(|&b| b != b' ')
                .map(|i| i + 1)
                .unwrap_or(0);

            let extension_end = record.name[8..11]
                .iter()
                .rposition(|&b| b != b' ')
                .map(|i| i + 1)
                .unwrap_or(0);

            for &byte in &record.name[..base_end] {
                if !byte.is_ascii() {
                    return;
                }
                output.name[length] = byte;
                length += 1;
            }

            if extension_end != 0 {
                output.name[length] = b'.';
                length += 1;

                for &byte in &record.name[8..8 + extension_end] {
                    if !byte.is_ascii() {
                        return;
                    }
                    output.name[length] = byte;
                    length += 1;
                }
            }

            output.name_len = length as u16;
        }

        output.kind = if record.is_directory() {
            NodeKind::Directory
        } else {
            NodeKind::File
        };
        output.size = record.size as u64;
        output.inode = record.inode;
    }

    fn allocated_blocks_512(&mut self, record: FatDirRecord) -> Result<u64, FsError> {
        if record.cluster == 0 {
            return if record.size == 0 {
                Ok(0)
            } else {
                Err(FsError::CorruptFilesystem)
            };
        }
        let mut cluster = record.cluster;
        let mut fast = Some(record.cluster);
        let mut clusters = 0u64;
        loop {
            clusters = clusters.checked_add(1).ok_or(FsError::CorruptFilesystem)?;
            if clusters > self.cluster_count as u64 {
                return Err(FsError::CorruptFilesystem);
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => break,
            }
        }
        clusters
            .checked_mul(self.sectors_per_cluster as u64)
            .ok_or(FsError::CorruptFilesystem)
    }

    fn read_file_data(
        &mut self,
        record: FatDirRecord,
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<usize, FsError> {
        if record.is_directory() {
            return Err(FsError::IsDirectory);
        }

        if offset >= record.size as u64 || buffer.is_empty() {
            return Ok(0);
        }

        let max_cluster = self
            .cluster_count
            .checked_add(1)
            .ok_or(FsError::CorruptFilesystem)?;

        if record.cluster < 2 || record.cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }

        let available = record.size as u64 - offset;
        let mut remaining = buffer.len().min(available as usize);

        let cluster_size = self.cluster_size_bytes() as u64;

        let required_clusters = (record.size as u64)
            .checked_add(cluster_size - 1)
            .ok_or(FsError::CorruptFilesystem)?
            / cluster_size;

        if required_clusters > self.cluster_count as u64 {
            return Err(FsError::CorruptFilesystem);
        }

        let cluster_skip = offset / cluster_size;
        let mut cluster = record.cluster;
        let mut fast = Some(record.cluster);
        let mut hops = 0u32;

        for _ in 0..cluster_skip {
            let next = self
                .next_cluster(cluster)?
                .ok_or(FsError::CorruptFilesystem)?;

            hops = hops.checked_add(1).ok_or(FsError::CorruptFilesystem)?;

            if hops >= self.cluster_count {
                return Err(FsError::CorruptFilesystem);
            }

            self.check_chain_cycle(&mut fast, next)?;
            cluster = next;
        }

        let mut sector_index = ((offset % cluster_size) / SECTOR_SIZE as u64) as u32;
        let mut sector_offset = ((offset % cluster_size) % SECTOR_SIZE as u64) as usize;

        let mut copied = 0usize;
        let mut sector = [0u8; SECTOR_SIZE];

        while remaining != 0 {
            self.read_cluster_sector(cluster, sector_index, &mut sector)?;

            let count = (SECTOR_SIZE - sector_offset).min(remaining);

            buffer[copied..copied + count]
                .copy_from_slice(&sector[sector_offset..sector_offset + count]);

            copied += count;
            remaining -= count;

            sector_offset = 0;
            sector_index += 1;

            if remaining != 0 && sector_index >= self.sectors_per_cluster {
                let next = self
                    .next_cluster(cluster)?
                    .ok_or(FsError::CorruptFilesystem)?;

                hops = hops.checked_add(1).ok_or(FsError::CorruptFilesystem)?;

                if hops >= self.cluster_count {
                    return Err(FsError::CorruptFilesystem);
                }

                self.check_chain_cycle(&mut fast, next)?;
                cluster = next;
                sector_index = 0;
            }
        }

        Ok(copied)
    }
}

impl<D: BlockDevice> Fat32<D> {
    /// Walk a file's cluster chain, returning (chain length, tail cluster).
    /// A zero first cluster is the empty, unallocated file: (0, None).
    /// Cycles and chains longer than the volume are corruption.
    fn chain_shape(&mut self, first_cluster: u32) -> Result<(u64, Option<u32>), FsError> {
        if first_cluster == 0 {
            return Ok((0, None));
        }
        let max_cluster = self.max_cluster()?;
        if first_cluster < 2 || first_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let mut cluster = first_cluster;
        let mut fast = Some(first_cluster);
        let mut length = 0u64;
        loop {
            length = length.checked_add(1).ok_or(FsError::CorruptFilesystem)?;
            if length > self.cluster_count as u64 {
                return Err(FsError::CorruptFilesystem);
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => return Ok((length, Some(cluster))),
            }
        }
    }

    /// Cluster reached by skipping `skip` links from `first_cluster`.
    /// The chain must already have been validated by `chain_shape`.
    fn cluster_at(&mut self, first_cluster: u32, skip: u64) -> Result<u32, FsError> {
        let mut cluster = first_cluster;
        let mut fast = Some(first_cluster);
        for _ in 0..skip {
            let next = self
                .next_cluster(cluster)?
                .ok_or(FsError::CorruptFilesystem)?;
            self.check_chain_cycle(&mut fast, next)?;
            cluster = next;
        }
        Ok(cluster)
    }

    /// Write `length` bytes at `offset` within the chain starting at
    /// `first_cluster`: bytes from `data` when given, zeroes otherwise.
    /// The caller guarantees the chain covers the whole range.
    fn write_chain_range(
        &mut self,
        first_cluster: u32,
        offset: u64,
        length: u64,
        data: Option<&[u8]>,
    ) -> Result<(), FsError> {
        if length == 0 {
            return Ok(());
        }
        let cluster_size = self.cluster_size_bytes() as u64;
        let mut cluster = self.cluster_at(first_cluster, offset / cluster_size)?;
        let mut fast = Some(cluster);
        let mut sector_index = ((offset % cluster_size) / SECTOR_SIZE as u64) as u32;
        let mut sector_offset = ((offset % cluster_size) % SECTOR_SIZE as u64) as usize;
        let mut done = 0u64;
        let mut sector = [0u8; SECTOR_SIZE];
        while done < length {
            let chunk = ((SECTOR_SIZE - sector_offset) as u64).min(length - done) as usize;
            if chunk != SECTOR_SIZE {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;
            }
            match data {
                Some(bytes) => {
                    sector[sector_offset..sector_offset + chunk]
                        .copy_from_slice(&bytes[done as usize..done as usize + chunk]);
                }
                None => {
                    sector[sector_offset..sector_offset + chunk].fill(0);
                }
            }
            self.write_cluster_sector(cluster, sector_index, &sector)?;
            done += chunk as u64;
            sector_offset = 0;
            sector_index += 1;
            if done < length && sector_index >= self.sectors_per_cluster {
                let next = self
                    .next_cluster(cluster)?
                    .ok_or(FsError::CorruptFilesystem)?;
                self.check_chain_cycle(&mut fast, next)?;
                cluster = next;
                sector_index = 0;
            }
        }
        Ok(())
    }

    /// Zero every sector of a freshly allocated cluster so stale on-disk
    /// contents can never become readable through the grown file.
    fn zero_cluster(&mut self, cluster: u32) -> Result<(), FsError> {
        let zero = [0u8; SECTOR_SIZE];
        for sector_index in 0..self.sectors_per_cluster {
            self.write_cluster_sector(cluster, sector_index, &zero)?;
        }
        Ok(())
    }

    /// Publish a grown file's first cluster and size in its existing
    /// directory entry. This is the last persistent step of a growth
    /// write: until it lands, the on-disk size still describes the old
    /// file, and a retry reuses the already-extended chain. Timestamps
    /// are not updated; the filesystem layer has no wall clock yet.
    fn update_dir_entry(
        &mut self,
        record: FatDirRecord,
        first_cluster: u32,
        new_size: u32,
    ) -> Result<(), FsError> {
        if record.dir_cluster == 0 {
            return Err(FsError::CorruptFilesystem);
        }
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(record.dir_cluster, record.dir_sector_index, &mut sector)?;
        let offset = record.dir_slot as usize * 32;
        let entry = &sector[offset..offset + 32];
        // Refuse to patch an entry that no longer is the file we resolved.
        if entry[..11] != record.name || entry[11] != record.attributes {
            return Err(FsError::CorruptFilesystem);
        }
        sector[offset + 20..offset + 22]
            .copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        sector[offset + 26..offset + 28]
            .copy_from_slice(&(first_cluster as u16).to_le_bytes());
        sector[offset + 28..offset + 32].copy_from_slice(&new_size.to_le_bytes());
        self.write_cluster_sector(record.dir_cluster, record.dir_sector_index, &sector)
    }

    /// Write bytes to a regular file, growing it when the write crosses
    /// EOF (D58 cluster allocation). Semantics:
    ///
    /// - The full buffer is written; there is no truncation at EOF.
    /// - A gap between the old EOF and `offset` reads back as zeroes
    ///   (FAT has no sparse files: the gap is allocated and zeroed).
    /// - An empty file (first cluster 0) gains its first cluster here.
    /// - Growth is all-or-nothing against free space: if the volume
    ///   cannot hold the new size, `OutOfSpace` is returned before any
    ///   persistent byte changes. A result past the FAT32 4 GiB-1 size
    ///   limit is `FileTooLarge`, also before any change.
    /// - New clusters are zeroed before being linked, data and gap are
    ///   written next, and the directory entry (size, first cluster) is
    ///   published last. There is no journal: a crash or I/O error
    ///   mid-growth can leave orphaned or preallocated clusters, which
    ///   a later write reuses or a filesystem check can reclaim; the
    ///   published size never exposes unwritten stale data.
    fn write_file_data(
        &mut self,
        record: FatDirRecord,
        offset: u64,
        data: &[u8],
    ) -> Result<usize, FsError> {
        if record.is_directory() {
            return Err(FsError::IsDirectory);
        }
        if record.attributes & 0x01 != 0 {
            return Err(FsError::ReadOnly);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(FsError::FileTooLarge)?;
        if end > u32::MAX as u64 {
            return Err(FsError::FileTooLarge);
        }
        let old_size = record.size as u64;
        let new_size = old_size.max(end);
        let cluster_size = self.cluster_size_bytes() as u64;

        // Validate the whole existing chain before the first persistent
        // write, so corruption cannot leave a partially modified file.
        let (chain_len, tail) = self.chain_shape(record.cluster)?;
        let clusters_for = |size: u64| size.div_ceil(cluster_size);
        if clusters_for(old_size) > chain_len {
            return Err(FsError::CorruptFilesystem);
        }
        let additional = clusters_for(new_size).saturating_sub(chain_len);
        if additional > 0 && self.count_free_clusters(additional)? < additional {
            return Err(FsError::OutOfSpace);
        }

        // Allocate and link the extension, zeroing each cluster before
        // it becomes reachable from the file's chain.
        let mut first_cluster = record.cluster;
        let mut previous = tail;
        for _ in 0..additional {
            let cluster = self
                .find_free_cluster(self.next_free_hint)?
                .ok_or(FsError::OutOfSpace)?;
            self.set_fat_entry(cluster, FAT32_MASK)?;
            self.zero_cluster(cluster)?;
            match previous {
                Some(prev) => self.set_fat_entry(prev, cluster)?,
                None => first_cluster = cluster,
            }
            previous = Some(cluster);
            self.next_free_hint = if cluster >= self.max_cluster()? {
                2
            } else {
                cluster + 1
            };
        }
        if additional > 0 {
            self.invalidate_fsinfo()?;
        }

        // Zero any gap past the old EOF, then write the data itself.
        if offset > old_size {
            self.write_chain_range(first_cluster, old_size, offset - old_size, None)?;
        }
        self.write_chain_range(first_cluster, offset, data.len() as u64, Some(data))?;

        if new_size != old_size || first_cluster != record.cluster {
            self.update_dir_entry(record, first_cluster, new_size as u32)?;
        }
        Ok(data.len())
    }

    /// One byte 8.3 short names may contain (after upper-casing):
    /// ASCII alphanumerics plus the FAT special set. Shared by
    /// `short_name_83` validation and D64 alias cleaning.
    fn is_short_name_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'$' | b'%'
                    | b'\''
                    | b'-'
                    | b'_'
                    | b'@'
                    | b'~'
                    | b'`'
                    | b'!'
                    | b'('
                    | b')'
                    | b'{'
                    | b'}'
                    | b'^'
                    | b'#'
                    | b'&'
            )
    }

    /// Validate a requested file name as a FAT 8.3 short name and render
    /// its on-disk form (upper-case, space-padded). Since D64 this is
    /// the first half of name classification (`classify_name`): a name
    /// that fits 8.3 is created as a short entry only, exactly as
    /// D59-D63 did; a name that does not fit is validated as a VFAT
    /// long name instead and created with an LFN entry sequence plus a
    /// generated 8.3 alias.
    fn short_name_83(name: &str) -> Result<[u8; 11], FsError> {
        if name.is_empty() || name == "." || name == ".." {
            return Err(FsError::InvalidPath);
        }
        let (base, extension) = match name.split_once('.') {
            Some((base, extension)) => {
                if extension.contains('.') {
                    return Err(FsError::InvalidPath);
                }
                (base, extension)
            }
            None => (name, ""),
        };
        if base.is_empty() {
            return Err(FsError::InvalidPath);
        }
        if base.len() > 8 || extension.len() > 3 {
            return Err(FsError::NameTooLong);
        }
        let mut rendered = [b' '; 11];
        for (index, byte) in base.bytes().chain(extension.bytes()).enumerate() {
            let slot = if index < base.len() {
                index
            } else {
                8 + (index - base.len())
            };
            if !Self::is_short_name_byte(byte) {
                return Err(FsError::InvalidPath);
            }
            rendered[slot] = byte.to_ascii_uppercase();
        }
        // Reserved DOS device names are not creatable files on FAT.
        let base_upper = &rendered[..8];
        let reserved = matches!(
            base_upper,
            b"CON     " | b"PRN     " | b"AUX     " | b"NUL     "
        ) || ((base_upper.starts_with(b"COM") || base_upper.starts_with(b"LPT"))
            && base_upper[3].is_ascii_digit()
            && base_upper[3] != b'0'
            && base_upper[4..] == *b"    ");
        if reserved {
            return Err(FsError::InvalidPath);
        }
        Ok(rendered)
    }

    /// Classify a requested final path component for creation (D64):
    /// a name that fits 8.3 keeps the D59-D63 short-only entry (no
    /// LFN sequence, lower-case rendered upper-case); anything else
    /// is validated as a VFAT long name and will be created with an
    /// LFN entry sequence plus a generated 8.3 alias
    /// (`generate_alias`). Callers have already refused `.`/`..`.
    fn classify_name(name: &str) -> Result<NamePlan, FsError> {
        match Self::short_name_83(name) {
            Ok(rendered) => Ok(NamePlan::Short(rendered)),
            Err(_) => Ok(NamePlan::Long(Self::validate_lfn_name(name)?)),
        }
    }

    /// Validate a long name (D64): at most 255 UTF-16 units (longer
    /// is `NameTooLong`); no control characters, none of
    /// `" * : < > ? \ |`, no trailing space or dot, and no reserved
    /// DOS device stem (`CON`/`PRN`/`AUX`/`NUL`/`COM1`-`COM9`/
    /// `LPT1`-`LPT9`, case-insensitive, stem before the first dot)
    /// even with an extension or long suffix — those are
    /// `InvalidPath`. Leading-dot names such as `.hidden` are valid.
    /// The name is a single path component, so it contains no `/`.
    fn validate_lfn_name(name: &str) -> Result<LfnPlan, FsError> {
        if name.is_empty() || name.ends_with(' ') || name.ends_with('.') {
            return Err(FsError::InvalidPath);
        }
        for character in name.chars() {
            if (character as u32) < 0x20
                || character == '\u{7f}'
                || matches!(
                    character,
                    '"' | '*' | ':' | '<' | '>' | '?' | '\\' | '|'
                )
            {
                return Err(FsError::InvalidPath);
            }
        }
        let stem = name.split('.').next().unwrap_or(name);
        let reserved = [
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5",
            "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
            "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device));
        if reserved {
            return Err(FsError::InvalidPath);
        }
        let mut units = [0u16; 255];
        let mut len = 0usize;
        for unit in name.encode_utf16() {
            if len == units.len() {
                return Err(FsError::NameTooLong);
            }
            units[len] = unit;
            len += 1;
        }
        // Entries hold 13 units each; the count includes the
        // terminating NUL unit, so a name that exactly fills its
        // last entry still gets one more entry for the terminator.
        // ceil((len + 1) / 13), at most 20 for len <= 255.
        let entries = (len + 13) / 13;
        Ok(LfnPlan {
            units,
            len,
            entries,
        })
    }

    /// Cleaned alias parts for a long name (D64): split base and
    /// extension at the last dot (no extension when the dot is the
    /// first character or the extension is empty), upper-case, and
    /// keep only 8.3-valid characters, dropping spaces, punctuation
    /// 8.3 cannot hold, and non-ASCII. Only the first 8 base and 3
    /// extension characters can ever be used. An empty cleaned base
    /// becomes `_` so the alias is never blank.
    fn alias_parts(name: &str) -> ([u8; 8], usize, [u8; 3], usize) {
        let (base, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 && dot + 1 < name.len() => {
                (&name[..dot], &name[dot + 1..])
            }
            _ => (name, ""),
        };
        let mut cleaned_base = [b' '; 8];
        let mut base_len = 0usize;
        for byte in base.bytes() {
            let byte = byte.to_ascii_uppercase();
            if Self::is_short_name_byte(byte) && base_len < cleaned_base.len() {
                cleaned_base[base_len] = byte;
                base_len += 1;
            }
        }
        if base_len == 0 {
            cleaned_base[0] = b'_';
            base_len = 1;
        }
        let mut cleaned_extension = [b' '; 3];
        let mut extension_len = 0usize;
        for byte in extension.bytes() {
            let byte = byte.to_ascii_uppercase();
            if Self::is_short_name_byte(byte)
                && extension_len < cleaned_extension.len()
            {
                cleaned_extension[extension_len] = byte;
                extension_len += 1;
            }
        }
        (
            cleaned_base,
            base_len,
            cleaned_extension,
            extension_len,
        )
    }

    /// Whether a candidate 8.3 alias is already taken in a directory
    /// (D64): by any live short entry (including `.`/`..` entries),
    /// by a volume label, or by an existing long name (rendered
    /// `NAME.EXT`, ASCII case-insensitive), so lookup by either name
    /// stays unambiguous. `exclude_a`/`exclude_b` name entry
    /// locations whose records disappear in the same operation
    /// (rename source/replaced destination) and so do not collide.
    fn alias_collides(
        &mut self,
        directory_cluster: u32,
        candidate: &[u8; 11],
        exclude_a: Option<DirPos>,
        exclude_b: Option<DirPos>,
    ) -> Result<bool, FsError> {
        // Rendered alias text for the long-name comparison.
        let mut rendered = [0u8; 12];
        let mut rendered_len = 0usize;
        for &byte in &candidate[..8] {
            if byte == b' ' {
                break;
            }
            rendered[rendered_len] = byte;
            rendered_len += 1;
        }
        if candidate[8] != b' ' {
            rendered[rendered_len] = b'.';
            rendered_len += 1;
            for &byte in &candidate[8..11] {
                if byte == b' ' {
                    break;
                }
                rendered[rendered_len] = byte;
                rendered_len += 1;
            }
        }
        let mut index = 0u32;
        while let Some(record) =
            self.scan_directory(directory_cluster, Some(index), None)?
        {
            let position = (
                record.dir_cluster,
                record.dir_sector_index,
                record.dir_slot,
            );
            if Some(position) != exclude_a && Some(position) != exclude_b {
                if record.name == *candidate {
                    return Ok(true);
                }
                if record.long_name_len != 0
                    && record.long_name[..record.long_name_len as usize]
                        .eq_ignore_ascii_case(&rendered[..rendered_len])
                {
                    return Ok(true);
                }
            }
            index = index.checked_add(1).ok_or(FsError::CorruptFilesystem)?;
        }
        // Volume labels are skipped by `scan_directory`; check them
        // with a raw slot walk so an alias never duplicates one.
        let max_cluster = self.max_cluster()?;
        if directory_cluster < 2 || directory_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let mut cluster = directory_cluster;
        let mut fast = Some(directory_cluster);
        let mut sector = [0u8; SECTOR_SIZE];
        for _ in 0..self.cluster_count {
            for sector_index in 0..self.sectors_per_cluster {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;
                for slot in 0..16usize {
                    let offset = slot * 32;
                    match sector[offset] {
                        0 => return Ok(false),
                        0xE5 => continue,
                        _ => {}
                    }
                    if sector[offset + 11] != 0x0F
                        && sector[offset + 11] & 0x08 != 0
                        && sector[offset..offset + 11] == *candidate
                    {
                        return Ok(true);
                    }
                }
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => return Ok(false),
            }
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Generate the deterministic 8.3 alias for a long name in a
    /// directory (D64): cleaned base truncated to leave room for a
    /// `~n` suffix (n = 1, 2, ... until collision-free, see
    /// `alias_collides`), plus the first three cleaned extension
    /// characters.
    fn generate_alias(
        &mut self,
        directory_cluster: u32,
        name: &str,
        exclude_a: Option<DirPos>,
        exclude_b: Option<DirPos>,
    ) -> Result<[u8; 11], FsError> {
        let (base, base_len, extension, extension_len) = Self::alias_parts(name);
        let mut number = 1u32;
        loop {
            // Suffix "~n" as text; the base keeps the remaining room.
            let mut digits = [0u8; 10];
            let mut digit_len = 0usize;
            let mut rest = number;
            loop {
                digits[digit_len] = b'0' + (rest % 10) as u8;
                digit_len += 1;
                rest /= 10;
                if rest == 0 {
                    break;
                }
            }
            let suffix_len = digit_len + 1;
            if suffix_len >= 8 {
                // No room for even one base character; the directory
                // would need millions of colliding entries to get
                // here.
                return Err(FsError::OutOfSpace);
            }
            let keep = (8 - suffix_len).min(base_len);
            let mut candidate = [b' '; 11];
            candidate[..keep].copy_from_slice(&base[..keep]);
            candidate[keep] = b'~';
            for index in 0..digit_len {
                candidate[keep + 1 + index] = digits[digit_len - 1 - index];
            }
            candidate[8..8 + extension_len]
                .copy_from_slice(&extension[..extension_len]);
            if !self.alias_collides(
                directory_cluster,
                &candidate,
                exclude_a,
                exclude_b,
            )? {
                return Ok(candidate);
            }
            number = number.checked_add(1).ok_or(FsError::OutOfSpace)?;
        }
    }

    /// Find a contiguous run of `count` free directory slots for an
    /// LFN sequence plus its short entry (D64). A slot is free when
    /// deleted (0xE5), the end-of-directory terminator (0x00), or any
    /// slot after the terminator (undefined bytes); runs may cross
    /// sector and cluster boundaries. When the run consumes the
    /// terminator, the slot after the run (if one exists) must be
    /// re-terminated before publishing. When no run exists, the
    /// trailing partial run is reported if it contains the
    /// terminator: growth appends clusters after the chain end, so
    /// the new run must start at or before that terminator or the
    /// published entries would sit past it, unreachable.
    fn find_free_run(
        &mut self,
        directory_cluster: u32,
        count: usize,
    ) -> Result<FreeRunSearch, FsError> {
        let max_cluster = self.max_cluster()?;
        if directory_cluster < 2 || directory_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let mut cluster = directory_cluster;
        let mut fast = Some(directory_cluster);
        let mut sector = [0u8; SECTOR_SIZE];
        let mut run_start: Option<DirPos> = None;
        let mut run_len = 0usize;
        let mut run_has_terminator = false;
        let mut terminated = false;
        for _ in 0..self.cluster_count {
            for sector_index in 0..self.sectors_per_cluster {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;
                for slot in 0..16usize {
                    let first = sector[slot * 32];
                    let free = terminated || first == 0xE5 || first == 0;
                    if first == 0 {
                        terminated = true;
                    }
                    if !free {
                        run_start = None;
                        run_len = 0;
                        run_has_terminator = false;
                        continue;
                    }
                    if run_start.is_none() {
                        run_start = Some((cluster, sector_index, slot as u16));
                        run_len = 0;
                        run_has_terminator = false;
                    }
                    run_len += 1;
                    if terminated {
                        run_has_terminator = true;
                    }
                    if run_len == count {
                        let reterminate = if run_has_terminator {
                            self.next_dir_slot(cluster, sector_index, slot as u16)?
                        } else {
                            None
                        };
                        return Ok(FreeRunSearch::Found {
                            start: run_start.ok_or(FsError::CorruptFilesystem)?,
                            reterminate,
                        });
                    }
                }
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => {
                    return Ok(FreeRunSearch::NotFound {
                        trailing_terminator_start: if run_has_terminator {
                            run_start
                        } else {
                            None
                        },
                    });
                }
            }
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Plan where an LFN sequence plus short entry (`count` slots)
    /// will live in a directory (D64), without changing anything:
    /// an existing free run, or directory growth by
    /// ceil(count / slots-per-cluster) clusters. Callers pre-count
    /// the growth clusters against free space before the first
    /// persistent change, so `OutOfSpace` is byte-identical.
    fn plan_dir_run(
        &mut self,
        directory_cluster: u32,
        count: usize,
    ) -> Result<DirRunPlan, FsError> {
        match self.find_free_run(directory_cluster, count)? {
            FreeRunSearch::Found { start, reterminate } => {
                Ok(DirRunPlan::Existing { start, reterminate })
            }
            FreeRunSearch::NotFound {
                trailing_terminator_start,
            } => {
                let slots_per_cluster = self.sectors_per_cluster as usize * 16;
                let clusters = count.div_ceil(slots_per_cluster) as u64;
                Ok(DirRunPlan::Grow {
                    clusters,
                    trailing_start: trailing_terminator_start,
                })
            }
        }
    }

    /// Directory slot `steps` slots after `position`, following the
    /// chain across sector/cluster boundaries. `None` past the end.
    fn advance_dir_slot(
        &mut self,
        position: DirPos,
        steps: usize,
    ) -> Result<Option<DirPos>, FsError> {
        let mut cursor = Some(position);
        for _ in 0..steps {
            let (cluster, sector_index, slot) =
                cursor.ok_or(FsError::CorruptFilesystem)?;
            cursor = self.next_dir_slot(cluster, sector_index, slot)?;
        }
        Ok(cursor)
    }

    /// Carry out a `plan_dir_run` plan (D64): grow the directory if
    /// planned (the caller pre-counted the clusters), and return the
    /// run start plus the slot to re-terminate, if any. A grown run
    /// starts in the first new cluster, unless a trailing partial
    /// run containing the old terminator was reported, in which case
    /// it starts there and spans into the new clusters; the slot
    /// after such a run is re-terminated (it is already zero in a
    /// freshly grown cluster, but the write keeps one rule).
    fn materialize_dir_run(
        &mut self,
        directory_cluster: u32,
        plan: DirRunPlan,
        count: usize,
    ) -> Result<(DirPos, Option<DirPos>), FsError> {
        match plan {
            DirRunPlan::Existing { start, reterminate } => Ok((start, reterminate)),
            DirRunPlan::Grow {
                clusters,
                trailing_start,
            } => {
                let first_new =
                    self.grow_directory_clusters(directory_cluster, clusters)?;
                let start = trailing_start.unwrap_or((first_new, 0, 0));
                let reterminate = if trailing_start.is_some() {
                    self.advance_dir_slot(start, count)?
                } else {
                    None
                };
                Ok((start, reterminate))
            }
        }
    }

    /// Re-terminate a directory at one slot (first byte 0), so bytes
    /// after a converted terminator are never read as entries.
    fn reterminate_slot(&mut self, position: DirPos) -> Result<(), FsError> {
        let (cluster, sector_index, slot) = position;
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(cluster, sector_index, &mut sector)?;
        sector[slot as usize * 32] = 0;
        self.write_cluster_sector(cluster, sector_index, &sector)
    }

    /// Write an LFN entry sequence (D64) starting at `start`, in
    /// physical order: descending sequence numbers, the first
    /// physical entry carrying the 0x40 last-entry flag, attribute
    /// 0x0F, type byte 0, the alias checksum, first-cluster field 0,
    /// UTF-16LE units at the VFAT positions, a 0x0000 terminator
    /// after the name, and 0xFFFF padding after that. Returns the
    /// slot after the sequence, where the short entry belongs.
    fn write_lfn_entries(
        &mut self,
        start: DirPos,
        plan: &LfnPlan,
        alias: &[u8; 11],
    ) -> Result<DirPos, FsError> {
        const POSITIONS: [usize; 13] =
            [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        let checksum = crate::fat32_lfn::LfnState::short_checksum(alias);
        let mut cursor = start;
        for sequence in (1..=plan.entries).rev() {
            let mut entry = [0u8; 32];
            entry[0] = sequence as u8
                | if sequence == plan.entries { 0x40 } else { 0 };
            entry[11] = 0x0F;
            entry[13] = checksum;
            for (slot, position) in POSITIONS.iter().enumerate() {
                let index = (sequence - 1) * 13 + slot;
                let unit = if index < plan.len {
                    plan.units[index]
                } else if index == plan.len {
                    0
                } else {
                    0xFFFF
                };
                entry[*position..*position + 2]
                    .copy_from_slice(&unit.to_le_bytes());
            }
            self.write_entry(cursor.0, cursor.1, cursor.2, &entry)?;
            cursor = self
                .next_dir_slot(cursor.0, cursor.1, cursor.2)?
                .ok_or(FsError::CorruptFilesystem)?;
        }
        Ok(cursor)
    }

    /// Publish a long-name record (D64): re-terminate first when the
    /// run consumed the old terminator, write the LFN entries, then
    /// the short entry last, so the name appears atomically under
    /// its long name and a crash can only orphan LFN entries.
    fn publish_lfn_record(
        &mut self,
        start: DirPos,
        reterminate: Option<DirPos>,
        plan: &LfnPlan,
        short_entry: &[u8; 32],
    ) -> Result<(), FsError> {
        if let Some(position) = reterminate {
            self.reterminate_slot(position)?;
        }
        let mut alias = [0u8; 11];
        alias.copy_from_slice(&short_entry[..11]);
        let short_position = self.write_lfn_entries(start, plan, &alias)?;
        self.write_entry(
            short_position.0,
            short_position.1,
            short_position.2,
            short_entry,
        )
    }

    /// First reusable slot in a directory: a deleted entry (0xE5) or the
    /// end-of-directory terminator (0x00). For a terminator, also return
    /// the following slot when one exists: bytes after a terminator are
    /// undefined, so converting the terminator into a live entry must
    /// re-terminate the directory at the next slot. The caller must
    /// already have scanned the whole directory for an existing name
    /// (`find_child`), which also validates every live entry; this scan
    /// may therefore stop at the first reusable slot.
    fn find_free_slot(
        &mut self,
        directory_cluster: u32,
    ) -> Result<Option<FreeDirSlot>, FsError> {
        let max_cluster = self.max_cluster()?;
        if directory_cluster < 2 || directory_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let mut cluster = directory_cluster;
        let mut fast = Some(directory_cluster);
        let mut sector = [0u8; SECTOR_SIZE];
        for _ in 0..self.cluster_count {
            for sector_index in 0..self.sectors_per_cluster {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;
                for slot in 0..16usize {
                    match sector[slot * 32] {
                        0xE5 => {
                            return Ok(Some(FreeDirSlot {
                                cluster,
                                sector_index,
                                slot: slot as u16,
                                next: None,
                            }));
                        }
                        0x00 => {
                            let next = if slot < 15 {
                                Some((cluster, sector_index, slot as u16 + 1))
                            } else if sector_index + 1 < self.sectors_per_cluster {
                                Some((cluster, sector_index + 1, 0))
                            } else {
                                self.next_cluster(cluster)?
                                    .map(|following| (following, 0, 0))
                            };
                            return Ok(Some(FreeDirSlot {
                                cluster,
                                sector_index,
                                slot: slot as u16,
                                next,
                            }));
                        }
                        _ => {}
                    }
                }
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => return Ok(None),
            }
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Append `clusters` freshly zeroed clusters to a directory and
    /// return the first new cluster (D64 generalises D59's
    /// one-cluster growth for LFN runs that need more room than one
    /// cluster holds). Each cluster is marked end-of-chain and
    /// zeroed, and the new clusters are linked to each other, before
    /// the directory tail is linked to them, so a crash can orphan
    /// clusters but can never expose stale bytes as directory
    /// entries. Callers pre-count free clusters when an
    /// `OutOfSpace` failure must leave the volume byte-identical.
    fn grow_directory_clusters(
        &mut self,
        directory_cluster: u32,
        clusters: u64,
    ) -> Result<u32, FsError> {
        if clusters == 0 {
            return Err(FsError::CorruptFilesystem);
        }
        let (_, tail) = self.chain_shape(directory_cluster)?;
        let tail = tail.ok_or(FsError::CorruptFilesystem)?;
        let mut first_new = None;
        let mut previous = None;
        for _ in 0..clusters {
            let cluster = self
                .find_free_cluster(self.next_free_hint)?
                .ok_or(FsError::OutOfSpace)?;
            self.set_fat_entry(cluster, FAT32_MASK)?;
            self.zero_cluster(cluster)?;
            match previous {
                Some(previous) => self.set_fat_entry(previous, cluster)?,
                None => first_new = Some(cluster),
            }
            previous = Some(cluster);
            self.next_free_hint = if cluster >= self.max_cluster()? {
                2
            } else {
                cluster + 1
            };
        }
        let first_new = first_new.ok_or(FsError::CorruptFilesystem)?;
        self.set_fat_entry(tail, first_new)?;
        self.invalidate_fsinfo()?;
        Ok(first_new)
    }

    /// Append one freshly zeroed cluster to a full directory and
    /// return its first slot (D59 growth, via
    /// `grow_directory_clusters`). The cluster is zeroed, so slot 1
    /// already terminates the directory once slot 0 becomes a live
    /// entry.
    fn grow_directory(&mut self, directory_cluster: u32) -> Result<FreeDirSlot, FsError> {
        let cluster = self.grow_directory_clusters(directory_cluster, 1)?;
        Ok(FreeDirSlot {
            cluster,
            sector_index: 0,
            slot: 0,
            next: None,
        })
    }

    /// Create a new empty regular file (D59 `O_CREAT`). The parent
    /// directory must exist; the final component must be a valid 8.3
    /// name or, since D64, a valid long name (see `classify_name`),
    /// and must not already exist under any case, long name, or
    /// alias. A long name is published as an LFN entry sequence plus
    /// a generated 8.3 alias (`generate_alias`) in a contiguous slot
    /// run, growing the directory when no run fits; growth space is
    /// pre-counted so `OutOfSpace` leaves the volume byte-identical.
    /// The entry is created with the archive attribute, no cluster,
    /// and size 0; timestamps stay zero because the filesystem layer
    /// has no wall clock yet. A full directory grows by one cluster
    /// for a short name, or fails with `OutOfSpace` unchanged.
    fn create_file_data(&mut self, path: &str) -> Result<(), FsError> {
        if path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            // The root directory itself already exists.
            return Err(FsError::AlreadyExists);
        }
        if trimmed.len() != path.len() {
            // A trailing slash asks for a directory, not a new file.
            return Err(FsError::IsDirectory);
        }
        let (parent_path, name) = match trimmed.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", trimmed),
        };
        if name == "." || name == ".." {
            return Err(FsError::AlreadyExists);
        }
        let parent = self.resolve_path(parent_path)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let name_plan = Self::classify_name(name)?;
        match self.find_child(parent.cluster, name) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        match name_plan {
            NamePlan::Short(rendered) => {
                let slot = match self.find_free_slot(parent.cluster)? {
                    Some(slot) => slot,
                    None => self.grow_directory(parent.cluster)?,
                };
                // Re-terminate after a converted terminator before
                // publishing the live entry, so no crash window
                // exposes undefined bytes past the new entry as
                // directory records.
                if let Some(position) = slot.next {
                    self.reterminate_slot(position)?;
                }
                let mut entry = [0u8; 32];
                entry[..11].copy_from_slice(&rendered);
                entry[11] = 0x20; // archive; regular file, writable
                self.write_entry(slot.cluster, slot.sector_index, slot.slot, &entry)
            }
            NamePlan::Long(plan) => {
                // Alias, slot run, and growth space are all settled
                // before the first persistent change.
                let alias =
                    self.generate_alias(parent.cluster, name, None, None)?;
                let count = plan.entries + 1;
                let dir_plan = self.plan_dir_run(parent.cluster, count)?;
                let growth = dir_plan.growth_clusters();
                if growth > 0 && self.count_free_clusters(growth)? < growth {
                    return Err(FsError::OutOfSpace);
                }
                let (start, reterminate) =
                    self.materialize_dir_run(parent.cluster, dir_plan, count)?;
                let mut entry = [0u8; 32];
                entry[..11].copy_from_slice(&alias);
                entry[11] = 0x20; // archive; regular file, writable
                self.publish_lfn_record(start, reterminate, &plan, &entry)
            }
        }
    }

    /// Truncate a regular file to zero length (D59 `O_TRUNC`), freeing
    /// its whole cluster chain. The directory entry (size 0, first
    /// cluster 0) is published before any cluster is freed, so a crash
    /// mid-truncate can only orphan clusters — never leave a live entry
    /// pointing at freed storage another file may reuse. The chain is
    /// fully validated before the first persistent change.
    fn truncate_file_data(&mut self, record: FatDirRecord) -> Result<(), FsError> {
        if record.is_directory() {
            return Err(FsError::IsDirectory);
        }
        if record.attributes & 0x01 != 0 {
            return Err(FsError::ReadOnly);
        }
        if record.cluster == 0 {
            return if record.size == 0 {
                Ok(())
            } else {
                Err(FsError::CorruptFilesystem)
            };
        }
        let (chain_len, _) = self.chain_shape(record.cluster)?;
        let cluster_size = self.cluster_size_bytes() as u64;
        if (record.size as u64).div_ceil(cluster_size) > chain_len {
            return Err(FsError::CorruptFilesystem);
        }
        self.update_dir_entry(record, 0, 0)?;
        let mut cluster = record.cluster;
        for _ in 0..chain_len {
            let next = self.next_cluster(cluster)?;
            self.set_fat_entry(cluster, 0)?;
            match next {
                Some(following) => cluster = following,
                None => break,
            }
        }
        self.invalidate_fsinfo()
    }

    /// Directory slot after `(cluster, sector_index, slot)`, following
    /// the directory cluster chain across sector/cluster boundaries.
    /// `None` at the end of the chain.
    fn next_dir_slot(
        &mut self,
        cluster: u32,
        sector_index: u32,
        slot: u16,
    ) -> Result<Option<(u32, u32, u16)>, FsError> {
        if slot < 15 {
            Ok(Some((cluster, sector_index, slot + 1)))
        } else if sector_index + 1 < self.sectors_per_cluster {
            Ok(Some((cluster, sector_index + 1, 0)))
        } else {
            Ok(self.next_cluster(cluster)?.map(|next| (next, 0, 0)))
        }
    }

    /// Mark one directory slot deleted (first byte 0xE5). The rest of
    /// the entry is left in place, as FAT deletion normally does; the
    /// slot becomes reusable by D59 creation.
    fn mark_entry_deleted(
        &mut self,
        cluster: u32,
        sector_index: u32,
        slot: u16,
    ) -> Result<(), FsError> {
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(cluster, sector_index, &mut sector)?;
        let offset = slot as usize * 32;
        if sector[offset] == 0 || sector[offset] == 0xE5 {
            return Err(FsError::CorruptFilesystem);
        }
        sector[offset] = 0xE5;
        self.write_cluster_sector(cluster, sector_index, &sector)
    }


    /// Length of a regular file's cluster chain, fully validated
    /// (cycle-free, long enough for the recorded size) before the
    /// caller makes any persistent change. Shared by D60 unlink and
    /// D61/D63 rename.
    fn validated_chain_len(&mut self, record: FatDirRecord) -> Result<u64, FsError> {
        Ok(self.validated_chain_shape(record)?.0)
    }

    /// As `validated_chain_len`, also returning the chain tail so
    /// D63 rename can refuse chains that merge into the source or a
    /// parent directory (merged chains share a tail) before freeing
    /// a replaced destination.
    fn validated_chain_shape(
        &mut self,
        record: FatDirRecord,
    ) -> Result<(u64, Option<u32>), FsError> {
        if record.cluster == 0 {
            return if record.size == 0 {
                Ok((0, None))
            } else {
                Err(FsError::CorruptFilesystem)
            };
        }
        let (chain_len, tail) = self.chain_shape(record.cluster)?;
        let cluster_size = self.cluster_size_bytes() as u64;
        if (record.size as u64).div_ceil(cluster_size) > chain_len {
            return Err(FsError::CorruptFilesystem);
        }
        Ok((chain_len, tail))
    }

    /// Validate that a record's LFN sequence slots are live LFN
    /// entries ending exactly at the short entry, before any change.
    fn validate_lfn_slots(&mut self, record: FatDirRecord) -> Result<(), FsError> {
        if record.lfn_count == 0 {
            return Ok(());
        }
        let mut cursor = Some((
            record.lfn_cluster,
            record.lfn_sector_index,
            record.lfn_slot,
        ));
        for _ in 0..record.lfn_count {
            let (cluster, sector_index, slot) =
                cursor.ok_or(FsError::CorruptFilesystem)?;
            let mut sector = [0u8; SECTOR_SIZE];
            self.read_cluster_sector(cluster, sector_index, &mut sector)?;
            let offset = slot as usize * 32;
            if sector[offset] == 0
                || sector[offset] == 0xE5
                || sector[offset + 11] != 0x0F
            {
                return Err(FsError::CorruptFilesystem);
            }
            cursor = self.next_dir_slot(cluster, sector_index, slot)?;
        }
        if cursor
            != Some((
                record.dir_cluster,
                record.dir_sector_index,
                record.dir_slot,
            ))
        {
            return Err(FsError::CorruptFilesystem);
        }
        Ok(())
    }

    /// Mark every entry of a record's validated LFN sequence deleted.
    fn delete_lfn_sequence(&mut self, record: FatDirRecord) -> Result<(), FsError> {
        if record.lfn_count == 0 {
            return Ok(());
        }
        let mut cursor = Some((
            record.lfn_cluster,
            record.lfn_sector_index,
            record.lfn_slot,
        ));
        for _ in 0..record.lfn_count {
            let (cluster, sector_index, slot) =
                cursor.ok_or(FsError::CorruptFilesystem)?;
            self.mark_entry_deleted(cluster, sector_index, slot)?;
            cursor = self.next_dir_slot(cluster, sector_index, slot)?;
        }
        Ok(())
    }

    /// Free a validated cluster chain, honouring FAT mirroring and
    /// FSInfo invalidation. Callers publish/remove the directory
    /// entry first, so a crash here only orphans clusters.
    fn free_chain(&mut self, record: FatDirRecord, chain_len: u64) -> Result<(), FsError> {
        if chain_len == 0 {
            return Ok(());
        }
        let mut cluster = record.cluster;
        for _ in 0..chain_len {
            let next = self.next_cluster(cluster)?;
            self.set_fat_entry(cluster, 0)?;
            match next {
                Some(following) => cluster = following,
                None => break,
            }
        }
        self.invalidate_fsinfo()
    }

    /// Raw 32 directory-entry bytes for a record, refusing if the
    /// on-disk entry no longer is the record resolved.
    fn read_verified_entry(
        &mut self,
        record: FatDirRecord,
    ) -> Result<[u8; 32], FsError> {
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(record.dir_cluster, record.dir_sector_index, &mut sector)?;
        let offset = record.dir_slot as usize * 32;
        if sector[offset..offset + 11] != record.name
            || sector[offset + 11] != record.attributes
        {
            return Err(FsError::CorruptFilesystem);
        }
        let mut entry = [0u8; 32];
        entry.copy_from_slice(&sector[offset..offset + 32]);
        Ok(entry)
    }

    /// Write raw directory-entry bytes into one directory slot.
    fn write_entry(
        &mut self,
        cluster: u32,
        sector_index: u32,
        slot: u16,
        entry: &[u8; 32],
    ) -> Result<(), FsError> {
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(cluster, sector_index, &mut sector)?;
        let offset = slot as usize * 32;
        sector[offset..offset + 32].copy_from_slice(entry);
        self.write_cluster_sector(cluster, sector_index, &sector)
    }

    /// Delete a regular file (D60 `unlinkat`): remove its short entry
    /// and any validated preceding LFN sequence, then free its whole
    /// cluster chain. Ordering is entry-first — the short entry is
    /// marked deleted before the LFN entries and before any cluster is
    /// freed — so a crash mid-unlink can only orphan LFN entries or
    /// clusters, never leave a live entry pointing at freed storage.
    /// The chain and the LFN slots are fully validated before the
    /// first persistent change, so a corrupt volume is left unchanged.
    /// Directories are `IsDirectory` (D62 `rmdir` removes those) and a
    /// read-only-attribute file is `ReadOnly`, matching D58/D59 write
    /// policy on this volume.
    fn unlink_file_data(&mut self, path: &str) -> Result<(), FsError> {
        if path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            // The root directory itself.
            return Err(FsError::IsDirectory);
        }
        let trailing_slash = trimmed.len() != path.len();
        let record = self.resolve_path(trimmed)?;
        let final_component = trimmed.rsplit('/').next().unwrap_or(trimmed);
        if final_component == "." || final_component == ".." {
            return Err(FsError::InvalidPath);
        }
        if trailing_slash {
            return Err(if record.is_directory() {
                FsError::IsDirectory
            } else {
                FsError::NotDirectory
            });
        }
        if record.is_directory() || record.dir_cluster == 0 {
            return Err(FsError::IsDirectory);
        }
        if record.attributes & 0x01 != 0 {
            return Err(FsError::ReadOnly);
        }
        // Validate the whole chain and the LFN slots before the
        // first persistent change, and refuse to delete an entry
        // that no longer is the file resolved.
        let chain_len = self.validated_chain_len(record)?;
        self.validate_lfn_slots(record)?;
        self.read_verified_entry(record)?;
        // Entry first, then its LFN sequence, then the cluster chain.
        self.mark_entry_deleted(record.dir_cluster, record.dir_sector_index, record.dir_slot)?;
        self.delete_lfn_sequence(record)?;
        self.free_chain(record, chain_len)
    }
    /// Real directory entry for a directory cluster, for read-only
    /// checks on a rename's parent directories (D63). Path resolution
    /// can land on a `.`/`..` entry whose attributes do not carry the
    /// directory's own read-only bit, so the entry is looked up again
    /// in the grandparent named by the directory's `..` entry. The
    /// root has no entry and is never read-only in this slice.
    fn directory_record(&mut self, cluster: u32) -> Result<FatDirRecord, FsError> {
        if cluster == self.root_cluster {
            return Ok(self.root_record());
        }
        let max_cluster = self.max_cluster()?;
        if cluster < 2 || cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let dotdot = self.find_child(cluster, "..").map_err(|error| match error {
            FsError::NotFound => FsError::CorruptFilesystem,
            other => other,
        })?;
        if !dotdot.is_directory() {
            return Err(FsError::CorruptFilesystem);
        }
        let grandparent = if dotdot.cluster == 0 {
            self.root_cluster
        } else if dotdot.cluster < 2 || dotdot.cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        } else {
            dotdot.cluster
        };
        let mut index = 0u32;
        while let Some(record) = self.scan_directory(grandparent, Some(index), None)? {
            if record.is_directory()
                && !record.is_dot()
                && !record.is_dotdot()
                && record.cluster == cluster
            {
                return Ok(record);
            }
            index = index.checked_add(1).ok_or(FsError::CorruptFilesystem)?;
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Refuse renaming a directory into itself or its own subtree
    /// (D63, Linux `EINVAL`). Ancestry is walked through `..`
    /// entries — the same parent pointers path resolution follows —
    /// because resolved paths may still contain `.`/`..` components
    /// and long-name/short-name alias spellings, so comparing path
    /// text would be unsound. A `..` chain that never reaches the
    /// root is corruption.
    fn check_rename_not_in_subtree(
        &mut self,
        source_cluster: u32,
        destination_parent_cluster: u32,
    ) -> Result<(), FsError> {
        let max_cluster = self.max_cluster()?;
        let mut current = destination_parent_cluster;
        for _ in 0..=self.cluster_count {
            if current == source_cluster {
                return Err(FsError::InvalidPath);
            }
            if current == self.root_cluster {
                return Ok(());
            }
            if current < 2 || current > max_cluster {
                return Err(FsError::CorruptFilesystem);
            }
            let dotdot = self.find_child(current, "..").map_err(|error| match error {
                FsError::NotFound => FsError::CorruptFilesystem,
                other => other,
            })?;
            if !dotdot.is_directory() {
                return Err(FsError::CorruptFilesystem);
            }
            let parent = if dotdot.cluster == 0 {
                self.root_cluster
            } else if dotdot.cluster < 2 || dotdot.cluster > max_cluster {
                return Err(FsError::CorruptFilesystem);
            } else {
                dotdot.cluster
            };
            if parent == current {
                return Err(FsError::CorruptFilesystem);
            }
            current = parent;
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Validate a directory's `.`/`..` entries before D63 rename
    /// moves it, returning the `..` record so a cross-parent move
    /// can rewrite its cluster. `expected_parent` is the cluster the
    /// `..` entry must name (0 when the parent is the root, per the
    /// FAT specification).
    fn validated_dotdot(
        &mut self,
        source: FatDirRecord,
        expected_parent: u32,
    ) -> Result<FatDirRecord, FsError> {
        let dot = self
            .find_child(source.cluster, ".")
            .map_err(|error| match error {
                FsError::NotFound => FsError::CorruptFilesystem,
                other => other,
            })?;
        if !dot.is_directory() || dot.cluster != source.cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let dotdot = self
            .find_child(source.cluster, "..")
            .map_err(|error| match error {
                FsError::NotFound => FsError::CorruptFilesystem,
                other => other,
            })?;
        if !dotdot.is_directory() || dotdot.cluster != expected_parent {
            return Err(FsError::CorruptFilesystem);
        }
        self.read_verified_entry(dot)?;
        self.read_verified_entry(dotdot)?;
        Ok(dotdot)
    }

    /// Point a moved directory's `..` entry at its new parent
    /// cluster (0 when the new parent is the root, per the FAT
    /// specification). Only the cluster fields change.
    fn update_dotdot(
        &mut self,
        dotdot: FatDirRecord,
        parent_cluster: u32,
    ) -> Result<(), FsError> {
        let mut entry = self.read_verified_entry(dotdot)?;
        entry[20..22].copy_from_slice(&((parent_cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(parent_cluster as u16).to_le_bytes());
        self.write_entry(
            dotdot.dir_cluster,
            dotdot.dir_sector_index,
            dotdot.dir_slot,
            &entry,
        )
    }

    /// Rename a regular file (D61 `renameat2`) or a directory (D63)
    /// within or across existing directories. The new name must be a
    /// valid 8.3 name or, since D64, a valid long name (see
    /// `classify_name`); renaming a long-name file or directory to
    /// an 8.3 name drops its LFN sequence, and renaming to a long
    /// name publishes a new LFN sequence plus a generated alias,
    /// reusing a replaced destination's (or, same-parent with no
    /// destination, the source's) LFN slots when they are long
    /// enough and allocating a fresh slot run otherwise.
    /// With `replace`, an existing destination of the same kind is
    /// replaced: its entry slot is reused, then its LFN sequence is
    /// deleted and its chain freed — a replaced directory must be
    /// empty (`DirectoryNotEmpty` otherwise). Without `replace` an
    /// existing destination is `AlreadyExists`
    /// (`RENAME_NOREPLACE`). A directory renamed onto a regular file
    /// is `NotDirectory` and a regular file renamed onto a directory
    /// is `IsDirectory`, matching Linux. Renaming a node onto itself
    /// (same entry, any case or long-name spelling, including an
    /// LFN node's 8.3 alias) is a no-op. Renaming a directory into
    /// itself or its own subtree is `InvalidPath`; a cross-parent
    /// directory move rewrites the moved directory's `..` entry to
    /// the new parent (0 when the new parent is the root). The root
    /// and a final `.`/`..` component are `InvalidPath` (D62
    /// `rmdir` consistency), empty paths `NotFound`, and a trailing
    /// slash is accepted for directories and refused for regular
    /// files (`NotDirectory`, or `IsDirectory` when a file is
    /// renamed onto a directory path with a trailing slash). A
    /// read-only-attribute source, replaced destination, source
    /// parent, or destination parent is `ReadOnly`, matching the
    /// D58-D62 write policy on this volume (D63 extends D61, which
    /// checked only the source and replaced destination, to the
    /// parent directories as D62 mkdir/rmdir do).
    ///
    /// Ordering is publish-first: the renamed entry is written (in
    /// place for a same-directory rename, into the destination slot
    /// when replacing, or into a free/grown slot in the destination
    /// directory), a moved directory's `..` entry is fixed up, and
    /// only then are the old entry, either LFN sequence, and the
    /// replaced chain touched, so a crash mid-rename can only leave
    /// a duplicate entry (with a stale `..` if it lands between
    /// publishing and the fix-up) or orphaned LFN entries/clusters
    /// for a filesystem check — never a live entry pointing at
    /// freed storage, and the node stays reachable under at least
    /// one name throughout. Both chains, both LFN sequences, both
    /// entries, the moved directory's `.`/`..` entries, the
    /// replaced directory's emptiness, the own-subtree check, and
    /// space for destination-directory growth are all validated
    /// before the first persistent change, so a corrupt volume or
    /// an out-of-space growth is left byte-identical. Chains that
    /// merge into each other (equal tails) are corruption: freeing
    /// a replaced chain must never free the source or a parent.
    fn rename_data(
        &mut self,
        old_path: &str,
        new_path: &str,
        replace: bool,
    ) -> Result<(), FsError> {
        if old_path.as_bytes().contains(&0) || new_path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }
        if old_path.is_empty() || new_path.is_empty() {
            return Err(FsError::NotFound);
        }
        let old_trimmed = old_path.trim_end_matches('/');
        let new_trimmed = new_path.trim_end_matches('/');
        if old_trimmed.is_empty() || new_trimmed.is_empty() {
            // The root directory itself, as source or destination.
            return Err(FsError::InvalidPath);
        }
        let old_trailing_slash = old_trimmed.len() != old_path.len();
        let new_trailing_slash = new_trimmed.len() != new_path.len();
        let (old_parent_path, old_name) = match old_trimmed.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", old_trimmed),
        };
        let (new_parent_path, new_name) = match new_trimmed.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", new_trimmed),
        };
        if old_name == "." || old_name == ".." || new_name == "." || new_name == ".." {
            return Err(FsError::InvalidPath);
        }
        let old_parent = self.resolve_path(old_parent_path)?;
        if !old_parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let source = self.find_child(old_parent.cluster, old_name)?;
        if source.dir_cluster == 0 {
            return Err(FsError::CorruptFilesystem);
        }
        if old_trailing_slash && !source.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let new_parent = self.resolve_path(new_parent_path)?;
        if !new_parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        let destination = match self.find_child(new_parent.cluster, new_name) {
            Ok(record) => Some(record),
            Err(FsError::NotFound) => None,
            Err(error) => return Err(error),
        };
        if new_trailing_slash && !source.is_directory() {
            return Err(match destination {
                Some(record) if record.is_directory() => FsError::IsDirectory,
                _ => FsError::NotDirectory,
            });
        }
        if let Some(record) = destination {
            if record.dir_cluster == source.dir_cluster
                && record.dir_sector_index == source.dir_sector_index
                && record.dir_slot == source.dir_slot
            {
                // Renaming a node onto itself changes nothing.
                return Ok(());
            }
        }
        let name_plan = Self::classify_name(new_name)?;
        if let Some(record) = destination {
            match (source.is_directory(), record.is_directory()) {
                (true, false) => return Err(FsError::NotDirectory),
                (false, true) => return Err(FsError::IsDirectory),
                _ => {}
            }
            if !replace {
                return Err(FsError::AlreadyExists);
            }
        }
        let cross_parent = old_parent.cluster != new_parent.cluster;
        if source.is_directory() {
            if source.cluster == self.root_cluster
                || source.cluster == old_parent.cluster
            {
                // An entry aliasing the root or its own parent is
                // not a movable directory.
                return Err(FsError::CorruptFilesystem);
            }
            self.check_rename_not_in_subtree(source.cluster, new_parent.cluster)?;
        }
        // Read-only policy on the source, the replaced destination,
        // and both parent directories. Parent attributes come from
        // the parents' real entries, not any `.`/`..` entry path
        // resolution may have landed on.
        let old_parent_record = self.directory_record(old_parent.cluster)?;
        let new_parent_record = if cross_parent {
            self.directory_record(new_parent.cluster)?
        } else {
            old_parent_record
        };
        if source.attributes & 0x01 != 0
            || old_parent_record.attributes & 0x01 != 0
            || new_parent_record.attributes & 0x01 != 0
            || destination.is_some_and(|record| record.attributes & 0x01 != 0)
        {
            return Err(FsError::ReadOnly);
        }
        // Validate both parent chains, both node chains, both LFN
        // sequences, and both entries before the first persistent
        // change.
        let (_, old_parent_tail) = self.chain_shape(old_parent.cluster)?;
        let (_, new_parent_tail) = if cross_parent {
            self.chain_shape(new_parent.cluster)?
        } else {
            (0, old_parent_tail)
        };
        if cross_parent
            && old_parent_tail.is_some()
            && old_parent_tail == new_parent_tail
        {
            return Err(FsError::CorruptFilesystem);
        }
        let (source_chain_len, source_tail) = self.validated_chain_shape(source)?;
        if source.is_directory() {
            if source_chain_len == 0
                || (source_tail.is_some()
                    && (source_tail == old_parent_tail
                        || source_tail == new_parent_tail))
            {
                return Err(FsError::CorruptFilesystem);
            }
        }
        self.validate_lfn_slots(source)?;
        let mut new_entry = self.read_verified_entry(source)?;
        let expected_old_parent = if old_parent.cluster == self.root_cluster {
            0
        } else {
            old_parent.cluster
        };
        let dotdot = if source.is_directory() {
            Some(self.validated_dotdot(source, expected_old_parent)?)
        } else {
            None
        };
        let destination_chain_len = match destination {
            Some(record) => {
                let (chain_len, tail) = self.validated_chain_shape(record)?;
                if record.is_directory() && chain_len == 0 {
                    return Err(FsError::CorruptFilesystem);
                }
                self.validate_lfn_slots(record)?;
                self.read_verified_entry(record)?;
                if record.is_directory() {
                    // Only an empty directory may be replaced; this
                    // also covers renaming onto an ancestor, which
                    // still holds the source's path entry.
                    self.check_directory_empty(record.cluster)?;
                }
                if tail.is_some()
                    && (tail == source_tail
                        || tail == old_parent_tail
                        || tail == new_parent_tail)
                {
                    // Freeing the replaced chain must never free
                    // the source or either parent directory.
                    return Err(FsError::CorruptFilesystem);
                }
                chain_len
            }
            None => 0,
        };
        let new_parent_dotdot = if new_parent.cluster == self.root_cluster {
            0
        } else {
            new_parent.cluster
        };
        match name_plan {
            NamePlan::Short(rendered) => {
                new_entry[..11].copy_from_slice(&rendered);
                // A cross-parent rename with no destination to
                // replace publishes into a free slot in the
                // destination directory, growing it by one cluster
                // when full. Find the slot (and pre-count the growth
                // cluster) before any change, so `OutOfSpace` leaves
                // the volume byte-identical.
                let free_slot = if destination.is_none() && cross_parent {
                    match self.find_free_slot(new_parent.cluster)? {
                        Some(slot) => Some(slot),
                        None => {
                            if self.count_free_clusters(1)? < 1 {
                                return Err(FsError::OutOfSpace);
                            }
                            None
                        }
                    }
                } else {
                    None
                };
                match destination {
                    Some(record) => {
                        // Publish into the destination slot first,
                        // fix up a moved directory's `..`, then
                        // delete the source entry and both LFN
                        // sequences; the replaced chain is freed
                        // last.
                        self.write_entry(
                            record.dir_cluster,
                            record.dir_sector_index,
                            record.dir_slot,
                            &new_entry,
                        )?;
                        if cross_parent {
                            if let Some(dotdot) = dotdot {
                                self.update_dotdot(dotdot, new_parent_dotdot)?;
                            }
                        }
                        self.mark_entry_deleted(
                            source.dir_cluster,
                            source.dir_sector_index,
                            source.dir_slot,
                        )?;
                        self.delete_lfn_sequence(source)?;
                        self.delete_lfn_sequence(record)?;
                        self.free_chain(record, destination_chain_len)
                    }
                    None if !cross_parent => {
                        // Same directory: rename in place (works in
                        // a full directory), then drop any LFN
                        // sequence the new short name invalidates.
                        // `..` is unchanged.
                        self.write_entry(
                            source.dir_cluster,
                            source.dir_sector_index,
                            source.dir_slot,
                            &new_entry,
                        )?;
                        self.delete_lfn_sequence(source)
                    }
                    None => {
                        // Across directories: publish into a free
                        // slot in the destination directory (growing
                        // it if full, as D59 creation does), fix up
                        // a moved directory's `..`, then delete the
                        // old entry.
                        let slot = match free_slot {
                            Some(slot) => slot,
                            None => self.grow_directory(new_parent.cluster)?,
                        };
                        if let Some(position) = slot.next {
                            self.reterminate_slot(position)?;
                        }
                        self.write_entry(
                            slot.cluster,
                            slot.sector_index,
                            slot.slot,
                            &new_entry,
                        )?;
                        if let Some(dotdot) = dotdot {
                            self.update_dotdot(dotdot, new_parent_dotdot)?;
                        }
                        self.mark_entry_deleted(
                            source.dir_cluster,
                            source.dir_sector_index,
                            source.dir_slot,
                        )?;
                        self.delete_lfn_sequence(source)
                    }
                }
            }
            NamePlan::Long(plan) => {
                // D64 long-name destination. The alias, slot plan,
                // and growth space are settled before the first
                // persistent change, like every check above. The
                // source (same-parent) and replaced destination
                // records disappear in this rename, so their names
                // do not collide with the generated alias; that also
                // lets a rename keep its alias.
                let exclude_source = if cross_parent {
                    None
                } else {
                    Some((
                        source.dir_cluster,
                        source.dir_sector_index,
                        source.dir_slot,
                    ))
                };
                let exclude_destination = destination.map(|record| {
                    (
                        record.dir_cluster,
                        record.dir_sector_index,
                        record.dir_slot,
                    )
                });
                let alias = self.generate_alias(
                    new_parent.cluster,
                    new_name,
                    exclude_source,
                    exclude_destination,
                )?;
                new_entry[..11].copy_from_slice(&alias);
                // Reuse an existing LFN sequence when one is long
                // enough: the replaced destination's, or (same
                // parent, no destination) the source's. Otherwise
                // allocate a fresh contiguous run in the destination
                // directory, growing it if needed; the source and
                // destination slots are live, so they are never part
                // of a fresh run.
                let reuse = match destination {
                    Some(record)
                        if record.lfn_count as usize >= plan.entries =>
                    {
                        Some((record, true))
                    }
                    None if !cross_parent
                        && source.lfn_count as usize >= plan.entries =>
                    {
                        Some((source, false))
                    }
                    _ => None,
                };
                match reuse {
                    Some((record, is_destination)) => {
                        // Write the new LFN entries into the tail of
                        // the reused sequence and the short entry
                        // into its slot, then mark the excess
                        // earlier LFN slots deleted. A crash before
                        // the excess deletion still reads the new
                        // name: the new last-flagged entry restarts
                        // LFN decoding, orphaning the excess.
                        let excess = record.lfn_count as usize - plan.entries;
                        let start = self
                            .advance_dir_slot(
                                (
                                    record.lfn_cluster,
                                    record.lfn_sector_index,
                                    record.lfn_slot,
                                ),
                                excess,
                            )?
                            .ok_or(FsError::CorruptFilesystem)?;
                        self.publish_lfn_record(start, None, &plan, &new_entry)?;
                        let mut cursor = Some((
                            record.lfn_cluster,
                            record.lfn_sector_index,
                            record.lfn_slot,
                        ));
                        for _ in 0..excess {
                            let (cluster, sector_index, slot) =
                                cursor.ok_or(FsError::CorruptFilesystem)?;
                            self.mark_entry_deleted(cluster, sector_index, slot)?;
                            cursor =
                                self.next_dir_slot(cluster, sector_index, slot)?;
                        }
                        if cross_parent {
                            if let Some(dotdot) = dotdot {
                                self.update_dotdot(dotdot, new_parent_dotdot)?;
                            }
                        }
                        if is_destination {
                            // The destination entry and LFN sequence
                            // were reused, not deleted; remove the
                            // source, then free the replaced chain.
                            self.mark_entry_deleted(
                                source.dir_cluster,
                                source.dir_sector_index,
                                source.dir_slot,
                            )?;
                            self.delete_lfn_sequence(source)?;
                            self.free_chain(record, destination_chain_len)
                        } else {
                            // The source entry and LFN sequence were
                            // reused in place; nothing else moves.
                            Ok(())
                        }
                    }
                    None => {
                        let count = plan.entries + 1;
                        let dir_plan =
                            self.plan_dir_run(new_parent.cluster, count)?;
                        let growth = dir_plan.growth_clusters();
                        if growth > 0
                            && self.count_free_clusters(growth)? < growth
                        {
                            return Err(FsError::OutOfSpace);
                        }
                        let (start, reterminate) = self.materialize_dir_run(
                            new_parent.cluster,
                            dir_plan,
                            count,
                        )?;
                        self.publish_lfn_record(
                            start,
                            reterminate,
                            &plan,
                            &new_entry,
                        )?;
                        if cross_parent {
                            if let Some(dotdot) = dotdot {
                                self.update_dotdot(dotdot, new_parent_dotdot)?;
                            }
                        }
                        self.mark_entry_deleted(
                            source.dir_cluster,
                            source.dir_sector_index,
                            source.dir_slot,
                        )?;
                        self.delete_lfn_sequence(source)?;
                        match destination {
                            Some(record) => {
                                self.mark_entry_deleted(
                                    record.dir_cluster,
                                    record.dir_sector_index,
                                    record.dir_slot,
                                )?;
                                self.delete_lfn_sequence(record)?;
                                self.free_chain(record, destination_chain_len)
                            }
                            None => Ok(()),
                        }
                    }
                }
            }
        }
    }
    /// Create a new subdirectory (D62 `mkdirat`) in an existing parent
    /// directory. The final component must be a valid 8.3 name or,
    /// since D64, a valid long name (see `classify_name`), and must
    /// not already exist under any case, long name, or alias
    /// (`AlreadyExists`, including `.`/`..` and the root itself). A
    /// long name is published as an LFN entry sequence plus a
    /// generated alias in a contiguous slot run in the parent. A
    /// trailing slash is accepted, as on Linux. A
    /// read-only-attribute parent directory is `ReadOnly`, matching
    /// the D58-D61 write policy on this volume.
    ///
    /// One cluster is allocated for the new directory, zeroed, and
    /// given `.` (itself) and `..` (the parent, or 0 when the parent
    /// is the root, per the FAT specification) entries before the
    /// parent entry is published last (for a long name, its LFN
    /// entries first and the short entry last of all), so a crash or
    /// I/O error mid-mkdir can only orphan clusters or LFN entries —
    /// never publish a directory entry pointing at stale bytes. A
    /// full parent directory grows (D59 growth; D64 may need several
    /// clusters for a long LFN run); the clusters needed for the new
    /// directory and any parent growth are counted before the first
    /// persistent change, so `OutOfSpace` leaves the volume unchanged.
    /// Timestamps stay zero; the filesystem layer has no wall clock yet.
    fn mkdir_data(&mut self, path: &str) -> Result<(), FsError> {
        if path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }
        if path.is_empty() {
            return Err(FsError::NotFound);
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            // The root directory itself already exists.
            return Err(FsError::AlreadyExists);
        }
        let (parent_path, name) = match trimmed.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", trimmed),
        };
        let parent = self.resolve_path(parent_path)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        if name == "." || name == ".." {
            return Err(FsError::AlreadyExists);
        }
        let name_plan = Self::classify_name(name)?;
        match self.find_child(parent.cluster, name) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        if parent.attributes & 0x01 != 0 {
            return Err(FsError::ReadOnly);
        }
        // Validate the parent chain and count every cluster this
        // mkdir needs (the new directory, plus parent growth when
        // the parent has no room) before the first persistent
        // change. For a long name the alias and slot run are also
        // settled here.
        self.chain_shape(parent.cluster)?;
        enum ParentSlot {
            Short(Option<FreeDirSlot>),
            Long(LfnPlan, DirRunPlan),
        }
        let (rendered, parent_slot, growth) = match name_plan {
            NamePlan::Short(rendered) => {
                let slot = self.find_free_slot(parent.cluster)?;
                let growth = if slot.is_some() { 0 } else { 1 };
                (rendered, ParentSlot::Short(slot), growth)
            }
            NamePlan::Long(plan) => {
                let alias =
                    self.generate_alias(parent.cluster, name, None, None)?;
                let dir_plan =
                    self.plan_dir_run(parent.cluster, plan.entries + 1)?;
                let growth = dir_plan.growth_clusters();
                (alias, ParentSlot::Long(plan, dir_plan), growth)
            }
        };
        let needed = growth + 1;
        if self.count_free_clusters(needed)? < needed {
            return Err(FsError::OutOfSpace);
        }
        // Allocate and initialise the new directory cluster first;
        // it stays unreachable until the parent entry is published.
        let cluster = self
            .find_free_cluster(self.next_free_hint)?
            .ok_or(FsError::OutOfSpace)?;
        self.set_fat_entry(cluster, FAT32_MASK)?;
        self.zero_cluster(cluster)?;
        let parent_cluster = if parent.cluster == self.root_cluster {
            0
        } else {
            parent.cluster
        };
        let mut sector = [0u8; SECTOR_SIZE];
        for (index, (entry_name, entry_cluster)) in [
            (b".          ", cluster),
            (b"..         ", parent_cluster),
        ]
        .iter()
        .enumerate()
        {
            let offset = index * 32;
            sector[offset..offset + 11].copy_from_slice(*entry_name);
            sector[offset + 11] = 0x10; // directory
            sector[offset + 20..offset + 22]
                .copy_from_slice(&((entry_cluster >> 16) as u16).to_le_bytes());
            sector[offset + 26..offset + 28]
                .copy_from_slice(&(*entry_cluster as u16).to_le_bytes());
        }
        self.write_cluster_sector(cluster, 0, &sector)?;
        self.next_free_hint = if cluster >= self.max_cluster()? {
            2
        } else {
            cluster + 1
        };
        // Publish the parent entry last, growing the parent
        // directory first when planned (its new clusters are zeroed
        // and linked by `grow_directory_clusters`, so the directory
        // stays valid throughout). For a long name the LFN entries
        // are written before the short entry.
        let mut entry = [0u8; 32];
        entry[..11].copy_from_slice(&rendered);
        entry[11] = 0x10; // directory, writable
        entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        match parent_slot {
            ParentSlot::Short(slot) => {
                let slot = match slot {
                    Some(slot) => slot,
                    None => self.grow_directory(parent.cluster)?,
                };
                if let Some(position) = slot.next {
                    self.reterminate_slot(position)?;
                }
                self.write_entry(slot.cluster, slot.sector_index, slot.slot, &entry)?;
            }
            ParentSlot::Long(plan, dir_plan) => {
                let count = plan.entries + 1;
                let (start, reterminate) =
                    self.materialize_dir_run(parent.cluster, dir_plan, count)?;
                self.publish_lfn_record(start, reterminate, &plan, &entry)?;
            }
        }
        self.invalidate_fsinfo()
    }

    /// Verify a directory holds no live entries other than `.`/`..`
    /// (deleted slots are fine) before D62 `rmdir` removes it. Any
    /// other live entry — including an orphan LFN sequence or a
    /// volume label — is `DirectoryNotEmpty`; malformed entries and
    /// cyclic chains are `CorruptFilesystem`. Nothing is changed.
    fn check_directory_empty(&mut self, directory_cluster: u32) -> Result<(), FsError> {
        let max_cluster = self.max_cluster()?;
        if directory_cluster < 2 || directory_cluster > max_cluster {
            return Err(FsError::CorruptFilesystem);
        }
        let mut cluster = directory_cluster;
        let mut fast = Some(directory_cluster);
        let mut sector = [0u8; SECTOR_SIZE];
        for _ in 0..self.cluster_count {
            for sector_index in 0..self.sectors_per_cluster {
                self.read_cluster_sector(cluster, sector_index, &mut sector)?;
                for slot in 0..16usize {
                    let offset = slot * 32;
                    let entry = &sector[offset..offset + 32];
                    match entry[0] {
                        0 => return Ok(()),
                        0xE5 => continue,
                        _ => {}
                    }
                    if entry[11] == 0x0F || entry[11] & 0x08 != 0 {
                        // A live LFN sequence or volume label: the
                        // directory is not provably empty.
                        return Err(FsError::DirectoryNotEmpty);
                    }
                    if entry[11] & 0xC0 != 0 {
                        return Err(FsError::CorruptFilesystem);
                    }
                    let record = FatDirRecord::from_bytes(entry)?;
                    if (record.is_dot() || record.is_dotdot()) && !record.is_directory() {
                        return Err(FsError::CorruptFilesystem);
                    }
                    if record.is_directory() {
                        if record.size != 0 {
                            return Err(FsError::CorruptFilesystem);
                        }
                        if record.cluster == 0 {
                            if !record.is_dotdot() {
                                return Err(FsError::CorruptFilesystem);
                            }
                        } else if record.cluster < 2 || record.cluster > max_cluster {
                            return Err(FsError::CorruptFilesystem);
                        }
                        if record.is_dot() && record.cluster != directory_cluster {
                            return Err(FsError::CorruptFilesystem);
                        }
                    } else if record.cluster == 0 {
                        if record.size != 0 {
                            return Err(FsError::CorruptFilesystem);
                        }
                    } else if record.cluster < 2 || record.cluster > max_cluster {
                        return Err(FsError::CorruptFilesystem);
                    }
                    if !record.is_dot() && !record.is_dotdot() {
                        return Err(FsError::DirectoryNotEmpty);
                    }
                }
            }
            match self.next_cluster(cluster)? {
                Some(next) => {
                    self.check_chain_cycle(&mut fast, next)?;
                    cluster = next;
                }
                None => return Ok(()),
            }
        }
        Err(FsError::CorruptFilesystem)
    }

    /// Remove an empty directory (D62 `unlinkat` with `AT_REMOVEDIR`
    /// and legacy `rmdir`): remove its short entry and any validated
    /// preceding LFN sequence, then free its whole cluster chain.
    /// Ordering is entry-first, exactly as D60 unlink, so a crash
    /// mid-rmdir can only orphan LFN entries or clusters. The chain,
    /// the LFN slots, and emptiness are fully validated before the
    /// first persistent change, so a corrupt or non-empty directory
    /// is left unchanged. A regular file is `NotDirectory` (with or
    /// without a trailing slash; a trailing slash on the directory
    /// itself is accepted, as on Linux), the root and a final
    /// `.`/`..` component are `InvalidPath`, and a read-only-attribute
    /// directory or parent is `ReadOnly`, matching D58-D61 write
    /// policy on this volume.
    fn rmdir_data(&mut self, path: &str) -> Result<(), FsError> {
        if path.as_bytes().contains(&0) {
            return Err(FsError::InvalidPath);
        }
        if path.is_empty() {
            return Err(FsError::NotFound);
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            // The root directory itself cannot be removed.
            return Err(FsError::InvalidPath);
        }
        let (parent_path, name) = match trimmed.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", trimmed),
        };
        let parent = self.resolve_path(parent_path)?;
        if !parent.is_directory() {
            return Err(FsError::NotDirectory);
        }
        if name == "." || name == ".." {
            return Err(FsError::InvalidPath);
        }
        let record = self.find_child(parent.cluster, name)?;
        if !record.is_directory() || record.dir_cluster == 0 {
            return Err(FsError::NotDirectory);
        }
        if record.attributes & 0x01 != 0 || parent.attributes & 0x01 != 0 {
            return Err(FsError::ReadOnly);
        }
        // Validate the whole chain, the LFN slots, the entry itself,
        // and emptiness before the first persistent change.
        let (chain_len, _) = self.chain_shape(record.cluster)?;
        if chain_len == 0 {
            return Err(FsError::CorruptFilesystem);
        }
        self.validate_lfn_slots(record)?;
        self.read_verified_entry(record)?;
        self.check_directory_empty(record.cluster)?;
        // Entry first, then its LFN sequence, then the cluster chain.
        self.mark_entry_deleted(record.dir_cluster, record.dir_sector_index, record.dir_slot)?;
        self.delete_lfn_sequence(record)?;
        self.free_chain(record, chain_len)
    }
}

/// One directory slot location: (cluster, sector index, slot).
type DirPos = (u32, u32, u16);

/// A validated long name ready to publish (D64): its UTF-16 units
/// and how many LFN entries they need, terminator included.
#[derive(Clone, Copy)]
struct LfnPlan {
    units: [u16; 255],
    len: usize,
    entries: usize,
}

/// How a requested name will be created (D64 `classify_name`).
enum NamePlan {
    /// Fits 8.3: short entry only, rendered on-disk name.
    Short([u8; 11]),
    /// Needs an LFN entry sequence plus a generated alias.
    Long(LfnPlan),
}

/// Result of `find_free_run` (D64).
enum FreeRunSearch {
    Found {
        start: DirPos,
        reterminate: Option<DirPos>,
    },
    NotFound {
        /// Start of the trailing partial free run when it contains
        /// the terminator; a grown run must start there.
        trailing_terminator_start: Option<DirPos>,
    },
}

/// Where an LFN sequence plus short entry will live (D64
/// `plan_dir_run`), decided before any persistent change.
enum DirRunPlan {
    Existing {
        start: DirPos,
        reterminate: Option<DirPos>,
    },
    Grow {
        clusters: u64,
        trailing_start: Option<DirPos>,
    },
}

impl DirRunPlan {
    /// Clusters the caller must pre-count against free space.
    fn growth_clusters(&self) -> u64 {
        match self {
            DirRunPlan::Existing { .. } => 0,
            DirRunPlan::Grow { clusters, .. } => *clusters,
        }
    }
}

/// A reusable directory slot found by `find_free_slot`/`grow_directory`.
struct FreeDirSlot {
    cluster: u32,
    sector_index: u32,
    slot: u16,
    /// Slot after a converted terminator, to re-terminate; `None` for a
    /// deleted slot or a freshly zeroed directory cluster.
    next: Option<(u32, u32, u16)>,
}

impl<D: BlockDevice> crate::vfs::FileSystem for Fat32<D> {
    fn filesystem_type(&self) -> &'static str {
        "FAT32"
    }

    fn stat(&mut self, path: &str, metadata: &mut crate::vfs::Metadata) -> Result<(), FsError> {
        use crate::vfs::{Metadata, NodeKind};

        let record = self.resolve_path(path)?;

        *metadata = Metadata {
            kind: if record.is_directory() {
                NodeKind::Directory
            } else {
                NodeKind::File
            },
            size: record.size as u64,
            read_only: record.attributes & 0x01 != 0,
            inode: record.inode,
            blocks_512: self.allocated_blocks_512(record)?,
        };

        Ok(())
    }

    fn read(&mut self, path: &str, offset: u64, buffer: &mut [u8]) -> Result<usize, FsError> {
        let record = self.resolve_path(path)?;
        self.read_file_data(record, offset, buffer)
    }

    fn write(&mut self, path: &str, offset: u64, data: &[u8]) -> Result<usize, FsError> {
        let record = self.resolve_path(path)?;
        self.write_file_data(record, offset, data)
    }

    fn create_file(&mut self, path: &str) -> Result<(), FsError> {
        self.create_file_data(path)
    }

    fn truncate(&mut self, path: &str) -> Result<(), FsError> {
        let record = self.resolve_path(path)?;
        self.truncate_file_data(record)
    }

    fn unlink(&mut self, path: &str) -> Result<(), FsError> {
        self.unlink_file_data(path)
    }

    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        self.mkdir_data(path)
    }

    fn rmdir(&mut self, path: &str) -> Result<(), FsError> {
        self.rmdir_data(path)
    }

    fn rename(
        &mut self,
        old_path: &str,
        new_path: &str,
        replace: bool,
    ) -> Result<(), FsError> {
        self.rename_data(old_path, new_path, replace)
    }

    fn flush(&mut self) -> Result<(), FsError> {
        self.device.flush().map_err(|_| FsError::IoError)
    }

    fn read_dir(
        &mut self,
        path: &str,
        index: u32,
        entry: &mut crate::vfs::DirectoryEntry,
    ) -> Result<bool, FsError> {
        let record = self.resolve_path(path)?;

        if !record.is_directory() {
            return Err(FsError::NotDirectory);
        }

        match self.scan_directory(record.cluster, Some(index), None)? {
            Some(found) => {
                Self::export_directory_entry(found, entry);
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::BlockError;
    use crate::vfs::FileSystem;
    use std::vec;
    use std::vec::Vec;

    struct MemDisk(Vec<u8>);

    impl BlockDevice for MemDisk {
        fn sector_count(&self) -> u64 {
            (self.0.len() / SECTOR_SIZE) as u64
        }
        fn read_sector(&mut self, lba: u64, buffer: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError> {
            let start = lba as usize * SECTOR_SIZE;
            buffer.copy_from_slice(&self.0[start..start + SECTOR_SIZE]);
            Ok(())
        }
        fn write_sector(&mut self, lba: u64, buffer: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
            let start = lba as usize * SECTOR_SIZE;
            self.0[start..start + SECTOR_SIZE].copy_from_slice(buffer);
            Ok(())
        }
    }

    // Geometry: reserved sectors 0..2 (boot + FSInfo), FAT0 at 2, FAT1
    // at 3, data from sector 4, one sector per cluster, 32 clusters
    // (ids 2..=33), root directory in cluster 2. The disk starts filled
    // with 0xAA so tests can prove newly exposed bytes were zeroed.
    const TOTAL_SECTORS: usize = 36;

    fn set_fat(disk: &mut [u8], fat_sector: usize, cluster: u32, value: u32) {
        let offset = fat_sector * SECTOR_SIZE + cluster as usize * 4;
        disk[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn fat_value(disk: &[u8], fat_sector: usize, cluster: u32) -> u32 {
        let offset = fat_sector * SECTOR_SIZE + cluster as usize * 4;
        u32_at(disk, offset) & FAT32_MASK
    }

    fn set_entry(
        disk: &mut [u8],
        dir_sector: usize,
        slot: usize,
        name: &[u8; 11],
        attributes: u8,
        cluster: u32,
        size: u32,
    ) {
        let offset = dir_sector * SECTOR_SIZE + slot * 32;
        disk[offset..offset + 32].fill(0);
        disk[offset..offset + 11].copy_from_slice(name);
        disk[offset + 11] = attributes;
        disk[offset + 20..offset + 22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        disk[offset + 26..offset + 28].copy_from_slice(&(cluster as u16).to_le_bytes());
        disk[offset + 28..offset + 32].copy_from_slice(&size.to_le_bytes());
    }

    fn short_checksum(name: &[u8; 11]) -> u8 {
        let mut sum = 0u8;
        for byte in name {
            sum = sum.rotate_right(1).wrapping_add(*byte);
        }
        sum
    }

    /// Plant one LFN entry for `name` (UTF-16 units, without terminator)
    /// at a directory slot. `sequence` is 1-based; the physically first
    /// entry carries the last-entry flag.
    fn set_lfn_entry(
        disk: &mut [u8],
        dir_sector: usize,
        slot: usize,
        name: &[u16],
        sequence: usize,
        total: usize,
        checksum: u8,
    ) {
        const POSITIONS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        let offset = dir_sector * SECTOR_SIZE + slot * 32;
        disk[offset..offset + 32].fill(0);
        disk[offset] = sequence as u8 | if sequence == total { 0x40 } else { 0 };
        disk[offset + 11] = 0x0F;
        disk[offset + 13] = checksum;
        for (index, position) in POSITIONS.iter().enumerate() {
            let unit_index = (sequence - 1) * 13 + index;
            let unit = if unit_index < name.len() {
                name[unit_index]
            } else if unit_index == name.len() {
                0
            } else {
                0xFFFF
            };
            disk[offset + position..offset + position + 2]
                .copy_from_slice(&unit.to_le_bytes());
        }
    }

    fn fixture(fat_mirroring: bool, active_fat: u32) -> Fat32<MemDisk> {
        let mut disk = vec![0xAAu8; TOTAL_SECTORS * SECTOR_SIZE];
        // FSInfo sector 1 with valid signatures and a stale free count.
        disk[SECTOR_SIZE..2 * SECTOR_SIZE].fill(0);
        let fsinfo = SECTOR_SIZE;
        disk[fsinfo..fsinfo + 4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        disk[fsinfo + 484..fsinfo + 488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        disk[fsinfo + 488..fsinfo + 492].copy_from_slice(&30u32.to_le_bytes());
        disk[fsinfo + 492..fsinfo + 496].copy_from_slice(&5u32.to_le_bytes());
        disk[fsinfo + 508..fsinfo + 512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
        // Both FATs start identical: clusters 2 (root), 3, 4, 5 in use.
        for fat_sector in [2usize, 3] {
            disk[fat_sector * SECTOR_SIZE..(fat_sector + 1) * SECTOR_SIZE].fill(0);
            set_fat(&mut disk, fat_sector, 0, 0x0FFF_FFF8);
            set_fat(&mut disk, fat_sector, 1, 0xFFFF_FFFF);
            for cluster in [2u32, 3, 4, 5] {
                set_fat(&mut disk, fat_sector, cluster, FAT32_MASK);
            }
        }
        // Root directory (cluster 2 -> sector 4).
        disk[4 * SECTOR_SIZE..5 * SECTOR_SIZE].fill(0);
        set_entry(&mut disk, 4, 0, b"WRITE   TXT", 0x20, 3, 5);
        set_entry(&mut disk, 4, 1, b"EMPTY   TXT", 0x20, 0, 0);
        set_entry(&mut disk, 4, 2, b"RO      TXT", 0x21, 4, 3);
        set_entry(&mut disk, 4, 3, b"SUBDIR     ", 0x10, 5, 0);
        disk[5 * SECTOR_SIZE..5 * SECTOR_SIZE + 5].copy_from_slice(b"hello");
        disk[6 * SECTOR_SIZE..6 * SECTOR_SIZE + 3].copy_from_slice(b"ro!");
        // Subdirectory (cluster 5 -> sector 7) with an empty inner file.
        disk[7 * SECTOR_SIZE..8 * SECTOR_SIZE].fill(0);
        set_entry(&mut disk, 7, 0, b".          ", 0x10, 5, 0);
        set_entry(&mut disk, 7, 1, b"..         ", 0x10, 0, 0);
        set_entry(&mut disk, 7, 2, b"INNER   TXT", 0x20, 0, 0);

        Fat32 {
            device: MemDisk(disk),
            partition: Partition {
                type_guid: [0; 16],
                unique_guid: [0; 16],
                first_lba: 0,
                last_lba: TOTAL_SECTORS as u64 - 1,
            },
            sectors_per_cluster: 1,
            sectors_per_fat: 1,
            first_fat_sector: 2 + active_fat,
            reserved_sectors: 2,
            fat_count: 2,
            active_fat,
            fat_mirroring,
            fsinfo_sector: Some(1),
            next_free_hint: 2,
            total_sectors: TOTAL_SECTORS as u32,
            first_data_sector: 4,
            cluster_count: 32,
            root_cluster: 2,
        }
    }

    fn read_all(fs: &mut Fat32<MemDisk>, path: &str) -> Vec<u8> {
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        fs.stat(path, &mut metadata).unwrap();
        let mut buffer = vec![0u8; metadata.size as usize];
        let count = fs.read(path, 0, &mut buffer).unwrap();
        assert_eq!(count, buffer.len());
        buffer
    }

    #[test]
    fn append_grows_across_clusters_and_mirrors_fat() {
        let mut fs = fixture(true, 0);
        let payload: Vec<u8> = (0..1200u32).map(|i| (i % 251) as u8).collect();
        let written = fs.write("WRITE.TXT", 5, &payload).unwrap();
        assert_eq!(written, 1200);

        let contents = read_all(&mut fs, "WRITE.TXT");
        assert_eq!(contents.len(), 1205);
        assert_eq!(&contents[..5], b"hello");
        assert_eq!(&contents[5..], &payload[..]);

        // Chain 3 -> 6 -> 7 -> EOC in both mirrored FATs.
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 3), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 7);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), FAT32_MASK);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 8), 0);
        }
        // FSInfo free count invalidated, next-free hint recorded.
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 492), 8);
    }

    #[test]
    fn empty_file_gains_first_cluster_and_gap_is_zeroed() {
        let mut fs = fixture(true, 0);
        let written = fs.write("EMPTY.TXT", 600, b"end").unwrap();
        assert_eq!(written, 3);

        let contents = read_all(&mut fs, "EMPTY.TXT");
        assert_eq!(contents.len(), 603);
        assert!(contents[..600].iter().all(|&byte| byte == 0));
        assert_eq!(&contents[600..], b"end");
        // First cluster published in the directory entry.
        assert_eq!(fat_value(&fs.device.0, 2, 6), 7);
        assert_eq!(fat_value(&fs.device.0, 2, 7), FAT32_MASK);
    }

    #[test]
    fn growth_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        // Sparse growth far beyond the volume's free clusters.
        assert_eq!(
            fs.write("EMPTY.TXT", 100_000, b"x"),
            Err(FsError::OutOfSpace)
        );
        // Past the FAT32 size limit.
        assert_eq!(
            fs.write("EMPTY.TXT", u32::MAX as u64, b"x"),
            Err(FsError::FileTooLarge)
        );
        assert_eq!(fs.device.0, before);
        // Read-only files and directories still refuse writes.
        assert_eq!(fs.write("RO.TXT", 3, b"x"), Err(FsError::ReadOnly));
        assert_eq!(fs.write("SUBDIR", 0, b"x"), Err(FsError::IsDirectory));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn overwrite_and_preallocated_growth_allocate_nothing() {
        let mut fs = fixture(true, 0);
        // Preallocate cluster 6 onto WRITE.TXT's chain (size stays 5).
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 3, 6);
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
        }
        assert_eq!(fs.write("WRITE.TXT", 0, b"HELLO").unwrap(), 5);
        assert_eq!(fs.write("WRITE.TXT", 400, b"x").unwrap(), 1);

        let contents = read_all(&mut fs, "WRITE.TXT");
        assert_eq!(contents.len(), 401);
        assert_eq!(&contents[..5], b"HELLO");
        assert!(contents[5..400].iter().all(|&byte| byte == 0));
        assert_eq!(contents[400], b'x');
        // No further allocation happened.
        assert_eq!(fat_value(&fs.device.0, 2, 7), 0);
    }

    #[test]
    fn subdirectory_file_growth_updates_its_entry() {
        let mut fs = fixture(true, 0);
        assert_eq!(
            fs.write("SUBDIR/INNER.TXT", 0, b"inner-data").unwrap(),
            10
        );
        assert_eq!(read_all(&mut fs, "SUBDIR/INNER.TXT"), b"inner-data");
        // Root files are untouched.
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn create_makes_empty_file_that_grows_on_write() {
        let mut fs = fixture(true, 0);
        fs.create_file("NEW.TXT").unwrap();
        assert_eq!(read_all(&mut fs, "NEW.TXT"), b"");
        // Case-insensitive: the same name in another case already exists.
        assert_eq!(fs.create_file("new.txt"), Err(FsError::AlreadyExists));
        assert_eq!(fs.write("NEW.TXT", 0, b"created").unwrap(), 7);
        assert_eq!(read_all(&mut fs, "new.txt"), b"created");
        // Lower-case creation renders an upper-case 8.3 entry.
        fs.create_file("lower.txt").unwrap();
        assert_eq!(fs.write("LOWER.TXT", 0, b"lc").unwrap(), 2);
        assert_eq!(read_all(&mut fs, "lower.txt"), b"lc");
        // Creation inside an existing subdirectory.
        fs.create_file("SUBDIR/INNER2.TXT").unwrap();
        assert_eq!(fs.write("SUBDIR/INNER2.TXT", 0, b"deep").unwrap(), 4);
        assert_eq!(read_all(&mut fs, "SUBDIR/INNER2.TXT"), b"deep");
        // Existing files are untouched.
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn create_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        assert_eq!(fs.create_file("WRITE.TXT"), Err(FsError::AlreadyExists));
        assert_eq!(fs.create_file("SUBDIR"), Err(FsError::AlreadyExists));
        assert_eq!(fs.create_file("/"), Err(FsError::AlreadyExists));
        // Long names are created since D64 (see the long-name tests
        // below); genuinely invalid names still fail: illegal
        // characters, reserved device stems even with a long
        // suffix, trailing dot/space, and past 255 UTF-16 units.
        assert_eq!(
            fs.create_file("BAD:NAME.TXT"),
            Err(FsError::InvalidPath)
        );
        assert_eq!(fs.create_file("CON.TXT"), Err(FsError::InvalidPath));
        assert_eq!(
            fs.create_file("CON.longname"),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.create_file("trailingdot."),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.create_file("trailingspace "),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.create_file(&"a".repeat(256)),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.create_file("NOPE/NEW.TXT"), Err(FsError::NotFound));
        assert_eq!(
            fs.create_file("WRITE.TXT/NEW.TXT"),
            Err(FsError::NotDirectory)
        );
        assert_eq!(fs.create_file("NEWDIR/"), Err(FsError::IsDirectory));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn create_reuses_deleted_slot_and_reterminates() {
        let mut fs = fixture(true, 0);
        // Delete EMPTY.TXT (root slot 1) and plant a stale entry after
        // the terminator at root slot 4; bytes there are undefined and
        // must not become visible when slot 4 is converted.
        fs.device.0[4 * SECTOR_SIZE + 32] = 0xE5;
        set_entry(&mut fs.device.0, 4, 5, b"GHOST   TXT", 0x20, 0, 0);
        fs.create_file("REUSED.TXT").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 32..4 * SECTOR_SIZE + 43],
            b"REUSED  TXT"
        );
        fs.create_file("ATEND.TXT").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 4 * 32..4 * SECTOR_SIZE + 4 * 32 + 11],
            b"ATEND   TXT"
        );
        // The stale slot after the converted terminator is re-terminated.
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 5 * 32], 0);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("GHOST.TXT", &mut metadata), Err(FsError::NotFound));
        assert_eq!(read_all(&mut fs, "ATEND.TXT"), b"");
    }

    #[test]
    fn create_grows_full_directory_or_reports_no_space() {
        let mut fs = fixture(true, 0);
        // Fill every root slot; no deleted entry, no terminator.
        for slot in 4..16usize {
            let mut name = *b"FILLER  TXT";
            name[6] = b'0' + (slot / 10) as u8;
            name[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &name, 0x20, 0, 0);
        }
        fs.create_file("NEW.TXT").unwrap();
        // Root chain grew 2 -> 6 and the entry lives in the new cluster.
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 2), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        assert_eq!(read_all(&mut fs, "NEW.TXT"), b"");
        assert_eq!(fs.write("NEW.TXT", 0, b"grown-dir").unwrap(), 9);
        assert_eq!(read_all(&mut fs, "NEW.TXT"), b"grown-dir");

        // With no free cluster anywhere, a full directory cannot grow
        // and the volume is left byte-identical.
        let mut fs = fixture(true, 0);
        for slot in 4..16usize {
            let mut name = *b"FILLER  TXT";
            name[6] = b'0' + (slot / 10) as u8;
            name[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &name, 0x20, 0, 0);
        }
        for fat_sector in [2usize, 3] {
            for cluster in 6..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(fs.create_file("NEW.TXT"), Err(FsError::OutOfSpace));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn truncate_frees_chain_and_file_can_grow_again() {
        let mut fs = fixture(true, 0);
        let payload: Vec<u8> = (0..1200u32).map(|i| (i % 251) as u8).collect();
        fs.write("WRITE.TXT", 5, &payload).unwrap();
        fs.truncate("WRITE.TXT").unwrap();
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"");
        // Whole chain freed in both mirrored FATs; FSInfo invalidated.
        for fat_sector in [2usize, 3] {
            for cluster in [3u32, 6, 7] {
                assert_eq!(fat_value(&fs.device.0, fat_sector, cluster), 0);
            }
        }
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        // The truncated file grows again from a clean first cluster.
        assert_eq!(fs.write("WRITE.TXT", 0, b"again").unwrap(), 5);
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"again");
        // Truncating an empty file is a no-op success.
        fs.truncate("EMPTY.TXT").unwrap();
        // Read-only files and directories refuse, unchanged.
        let before = fs.device.0.clone();
        assert_eq!(fs.truncate("RO.TXT"), Err(FsError::ReadOnly));
        assert_eq!(fs.truncate("SUBDIR"), Err(FsError::IsDirectory));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn unlink_frees_chain_and_name_can_be_recreated() {
        let mut fs = fixture(true, 0);
        let payload: Vec<u8> = (0..1200u32).map(|i| (i % 251) as u8).collect();
        fs.write("WRITE.TXT", 5, &payload).unwrap();
        fs.unlink("WRITE.TXT").unwrap();
        // Entry marked deleted, whole chain freed in both mirrored
        // FATs, FSInfo free count invalidated.
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        for fat_sector in [2usize, 3] {
            for cluster in [3u32, 6, 7] {
                assert_eq!(fat_value(&fs.device.0, fat_sector, cluster), 0);
            }
        }
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("WRITE.TXT", &mut metadata), Err(FsError::NotFound));
        // Other files are untouched, and the name can be recreated
        // (reusing the deleted slot) and written again.
        assert_eq!(read_all(&mut fs, "RO.TXT"), b"ro!");
        fs.create_file("WRITE.TXT").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE..4 * SECTOR_SIZE + 11],
            b"WRITE   TXT"
        );
        assert_eq!(fs.write("WRITE.TXT", 0, b"back").unwrap(), 4);
        assert_eq!(read_all(&mut fs, "write.txt"), b"back");
    }

    #[test]
    fn unlink_removes_lfn_sequence_with_short_entry() {
        let mut fs = fixture(true, 0);
        // "long file name.txt" (18 units, two LFN entries) -> LONGFI~1TXT
        // in root slots 4, 5, 6, data in cluster 6 (sector 8).
        let name: Vec<u16> = "long file name.txt".encode_utf16().collect();
        let checksum = short_checksum(b"LONGFI~1TXT");
        set_lfn_entry(&mut fs.device.0, 4, 4, &name, 2, 2, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 5, &name, 1, 2, checksum);
        set_entry(&mut fs.device.0, 4, 6, b"LONGFI~1TXT", 0x20, 6, 4);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 4].copy_from_slice(b"data");
        assert_eq!(read_all(&mut fs, "long file name.txt"), b"data");

        fs.unlink("long file name.txt").unwrap();
        // Short entry and both LFN entries are marked deleted and the
        // data cluster is freed in both FATs.
        for slot in [4usize, 5, 6] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("long file name.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.stat("LONGFI~1.TXT", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
        // Creation reuses the first deleted (LFN) slot.
        fs.create_file("NEW.TXT").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 4 * 32..4 * SECTOR_SIZE + 4 * 32 + 11],
            b"NEW     TXT"
        );
    }

    #[test]
    fn unlink_lfn_sequence_spanning_directory_cluster_boundary() {
        let mut fs = fixture(true, 0);
        // Fill root slots 4..14, put the LFN sequence in the last two
        // slots of the root cluster, grow the root chain 2 -> 6
        // (sector 8) and put the short entry in its first slot. The
        // file data lives in cluster 7 (sector 9).
        for slot in 4..14usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &filler, 0x20, 0, 0);
        }
        let name: Vec<u16> = "long file name.txt".encode_utf16().collect();
        let checksum = short_checksum(b"LONGFI~1TXT");
        set_lfn_entry(&mut fs.device.0, 4, 14, &name, 2, 2, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 15, &name, 1, 2, checksum);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 2, 6);
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
            set_fat(&mut fs.device.0, fat_sector, 7, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 8, 0, b"LONGFI~1TXT", 0x20, 7, 3);
        fs.device.0[9 * SECTOR_SIZE..9 * SECTOR_SIZE + 3].copy_from_slice(b"lf!");
        assert_eq!(read_all(&mut fs, "long file name.txt"), b"lf!");

        fs.unlink("long file name.txt").unwrap();
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 14 * 32], 0xE5);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 15 * 32], 0xE5);
        assert_eq!(fs.device.0[8 * SECTOR_SIZE], 0xE5);
        for fat_sector in [2usize, 3] {
            // File cluster freed; the directory chain is not shrunk.
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 2), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("long file name.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn unlink_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        assert_eq!(fs.unlink("NOPE.TXT"), Err(FsError::NotFound));
        assert_eq!(fs.unlink("NOPE/INNER.TXT"), Err(FsError::NotFound));
        assert_eq!(fs.unlink("SUBDIR"), Err(FsError::IsDirectory));
        assert_eq!(fs.unlink("SUBDIR/"), Err(FsError::IsDirectory));
        assert_eq!(fs.unlink("/"), Err(FsError::IsDirectory));
        assert_eq!(fs.unlink("RO.TXT"), Err(FsError::ReadOnly));
        assert_eq!(fs.unlink("WRITE.TXT/"), Err(FsError::NotDirectory));
        assert_eq!(fs.unlink("."), Err(FsError::InvalidPath));
        assert_eq!(fs.unlink("SUBDIR/."), Err(FsError::InvalidPath));
        assert_eq!(fs.unlink("SUBDIR/.."), Err(FsError::InvalidPath));
        assert_eq!(fs.device.0, before);

        // A corrupt (cyclic) chain is refused before any change.
        let mut fs = fixture(true, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 3, 3);
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.unlink("WRITE.TXT"),
            Err(FsError::CorruptFilesystem)
        );
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn unlink_empty_and_subdirectory_files() {
        let mut fs = fixture(true, 0);
        // Empty file: no chain to free, entry deletion only.
        fs.unlink("EMPTY.TXT").unwrap();
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 32], 0xE5);
        // Subdirectory file with data.
        assert_eq!(fs.write("SUBDIR/INNER.TXT", 0, b"inner").unwrap(), 5);
        fs.unlink("SUBDIR/INNER.TXT").unwrap();
        assert_eq!(fs.device.0[7 * SECTOR_SIZE + 2 * 32], 0xE5);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("SUBDIR/INNER.TXT", &mut metadata),
            Err(FsError::NotFound)
        );
        // The subdirectory itself and root files remain.
        fs.stat("SUBDIR", &mut metadata).unwrap();
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
        // Deleting again is NotFound.
        assert_eq!(fs.unlink("EMPTY.TXT"), Err(FsError::NotFound));
    }


    #[test]
    fn rename_same_directory_in_place_and_onto_itself() {
        let mut fs = fixture(true, 0);
        fs.rename("WRITE.TXT", "RENAMED.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "RENAMED.TXT"), b"hello");
        assert_eq!(read_all(&mut fs, "renamed.txt"), b"hello");
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("WRITE.TXT", &mut metadata), Err(FsError::NotFound));
        // In place: the same slot now carries the new name, chain intact.
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE..4 * SECTOR_SIZE + 11],
            b"RENAMED TXT"
        );
        assert_eq!(fat_value(&fs.device.0, 2, 3), FAT32_MASK);
        // Renaming onto itself (any case, even read-only) is a no-op.
        let before = fs.device.0.clone();
        fs.rename("RENAMED.TXT", "renamed.txt", true).unwrap();
        fs.rename("RO.TXT", "ro.txt", false).unwrap();
        assert_eq!(fs.device.0, before);
        // Empty files rename too, and a full directory still renames
        // in place without needing a free slot or growth.
        fs.rename("EMPTY.TXT", "STILL0.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "STILL0.TXT"), b"");
        let mut fs = fixture(true, 0);
        for slot in 4..16usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &filler, 0x20, 0, 0);
        }
        fs.rename("WRITE.TXT", "RENAMED.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "RENAMED.TXT"), b"hello");
        assert_eq!(fat_value(&fs.device.0, 2, 2), FAT32_MASK);
    }

    #[test]
    fn rename_across_directories_and_into_full_directory() {
        let mut fs = fixture(true, 0);
        fs.rename("WRITE.TXT", "SUBDIR/MOVED.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "SUBDIR/MOVED.TXT"), b"hello");
        // Old entry deleted, data cluster untouched.
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        assert_eq!(fat_value(&fs.device.0, 2, 3), FAT32_MASK);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("WRITE.TXT", &mut metadata), Err(FsError::NotFound));
        // And back out to the root under another name.
        fs.rename("SUBDIR/MOVED.TXT", "BACK.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "BACK.TXT"), b"hello");
        assert_eq!(
            fs.stat("SUBDIR/MOVED.TXT", &mut metadata),
            Err(FsError::NotFound)
        );

        // A full destination directory grows by one cluster (D59
        // growth), with the renamed entry in the new cluster.
        let mut fs = fixture(true, 0);
        for slot in 3..16usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 7, slot, &filler, 0x20, 0, 0);
        }
        fs.rename("WRITE.TXT", "SUBDIR/MOVED.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "SUBDIR/MOVED.TXT"), b"hello");
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 5), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        // Cluster 6 is sector 8; the entry landed in its first slot.
        assert_eq!(
            &fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 11],
            b"MOVED   TXT"
        );
    }

    #[test]
    fn rename_replaces_destination_and_frees_its_chain() {
        let mut fs = fixture(true, 0);
        // Destination grows to a two-cluster chain (6 -> 7).
        fs.write("EMPTY.TXT", 0, &[b'x'; 600]).unwrap();
        // RENAME_NOREPLACE refuses and changes nothing.
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("WRITE.TXT", "EMPTY.TXT", false),
            Err(FsError::AlreadyExists)
        );
        assert_eq!(fs.device.0, before);
        // Replace: destination slot reused, its chain freed in both
        // mirrored FATs, source entry deleted, data preserved.
        fs.rename("WRITE.TXT", "EMPTY.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "EMPTY.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 32..4 * SECTOR_SIZE + 43],
            b"EMPTY   TXT"
        );
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 3), FAT32_MASK);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), 0);
        }
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        // Replace across directories reuses the destination slot too,
        // so no directory growth is needed.
        assert_eq!(fs.write("SUBDIR/INNER.TXT", 0, b"inner").unwrap(), 5);
        fs.rename("SUBDIR/INNER.TXT", "EMPTY.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "EMPTY.TXT"), b"inner");
        assert_eq!(fs.device.0[7 * SECTOR_SIZE + 2 * 32], 0xE5);
        // The replaced file's cluster (3) was freed.
        assert_eq!(fat_value(&fs.device.0, 2, 3), 0);
    }

    #[test]
    fn rename_lfn_source_drops_lfn_and_replaced_lfn_is_deleted() {
        // Plant "long file name.txt" -> LONGFI~1TXT in root slots
        // 4, 5, 6, data in cluster 6 (sector 8), as in the D60 test.
        let plant = |fs: &mut Fat32<MemDisk>| {
            let name: Vec<u16> = "long file name.txt".encode_utf16().collect();
            let checksum = short_checksum(b"LONGFI~1TXT");
            set_lfn_entry(&mut fs.device.0, 4, 4, &name, 2, 2, checksum);
            set_lfn_entry(&mut fs.device.0, 4, 5, &name, 1, 2, checksum);
            set_entry(&mut fs.device.0, 4, 6, b"LONGFI~1TXT", 0x20, 6, 4);
            for fat_sector in [2usize, 3] {
                set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
            }
            fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 4].copy_from_slice(b"data");
        };
        // Renaming the long-name file to an 8.3 name drops its LFN.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.rename("long file name.txt", "SHORT.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "SHORT.TXT"), b"data");
        for slot in [4usize, 5] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"SHORT   TXT"
        );
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("long file name.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        // Renaming onto the long name itself replaces it (D64):
        // the destination LFN sequence (two entries) is reused for
        // the same long name, the source entry is deleted, and the
        // replaced chain is freed.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.rename("WRITE.TXT", "long file name.txt", true).unwrap();
        assert_eq!(read_all(&mut fs, "long file name.txt"), b"hello");
        assert_eq!(read_all(&mut fs, "LONGFI~1.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        for slot in [4usize, 5] {
            assert_ne!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"LONGFI~1TXT"
        );
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 3), FAT32_MASK);
        }
        // Renaming onto the LFN file's 8.3 alias still replaces it
        // and deletes its LFN sequence and chain.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.rename("WRITE.TXT", "LONGFI~1.TXT", true).unwrap();
        assert_eq!(read_all(&mut fs, "LONGFI~1.TXT"), b"hello");
        for slot in [0usize, 4, 5] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 3), FAT32_MASK);
        }
    }

    #[test]
    fn rename_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("NOPE.TXT", "NEW.TXT", true),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "NOPE/NEW.TXT", true),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "EMPTY.TXT/NEW.TXT", true),
            Err(FsError::NotDirectory)
        );
        // Directory rename lands in D63 (see the directory rename
        // tests below); a regular file onto a directory is still
        // EISDIR, and the root is EINVAL from D63 (D62 consistency).
        assert_eq!(
            fs.rename("WRITE.TXT", "SUBDIR", true),
            Err(FsError::IsDirectory)
        );
        assert_eq!(fs.rename("/", "NEW.TXT", true), Err(FsError::InvalidPath));
        assert_eq!(fs.rename("WRITE.TXT", "/", true), Err(FsError::InvalidPath));
        assert_eq!(
            fs.rename("RO.TXT", "NEW.TXT", true),
            Err(FsError::ReadOnly)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "RO.TXT", true),
            Err(FsError::ReadOnly)
        );
        // Long destination names succeed since D64; invalid ones
        // (illegal character, past 255 UTF-16 units) still fail.
        assert_eq!(
            fs.rename("WRITE.TXT", "BAD:NAME.TXT", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", &"a".repeat(256), true),
            Err(FsError::NameTooLong)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "CON.TXT", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.rename("WRITE.TXT/", "NEW.TXT", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "NEW.TXT/", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "SUBDIR/", true),
            Err(FsError::IsDirectory)
        );
        assert_eq!(fs.rename(".", "NEW.TXT", true), Err(FsError::InvalidPath));
        assert_eq!(
            fs.rename("WRITE.TXT", "SUBDIR/..", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(fs.device.0, before);

        // A corrupt (cyclic) source chain is refused before any change.
        let mut fs = fixture(true, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 3, 3);
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("WRITE.TXT", "NEW.TXT", true),
            Err(FsError::CorruptFilesystem)
        );
        assert_eq!(fs.device.0, before);

        // A corrupt (cyclic) replaced destination chain likewise.
        let mut fs = fixture(true, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 3, 3);
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("EMPTY.TXT", "WRITE.TXT", true),
            Err(FsError::CorruptFilesystem)
        );
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn mkdir_creates_usable_directory_with_dot_entries() {
        let mut fs = fixture(true, 0);
        fs.mkdir("NEWDIR").unwrap();
        // Parent entry in root slot 4: directory attribute, cluster 6
        // (the first free cluster), size 0.
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 4 * 32..4 * SECTOR_SIZE + 4 * 32 + 11],
            b"NEWDIR     "
        );
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11], 0x10);
        assert_eq!(
            u16_at(&fs.device.0, 4 * SECTOR_SIZE + 4 * 32 + 26),
            6
        );
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        // Cluster 6 is sector 8: '.' points to itself, '..' to 0
        // because the parent is the root (FAT specification), and
        // the rest of the cluster was zeroed before publishing.
        assert_eq!(&fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 11], b".          ");
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 26), 6);
        assert_eq!(
            &fs.device.0[8 * SECTOR_SIZE + 32..8 * SECTOR_SIZE + 43],
            b"..         "
        );
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 0);
        assert!(fs.device.0[8 * SECTOR_SIZE + 64..9 * SECTOR_SIZE]
            .iter()
            .all(|&byte| byte == 0));
        // The directory lists '.'/'..', holds files, and nests.
        let mut entry = crate::vfs::DirectoryEntry::empty();
        assert!(fs.read_dir("NEWDIR", 0, &mut entry).unwrap());
        assert_eq!(entry.name(), b".");
        assert!(fs.read_dir("NEWDIR", 1, &mut entry).unwrap());
        assert_eq!(entry.name(), b"..");
        assert!(!fs.read_dir("NEWDIR", 2, &mut entry).unwrap());
        fs.create_file("NEWDIR/HELLO.TXT").unwrap();
        assert_eq!(fs.write("NEWDIR/HELLO.TXT", 0, b"inside").unwrap(), 6);
        assert_eq!(read_all(&mut fs, "newdir/hello.txt"), b"inside");
        // Lower-case creation renders upper-case; the nested '..'
        // points at the real parent cluster (6), not 0.
        fs.mkdir("newdir/inner").unwrap();
        assert_eq!(
            &fs.device.0[8 * SECTOR_SIZE + 3 * 32..8 * SECTOR_SIZE + 3 * 32 + 11],
            b"INNER      "
        );
        // HELLO.TXT's data took cluster 7, so INNER is cluster 8
        // (sector 10).
        assert_eq!(
            u16_at(&fs.device.0, 8 * SECTOR_SIZE + 3 * 32 + 26),
            8
        );
        assert_eq!(&fs.device.0[10 * SECTOR_SIZE..10 * SECTOR_SIZE + 11], b".          ");
        assert_eq!(u16_at(&fs.device.0, 10 * SECTOR_SIZE + 26), 8);
        assert_eq!(u16_at(&fs.device.0, 10 * SECTOR_SIZE + 32 + 26), 6);
        // '..' resolution reaches the parent directory again.
        fs.create_file("NEWDIR/INNER/../BACK.TXT").unwrap();
        assert_eq!(fs.write("NEWDIR/BACK.TXT", 0, b"back").unwrap(), 4);
        assert_eq!(read_all(&mut fs, "NEWDIR/BACK.TXT"), b"back");
        // A trailing slash is accepted, as on Linux.
        fs.mkdir("SLASHD/").unwrap();
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        fs.stat("SLASHD", &mut metadata).unwrap();
        assert_eq!(metadata.kind, crate::vfs::NodeKind::Directory);
        // Existing files are untouched.
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn mkdir_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        assert_eq!(fs.mkdir("WRITE.TXT"), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("SUBDIR"), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("subdir/"), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("/"), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("."), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("SUBDIR/."), Err(FsError::AlreadyExists));
        assert_eq!(fs.mkdir("SUBDIR/.."), Err(FsError::AlreadyExists));
        // Long directory names succeed since D64; invalid ones
        // still fail.
        assert_eq!(fs.mkdir("BAD:NAME"), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir("long dirname."), Err(FsError::InvalidPath));
        assert_eq!(
            fs.mkdir(&"a".repeat(256)),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.mkdir("CON"), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir("CON.longname"), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir("NOPE/NEWDIR"), Err(FsError::NotFound));
        assert_eq!(
            fs.mkdir("WRITE.TXT/NEWDIR"),
            Err(FsError::NotDirectory)
        );
        assert_eq!(fs.mkdir(""), Err(FsError::NotFound));
        assert_eq!(fs.device.0, before);

        // No free cluster anywhere: ENOSPC, byte-identical.
        let mut fs = fixture(true, 0);
        for fat_sector in [2usize, 3] {
            for cluster in 6..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(fs.mkdir("NEWDIR"), Err(FsError::OutOfSpace));
        assert_eq!(fs.device.0, before);

        // A read-only-attribute parent directory refuses, unchanged.
        let mut fs = fixture(true, 0);
        fs.device.0[4 * SECTOR_SIZE + 3 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(fs.mkdir("SUBDIR/NEWDIR"), Err(FsError::ReadOnly));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn mkdir_grows_full_parent_or_reports_no_space() {
        let mut fs = fixture(true, 0);
        for slot in 4..16usize {
            let mut name = *b"FILLER  TXT";
            name[6] = b'0' + (slot / 10) as u8;
            name[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &name, 0x20, 0, 0);
        }
        fs.mkdir("NEWDIR").unwrap();
        // New directory in cluster 6 (sector 8, '..' = 0 for the
        // root parent); the full root grew 2 -> 7 and the parent
        // entry lives in the grown cluster (sector 9).
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 2), 7);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), FAT32_MASK);
        }
        assert_eq!(&fs.device.0[9 * SECTOR_SIZE..9 * SECTOR_SIZE + 11], b"NEWDIR     ");
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 0);
        fs.create_file("NEWDIR/HELLO.TXT").unwrap();
        assert_eq!(fs.write("NEWDIR/HELLO.TXT", 0, b"grown").unwrap(), 5);
        assert_eq!(read_all(&mut fs, "NEWDIR/HELLO.TXT"), b"grown");

        // A full parent plus the new directory needs two clusters;
        // with only one free, ENOSPC leaves the volume byte-identical
        // (the needed clusters are counted before any change).
        let mut fs = fixture(true, 0);
        for slot in 4..16usize {
            let mut name = *b"FILLER  TXT";
            name[6] = b'0' + (slot / 10) as u8;
            name[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &name, 0x20, 0, 0);
        }
        for fat_sector in [2usize, 3] {
            for cluster in 7..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(fs.mkdir("NEWDIR"), Err(FsError::OutOfSpace));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn rmdir_removes_empty_directory_and_frees_chain() {
        let mut fs = fixture(true, 0);
        fs.mkdir("NEWDIR").unwrap();
        // A deleted slot inside does not make the directory non-empty.
        fs.create_file("NEWDIR/TMP.TXT").unwrap();
        fs.unlink("NEWDIR/TMP.TXT").unwrap();
        // A trailing slash is accepted, as on Linux.
        fs.rmdir("NEWDIR/").unwrap();
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32], 0xE5);
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("NEWDIR", &mut metadata), Err(FsError::NotFound));
        // The name can be recreated and used again.
        fs.mkdir("NEWDIR").unwrap();
        fs.create_file("NEWDIR/AGAIN.TXT").unwrap();
        assert_eq!(fs.write("NEWDIR/AGAIN.TXT", 0, b"again").unwrap(), 5);
        assert_eq!(read_all(&mut fs, "NEWDIR/AGAIN.TXT"), b"again");
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");

        // A multi-cluster empty directory frees its whole chain in
        // both mirrored FATs; deleted slots in later clusters are ok.
        let mut fs = fixture(true, 0);
        set_entry(&mut fs.device.0, 4, 4, b"EMPTYD     ", 0x10, 6, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, 7);
            set_fat(&mut fs.device.0, fat_sector, 7, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 8, 0, b".          ", 0x10, 6, 0);
        set_entry(&mut fs.device.0, 8, 1, b"..         ", 0x10, 0, 0);
        fs.device.0[9 * SECTOR_SIZE..10 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 9, 0, b"GONE    TXT", 0x20, 0, 0);
        fs.device.0[9 * SECTOR_SIZE] = 0xE5;
        fs.rmdir("EMPTYD").unwrap();
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), 0);
        }
    }

    #[test]
    fn rmdir_removes_lfn_directory_with_its_sequence() {
        let mut fs = fixture(true, 0);
        // "long directory name" (19 units, two LFN entries) ->
        // LONGDI~1 in root slots 4, 5, 6; empty directory in
        // cluster 6 (sector 8).
        let name: Vec<u16> = "long directory name".encode_utf16().collect();
        let checksum = short_checksum(b"LONGDI~1   ");
        set_lfn_entry(&mut fs.device.0, 4, 4, &name, 2, 2, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 5, &name, 1, 2, checksum);
        set_entry(&mut fs.device.0, 4, 6, b"LONGDI~1   ", 0x10, 6, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 8, 0, b".          ", 0x10, 6, 0);
        set_entry(&mut fs.device.0, 8, 1, b"..         ", 0x10, 0, 0);

        fs.rmdir("long directory name").unwrap();
        // Short entry and both LFN entries are marked deleted and
        // the directory cluster is freed in both FATs.
        for slot in [4usize, 5, 6] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("long directory name", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(fs.stat("LONGDI~1", &mut metadata), Err(FsError::NotFound));
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn rmdir_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        // SUBDIR still holds INNER.TXT.
        assert_eq!(fs.rmdir("SUBDIR"), Err(FsError::DirectoryNotEmpty));
        assert_eq!(fs.rmdir("WRITE.TXT"), Err(FsError::NotDirectory));
        assert_eq!(fs.rmdir("WRITE.TXT/"), Err(FsError::NotDirectory));
        assert_eq!(fs.rmdir("NOPE"), Err(FsError::NotFound));
        assert_eq!(fs.rmdir("NOPE/INNER"), Err(FsError::NotFound));
        assert_eq!(fs.rmdir("/"), Err(FsError::InvalidPath));
        assert_eq!(fs.rmdir("."), Err(FsError::InvalidPath));
        assert_eq!(fs.rmdir("SUBDIR/."), Err(FsError::InvalidPath));
        assert_eq!(fs.rmdir("SUBDIR/.."), Err(FsError::InvalidPath));
        assert_eq!(fs.rmdir(""), Err(FsError::NotFound));
        // Plain unlink on a directory is still EISDIR (D60).
        assert_eq!(fs.unlink("SUBDIR"), Err(FsError::IsDirectory));
        assert_eq!(fs.device.0, before);

        // A read-only-attribute directory, or one under a
        // read-only-attribute parent, refuses unchanged.
        let mut fs = fixture(true, 0);
        fs.mkdir("EMPTYD").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(fs.rmdir("EMPTYD"), Err(FsError::ReadOnly));
        assert_eq!(fs.device.0, before);
        let mut fs = fixture(true, 0);
        fs.mkdir("SUBDIR/EMPTYD").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 3 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(fs.rmdir("SUBDIR/EMPTYD"), Err(FsError::ReadOnly));
        assert_eq!(fs.device.0, before);

        // An orphan LFN sequence inside means not provably empty.
        let mut fs = fixture(true, 0);
        fs.mkdir("EMPTYD").unwrap();
        let name: Vec<u16> = "orphan name.txt".encode_utf16().collect();
        set_lfn_entry(
            &mut fs.device.0,
            8,
            2,
            &name,
            1,
            1,
            short_checksum(b"ORPHAN  TXT"),
        );
        let before = fs.device.0.clone();
        assert_eq!(fs.rmdir("EMPTYD"), Err(FsError::DirectoryNotEmpty));
        assert_eq!(fs.device.0, before);

        // A corrupt (cyclic) directory chain is refused before any
        // change.
        let mut fs = fixture(true, 0);
        set_entry(&mut fs.device.0, 4, 4, b"CYCLICD    ", 0x10, 6, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, 6);
        }
        fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 8, 0, b".          ", 0x10, 6, 0);
        set_entry(&mut fs.device.0, 8, 1, b"..         ", 0x10, 0, 0);
        let before = fs.device.0.clone();
        assert_eq!(fs.rmdir("CYCLICD"), Err(FsError::CorruptFilesystem));
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn rename_directory_same_directory_and_onto_itself() {
        let mut fs = fixture(true, 0);
        assert_eq!(fs.write("SUBDIR/INNER.TXT", 0, b"inner").unwrap(), 5);
        // Trailing slashes are accepted for directories, as on
        // Linux; contents and the `..` entry (0, root parent) are
        // preserved and the entry stays in its root slot.
        fs.rename("SUBDIR/", "RENAMED/", true).unwrap();
        assert_eq!(read_all(&mut fs, "RENAMED/INNER.TXT"), b"inner");
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 3 * 32..4 * SECTOR_SIZE + 3 * 32 + 11],
            b"RENAMED    "
        );
        assert_eq!(u16_at(&fs.device.0, 7 * SECTOR_SIZE + 32 + 26), 0);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("SUBDIR", &mut metadata), Err(FsError::NotFound));
        fs.stat("RENAMED", &mut metadata).unwrap();
        assert_eq!(metadata.kind, crate::vfs::NodeKind::Directory);
        // Renaming a directory onto itself (any case, even with
        // RENAME_NOREPLACE) is a no-op.
        let before = fs.device.0.clone();
        fs.rename("RENAMED", "renamed", true).unwrap();
        fs.rename("RENAMED/", "RENAMED", false).unwrap();
        assert_eq!(fs.device.0, before);
        // A full directory still renames a subdirectory in place,
        // without needing a free slot or growth.
        let mut fs = fixture(true, 0);
        for slot in 4..16usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 4, slot, &filler, 0x20, 0, 0);
        }
        fs.rename("SUBDIR", "RENAMED", true).unwrap();
        assert_eq!(read_all(&mut fs, "RENAMED/INNER.TXT"), b"");
        assert_eq!(fat_value(&fs.device.0, 2, 2), FAT32_MASK);
        assert_eq!(u16_at(&fs.device.0, 7 * SECTOR_SIZE + 32 + 26), 0);
    }

    #[test]
    fn rename_directory_across_parents_fixes_dotdot() {
        let mut fs = fixture(true, 0);
        fs.mkdir("PARENT").unwrap(); // cluster 6
        fs.mkdir("PARENT/CHILD").unwrap(); // cluster 7, `..` = 6
        fs.create_file("PARENT/CHILD/DATA.TXT").unwrap();
        assert_eq!(fs.write("PARENT/CHILD/DATA.TXT", 0, b"data").unwrap(), 4);
        fs.mkdir("OTHER").unwrap(); // cluster 9
        assert_eq!(u16_at(&fs.device.0, 9 * SECTOR_SIZE + 32 + 26), 6);
        // Cross-parent move: entry published in OTHER, `..` fixed
        // up to OTHER's cluster (9), contents preserved.
        fs.rename("PARENT/CHILD", "OTHER/MOVED", true).unwrap();
        assert_eq!(read_all(&mut fs, "OTHER/MOVED/DATA.TXT"), b"data");
        assert_eq!(u16_at(&fs.device.0, 9 * SECTOR_SIZE + 26), 7);
        assert_eq!(u16_at(&fs.device.0, 9 * SECTOR_SIZE + 32 + 26), 9);
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("PARENT/CHILD", &mut metadata),
            Err(FsError::NotFound)
        );
        // `..` resolution follows the new parent: a file created
        // through MOVED/.. lands in OTHER, not PARENT.
        fs.create_file("OTHER/MOVED/../SIBLING.TXT").unwrap();
        assert_eq!(fs.write("OTHER/SIBLING.TXT", 0, b"sib").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "OTHER/SIBLING.TXT"), b"sib");
        assert_eq!(
            fs.stat("PARENT/SIBLING.TXT", &mut metadata),
            Err(FsError::NotFound)
        );
        // Move to the root: `..` becomes 0 (FAT specification).
        fs.rename("OTHER/MOVED", "ROOTED", true).unwrap();
        assert_eq!(read_all(&mut fs, "ROOTED/DATA.TXT"), b"data");
        assert_eq!(u16_at(&fs.device.0, 9 * SECTOR_SIZE + 32 + 26), 0);
        // Move from the root into a subdirectory: `..` becomes the
        // new parent's cluster (PARENT is cluster 6).
        fs.rename("ROOTED", "PARENT/BACK", true).unwrap();
        assert_eq!(read_all(&mut fs, "PARENT/BACK/DATA.TXT"), b"data");
        assert_eq!(u16_at(&fs.device.0, 9 * SECTOR_SIZE + 32 + 26), 6);
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn rename_directory_replaces_empty_destination() {
        let mut fs = fixture(true, 0);
        fs.mkdir("SRC").unwrap(); // cluster 6, root slot 4
        fs.create_file("SRC/FILE.TXT").unwrap();
        assert_eq!(fs.write("SRC/FILE.TXT", 0, b"kept").unwrap(), 4);
        // Plant an empty two-cluster destination EMPTYD (clusters
        // 8 -> 9, sectors 10 and 11) in root slot 5.
        set_entry(&mut fs.device.0, 4, 5, b"EMPTYD     ", 0x10, 8, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 8, 9);
            set_fat(&mut fs.device.0, fat_sector, 9, FAT32_MASK);
        }
        fs.device.0[10 * SECTOR_SIZE..11 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 10, 0, b".          ", 0x10, 8, 0);
        set_entry(&mut fs.device.0, 10, 1, b"..         ", 0x10, 0, 0);
        fs.device.0[11 * SECTOR_SIZE..12 * SECTOR_SIZE].fill(0);
        // RENAME_NOREPLACE refuses and changes nothing.
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SRC", "EMPTYD", false),
            Err(FsError::AlreadyExists)
        );
        assert_eq!(fs.device.0, before);
        // Replace: destination slot reused, its whole chain freed
        // in both mirrored FATs, source entry deleted, contents
        // and `..` (root parent, 0) preserved.
        fs.rename("SRC", "EMPTYD", true).unwrap();
        assert_eq!(read_all(&mut fs, "EMPTYD/FILE.TXT"), b"kept");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32], 0xE5);
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 5 * 32..4 * SECTOR_SIZE + 5 * 32 + 11],
            b"EMPTYD     "
        );
        assert_eq!(u16_at(&fs.device.0, 4 * SECTOR_SIZE + 5 * 32 + 26), 6);
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 8), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 9), 0);
        }
        assert_eq!(u32_at(&fs.device.0, SECTOR_SIZE + 488), 0xFFFF_FFFF);
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 0);
        // Cross-parent replace of an empty directory fixes `..` up
        // to the new parent and frees the replaced chain.
        // PARENT reuses the freed cluster 8 and deleted root slot
        // 4; EMPTY2 takes cluster 9.
        fs.mkdir("PARENT").unwrap();
        fs.mkdir("PARENT/EMPTY2").unwrap();
        assert_eq!(u16_at(&fs.device.0, 4 * SECTOR_SIZE + 4 * 32 + 26), 8);
        fs.rename("EMPTYD", "PARENT/EMPTY2", true).unwrap();
        assert_eq!(read_all(&mut fs, "PARENT/EMPTY2/FILE.TXT"), b"kept");
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 8);
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 9), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(fs.stat("EMPTYD", &mut metadata), Err(FsError::NotFound));
    }

    #[test]
    fn rename_directory_failures_change_nothing() {
        let mut fs = fixture(true, 0);
        fs.mkdir("A").unwrap();
        fs.mkdir("A/B").unwrap();
        fs.create_file("A/B/F.TXT").unwrap();
        fs.mkdir("EMPTYD").unwrap();
        fs.mkdir("FULLD").unwrap();
        fs.create_file("FULLD/F.TXT").unwrap();
        let before = fs.device.0.clone();
        // Into its own subtree (including directly into itself).
        assert_eq!(fs.rename("A", "A/MOVED", true), Err(FsError::InvalidPath));
        assert_eq!(
            fs.rename("A", "A/B/MOVED", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.rename("A/B", "A/B/C", true),
            Err(FsError::InvalidPath)
        );
        // Onto a non-empty directory (including an ancestor).
        assert_eq!(
            fs.rename("A/B", "A", true),
            Err(FsError::DirectoryNotEmpty)
        );
        assert_eq!(
            fs.rename("A", "FULLD", true),
            Err(FsError::DirectoryNotEmpty)
        );
        assert_eq!(
            fs.rename("EMPTYD", "SUBDIR", true),
            Err(FsError::DirectoryNotEmpty)
        );
        // Kind mismatches, both directions.
        assert_eq!(
            fs.rename("A", "WRITE.TXT", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "EMPTYD", true),
            Err(FsError::IsDirectory)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "A", true),
            Err(FsError::IsDirectory)
        );
        // Root and final `.`/`..` components.
        assert_eq!(fs.rename("/", "NEWDIR", true), Err(FsError::InvalidPath));
        assert_eq!(fs.rename("A", "/", true), Err(FsError::InvalidPath));
        assert_eq!(fs.rename(".", "NEWDIR", true), Err(FsError::InvalidPath));
        assert_eq!(
            fs.rename("A/.", "NEWDIR", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.rename("A", "EMPTYD/..", true),
            Err(FsError::InvalidPath)
        );
        // Missing source/parent, file parent, empty paths.
        assert_eq!(fs.rename("NOPE", "NEWDIR", true), Err(FsError::NotFound));
        assert_eq!(
            fs.rename("A", "NOPE/NEWDIR", true),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.rename("A", "WRITE.TXT/NEWDIR", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(fs.rename("", "NEWDIR", true), Err(FsError::NotFound));
        assert_eq!(fs.rename("A", "", true), Err(FsError::NotFound));
        // Destination naming rules (D64): long names succeed;
        // unrepresentable, over-255-unit, and reserved names fail.
        assert_eq!(
            fs.rename("A", "BAD:NAME", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(
            fs.rename("A", &"a".repeat(256), true),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.rename("A", "CON", true), Err(FsError::InvalidPath));
        // Trailing slash on a regular file, either side.
        assert_eq!(
            fs.rename("WRITE.TXT/", "NEW.TXT", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "NEW.TXT/", true),
            Err(FsError::NotDirectory)
        );
        assert_eq!(fs.device.0, before);

        // Read-only source directory.
        let mut fs = fixture(true, 0);
        fs.mkdir("RD").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(fs.rename("RD", "NEWDIR", true), Err(FsError::ReadOnly));
        assert_eq!(fs.device.0, before);
        // Read-only empty destination directory being replaced.
        let mut fs = fixture(true, 0);
        fs.mkdir("EMPTYD").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SUBDIR", "EMPTYD", true),
            Err(FsError::ReadOnly)
        );
        assert_eq!(fs.device.0, before);
        // Read-only source parent and destination parent.
        let mut fs = fixture(true, 0);
        fs.mkdir("P").unwrap();
        fs.mkdir("P/C").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(fs.rename("P/C", "MOVED", true), Err(FsError::ReadOnly));
        assert_eq!(fs.device.0, before);
        let mut fs = fixture(true, 0);
        fs.mkdir("P").unwrap();
        fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SUBDIR", "P/MOVED", true),
            Err(FsError::ReadOnly)
        );
        assert_eq!(fs.device.0, before);
        // D63 extends the parent read-only check to file renames.
        let mut fs = fixture(true, 0);
        fs.device.0[4 * SECTOR_SIZE + 3 * 32 + 11] = 0x11;
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SUBDIR/INNER.TXT", "MOVED.TXT", true),
            Err(FsError::ReadOnly)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "SUBDIR/MOVED.TXT", true),
            Err(FsError::ReadOnly)
        );
        assert_eq!(fs.device.0, before);

        // A corrupt (cyclic) source directory chain is refused
        // before any change, as is a cyclic replaced destination.
        let mut fs = fixture(true, 0);
        set_entry(&mut fs.device.0, 4, 4, b"CYCLICD    ", 0x10, 6, 0);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, 6);
        }
        fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
        set_entry(&mut fs.device.0, 8, 0, b".          ", 0x10, 6, 0);
        set_entry(&mut fs.device.0, 8, 1, b"..         ", 0x10, 0, 0);
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("CYCLICD", "NEWDIR", true),
            Err(FsError::CorruptFilesystem)
        );
        assert_eq!(
            fs.rename("SUBDIR", "CYCLICD", true),
            Err(FsError::CorruptFilesystem)
        );
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn rename_lfn_directory_drops_lfn_and_replaced_lfn_is_deleted() {
        // Plant "long directory name" -> LONGDI~1 in root slots
        // 4, 5, 6, directory in cluster 6 (sector 8) holding an
        // empty INNER.TXT, as in the D62 rmdir test.
        let plant = |fs: &mut Fat32<MemDisk>| {
            let name: Vec<u16> = "long directory name".encode_utf16().collect();
            let checksum = short_checksum(b"LONGDI~1   ");
            set_lfn_entry(&mut fs.device.0, 4, 4, &name, 2, 2, checksum);
            set_lfn_entry(&mut fs.device.0, 4, 5, &name, 1, 2, checksum);
            set_entry(&mut fs.device.0, 4, 6, b"LONGDI~1   ", 0x10, 6, 0);
            for fat_sector in [2usize, 3] {
                set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
            }
            fs.device.0[8 * SECTOR_SIZE..9 * SECTOR_SIZE].fill(0);
            set_entry(&mut fs.device.0, 8, 0, b".          ", 0x10, 6, 0);
            set_entry(&mut fs.device.0, 8, 1, b"..         ", 0x10, 0, 0);
            set_entry(&mut fs.device.0, 8, 2, b"INNER   TXT", 0x20, 0, 0);
        };
        // Renaming onto itself by long name or 8.3 alias is a
        // no-op; the LFN sequence is kept.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        let before = fs.device.0.clone();
        fs.rename("long directory name", "LONGDI~1", true).unwrap();
        fs.rename("LONGDI~1", "Long Directory Name", false).unwrap();
        assert_eq!(fs.device.0, before);
        // Renaming the long-name directory to an 8.3 name drops
        // its LFN sequence; contents are preserved.
        fs.rename("long directory name", "SHORTDIR", true).unwrap();
        assert_eq!(read_all(&mut fs, "SHORTDIR/INNER.TXT"), b"");
        for slot in [4usize, 5] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"SHORTDIR   "
        );
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("long directory name", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.stat("LONGDI~1", &mut metadata),
            Err(FsError::NotFound)
        );
        // Renaming onto the long name itself replaces the empty
        // LFN directory (D64), reusing its LFN sequence; the
        // replaced chain is freed and the source entry deleted.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.unlink("LONGDI~1/INNER.TXT").unwrap();
        fs.mkdir("SRC").unwrap();
        fs.create_file("SRC/FILE.TXT").unwrap();
        assert_eq!(fs.write("SRC/FILE.TXT", 0, b"kept").unwrap(), 4);
        fs.rename("SRC", "long directory name", true).unwrap();
        assert_eq!(
            read_all(&mut fs, "long directory name/FILE.TXT"),
            b"kept"
        );
        assert_eq!(read_all(&mut fs, "LONGDI~1/FILE.TXT"), b"kept");
        for slot in [4usize, 5] {
            assert_ne!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        // SRC was root slot 7, cluster 7; the replaced directory
        // cluster 6 is freed in both FATs.
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 7 * 32], 0xE5);
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), FAT32_MASK);
        }
        // Renaming onto the LFN directory's 8.3 alias still
        // replaces it and deletes its LFN sequence and chain.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.unlink("LONGDI~1/INNER.TXT").unwrap();
        fs.mkdir("SRC").unwrap();
        fs.create_file("SRC/FILE.TXT").unwrap();
        assert_eq!(fs.write("SRC/FILE.TXT", 0, b"kept").unwrap(), 4);
        fs.rename("SRC", "LONGDI~1", true).unwrap();
        assert_eq!(read_all(&mut fs, "LONGDI~1/FILE.TXT"), b"kept");
        for slot in [4usize, 5] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        assert_eq!(
            fs.stat("long directory name", &mut metadata),
            Err(FsError::NotFound)
        );
    }

    #[test]
    fn rename_directory_into_full_destination_grows_or_no_space() {
        // A full destination directory grows by one cluster (D59
        // growth), with the renamed entry in the new cluster and
        // `..` fixed up to the destination parent.
        let mut fs = fixture(true, 0);
        fs.mkdir("PARENT").unwrap(); // cluster 6, sector 8
        for slot in 2..16usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 8, slot, &filler, 0x20, 0, 0);
        }
        fs.rename("SUBDIR", "PARENT/MOVED", true).unwrap();
        assert_eq!(read_all(&mut fs, "PARENT/MOVED/INNER.TXT"), b"");
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 7);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), FAT32_MASK);
        }
        // Cluster 7 is sector 9; the entry landed in its first
        // slot, and SUBDIR's `..` (sector 7) now names PARENT (6).
        assert_eq!(
            &fs.device.0[9 * SECTOR_SIZE..9 * SECTOR_SIZE + 11],
            b"MOVED      "
        );
        assert_eq!(u16_at(&fs.device.0, 7 * SECTOR_SIZE + 32 + 26), 6);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 3 * 32], 0xE5);

        // A full destination directory with no free cluster for
        // growth is ENOSPC, byte-identical (space is pre-counted
        // before the first persistent change).
        let mut fs = fixture(true, 0);
        fs.mkdir("PARENT").unwrap();
        for slot in 2..16usize {
            let mut filler = *b"FILLER  TXT";
            filler[6] = b'0' + (slot / 10) as u8;
            filler[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 8, slot, &filler, 0x20, 0, 0);
        }
        for fat_sector in [2usize, 3] {
            for cluster in 7..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SUBDIR", "PARENT/MOVED", true),
            Err(FsError::OutOfSpace)
        );
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn create_long_name_file_resolves_by_long_name_and_alias() {
        let mut fs = fixture(true, 0);
        fs.create_file("Quarterly Report 2026.txt").unwrap();
        // Two LFN entries (25 units + terminator) in root slots 4
        // and 5, short entry with the generated alias in slot 6,
        // re-terminated at slot 7.
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32], 0x42);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 11], 0x0F);
        assert_eq!(
            fs.device.0[4 * SECTOR_SIZE + 4 * 32 + 13],
            short_checksum(b"QUARTE~1TXT")
        );
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 5 * 32], 0x01);
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"QUARTE~1TXT"
        );
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 7 * 32], 0);
        // Write by long name, read back by alias and by a
        // differently-cased long name; both spellings already exist
        // for creation.
        assert_eq!(
            fs.write("Quarterly Report 2026.txt", 0, b"report").unwrap(),
            6
        );
        assert_eq!(read_all(&mut fs, "QUARTE~1.TXT"), b"report");
        assert_eq!(
            read_all(&mut fs, "quarterly report 2026.txt"),
            b"report"
        );
        assert_eq!(
            fs.create_file("QUARTERLY REPORT 2026.TXT"),
            Err(FsError::AlreadyExists)
        );
        assert_eq!(
            fs.create_file("QUARTE~1.TXT"),
            Err(FsError::AlreadyExists)
        );
        // Directory listing shows the long name, not the alias.
        let mut entry = crate::vfs::DirectoryEntry::empty();
        assert!(fs.read_dir("", 4, &mut entry).unwrap());
        assert_eq!(entry.name(), b"Quarterly Report 2026.txt");
        // Unlinking the created long-name file removes its LFN
        // sequence with the short entry and frees its chain.
        fs.unlink("Quarterly Report 2026.txt").unwrap();
        for slot in [4usize, 5, 6] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("Quarterly Report 2026.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(
            fs.stat("QUARTE~1.TXT", &mut metadata),
            Err(FsError::NotFound)
        );
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn long_name_alias_collision_increments_suffix() {
        let mut fs = fixture(true, 0);
        fs.create_file("longfilename one.txt").unwrap();
        fs.create_file("longfilename two.txt").unwrap();
        // Same cleaned prefix: ~1 then ~2.
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"LONGFI~1TXT"
        );
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 9 * 32..4 * SECTOR_SIZE + 9 * 32 + 11],
            b"LONGFI~2TXT"
        );
        // A pre-existing short file holding ~3 pushes the next
        // long name to ~4.
        fs.create_file("LONGFI~3.TXT").unwrap();
        fs.create_file("longfilename three.txt").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 13 * 32..4 * SECTOR_SIZE + 13 * 32 + 11],
            b"LONGFI~4TXT"
        );
        assert_eq!(fs.write("longfilename one.txt", 0, b"one").unwrap(), 3);
        assert_eq!(fs.write("longfilename two.txt", 0, b"two").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "LONGFI~1.TXT"), b"one");
        assert_eq!(read_all(&mut fs, "LONGFI~2.TXT"), b"two");
        assert_eq!(read_all(&mut fs, "LONGFI~4.TXT"), b"");

        // An existing long name equal to the candidate alias also
        // collides, so lookup by that text stays unambiguous.
        let mut fs = fixture(true, 0);
        let planted: Vec<u16> = "FOOBAR~1.TXT".encode_utf16().collect();
        set_lfn_entry(
            &mut fs.device.0,
            4,
            4,
            &planted,
            1,
            1,
            short_checksum(b"OTHER~1 TXT"),
        );
        set_entry(&mut fs.device.0, 4, 5, b"OTHER~1 TXT", 0x20, 0, 0);
        fs.create_file("foobar longname.txt").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 8 * 32..4 * SECTOR_SIZE + 8 * 32 + 11],
            b"FOOBAR~2TXT"
        );
        assert_eq!(read_all(&mut fs, "FOOBAR~1.TXT"), b"");
        assert_eq!(fs.write("foobar longname.txt", 0, b"new").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "FOOBAR~2.TXT"), b"new");
    }

    #[test]
    fn mkdir_long_name_and_create_inside_via_long_path() {
        let mut fs = fixture(true, 0);
        fs.mkdir("My Documents Folder").unwrap();
        // LFN entries in root slots 4 and 5, alias entry in slot 6
        // naming the new directory cluster 6 (sector 8).
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"MYDOCU~1   "
        );
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 6 * 32 + 11], 0x10);
        assert_eq!(u16_at(&fs.device.0, 4 * SECTOR_SIZE + 6 * 32 + 26), 6);
        assert_eq!(&fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 11], b".          ");
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 0);
        assert_eq!(
            fs.mkdir("my documents folder"),
            Err(FsError::AlreadyExists)
        );
        // Files inside resolve through the long path and through
        // both aliases.
        fs.create_file("My Documents Folder/a very long file name.txt")
            .unwrap();
        assert_eq!(
            fs.write("My Documents Folder/a very long file name.txt", 0, b"inside")
                .unwrap(),
            6
        );
        assert_eq!(read_all(&mut fs, "MYDOCU~1/AVERYL~1.TXT"), b"inside");
        assert_eq!(
            read_all(&mut fs, "my documents folder/A Very Long File Name.txt"),
            b"inside"
        );
        // Rmdir by long name removes the LFN sequence and frees the
        // directory cluster once empty.
        fs.unlink("My Documents Folder/a very long file name.txt")
            .unwrap();
        fs.rmdir("My Documents Folder").unwrap();
        for slot in [4usize, 5, 6] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn rename_to_long_name_same_and_across_directories() {
        let mut fs = fixture(true, 0);
        // Same directory, source has no LFN: a fresh run is
        // published in root slots 4-6, then the source slot is
        // deleted.
        fs.rename("WRITE.TXT", "renamed long file.txt", true).unwrap();
        assert_eq!(read_all(&mut fs, "renamed long file.txt"), b"hello");
        assert_eq!(read_all(&mut fs, "RENAME~1.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"RENAME~1TXT"
        );
        // Long name to another long name reuses the source LFN
        // sequence in place.
        fs.rename("renamed long file.txt", "second long name.txt", true)
            .unwrap();
        assert_eq!(read_all(&mut fs, "second long name.txt"), b"hello");
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"SECOND~1TXT"
        );
        let mut metadata = crate::vfs::Metadata {
            kind: crate::vfs::NodeKind::File,
            size: 0,
            read_only: false,
            inode: 0,
            blocks_512: 0,
        };
        assert_eq!(
            fs.stat("renamed long file.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        // A shorter long name reuses the tail of the sequence; the
        // excess earlier LFN slot is marked deleted.
        fs.rename("second long name.txt", "a b.txt", true).unwrap();
        assert_eq!(read_all(&mut fs, "a b.txt"), b"hello");
        assert_eq!(read_all(&mut fs, "AB~1.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32], 0xE5);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 5 * 32], 0x41);
        // Across directories to a long name: fresh run in SUBDIR
        // (sector 7, slots 3-5), source entry and LFN deleted.
        fs.rename("a b.txt", "SUBDIR/moved long file.txt", true)
            .unwrap();
        assert_eq!(
            read_all(&mut fs, "SUBDIR/moved long file.txt"),
            b"hello"
        );
        assert_eq!(read_all(&mut fs, "SUBDIR/MOVEDL~1.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 5 * 32], 0xE5);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 6 * 32], 0xE5);
        assert_eq!(
            fs.stat("a b.txt", &mut metadata),
            Err(FsError::NotFound)
        );
        // A directory renamed across parents to a long name gets
        // its `..` entry fixed up to the new parent.
        fs.mkdir("MOVEME").unwrap();
        fs.rename("MOVEME", "SUBDIR/a moved directory", true).unwrap();
        fs.stat("SUBDIR/a moved directory", &mut metadata).unwrap();
        assert_eq!(metadata.kind, crate::vfs::NodeKind::Directory);
        // MOVEME took cluster 6 (sector 8); its `..` now names
        // SUBDIR (cluster 5), and its root entry is deleted.
        assert_eq!(u16_at(&fs.device.0, 8 * SECTOR_SIZE + 32 + 26), 5);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
    }

    #[test]
    fn rename_replacing_lfn_destination_reuses_or_allocates() {
        // Destination LFN sequence longer than needed: the tail is
        // reused and the excess slot deleted. Plant "dest
        // name.txt" with three LFN entries (slots 4-6) and its
        // short entry in slot 7, data "old" in cluster 6.
        let mut fs = fixture(true, 0);
        let name: Vec<u16> = "dest name.txt".encode_utf16().collect();
        let checksum = short_checksum(b"DESTNA~1TXT");
        set_lfn_entry(&mut fs.device.0, 4, 4, &name, 3, 3, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 5, &name, 2, 3, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 6, &name, 1, 3, checksum);
        set_entry(&mut fs.device.0, 4, 7, b"DESTNA~1TXT", 0x20, 6, 3);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 3].copy_from_slice(b"old");
        fs.rename("WRITE.TXT", "dest name.txt", true).unwrap();
        assert_eq!(read_all(&mut fs, "dest name.txt"), b"hello");
        assert_eq!(read_all(&mut fs, "DESTNA~1.TXT"), b"hello");
        assert_eq!(fs.device.0[4 * SECTOR_SIZE], 0xE5);
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 4 * 32], 0xE5);
        assert_ne!(fs.device.0[4 * SECTOR_SIZE + 5 * 32], 0xE5);
        assert_ne!(fs.device.0[4 * SECTOR_SIZE + 6 * 32], 0xE5);
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 3), FAT32_MASK);
        }

        // Destination LFN sequence too short for the name (planted
        // 26-unit name in two entries with no terminator; D64
        // needs three entries including the terminator): a fresh
        // run is published, then source and destination entries
        // and LFN sequences are deleted and the replaced chain
        // freed. The alias is kept, as the destination record is
        // excluded from collision checks.
        let mut fs = fixture(true, 0);
        let name: Vec<u16> = "destination long name.txt!"
            .encode_utf16()
            .collect();
        assert_eq!(name.len(), 26);
        let checksum = short_checksum(b"DESTIN~1TXT");
        set_lfn_entry(&mut fs.device.0, 4, 4, &name, 2, 2, checksum);
        set_lfn_entry(&mut fs.device.0, 4, 5, &name, 1, 2, checksum);
        set_entry(&mut fs.device.0, 4, 6, b"DESTIN~1TXT", 0x20, 6, 3);
        for fat_sector in [2usize, 3] {
            set_fat(&mut fs.device.0, fat_sector, 6, FAT32_MASK);
        }
        fs.device.0[8 * SECTOR_SIZE..8 * SECTOR_SIZE + 3].copy_from_slice(b"old");
        fs.rename("WRITE.TXT", "destination long name.txt!", true)
            .unwrap();
        assert_eq!(
            read_all(&mut fs, "destination long name.txt!"),
            b"hello"
        );
        assert_eq!(read_all(&mut fs, "DESTIN~1.TXT"), b"hello");
        for slot in [0usize, 4, 5, 6] {
            assert_eq!(fs.device.0[4 * SECTOR_SIZE + slot * 32], 0xE5);
        }
        // Fresh run in root slots 7-10, short entry last.
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 10 * 32..4 * SECTOR_SIZE + 10 * 32 + 11],
            b"DESTIN~1TXT"
        );
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 0);
        }
    }

    #[test]
    fn long_name_creation_grows_directory_or_reports_no_space() {
        let fill_root = |fs: &mut Fat32<MemDisk>, slots: core::ops::Range<usize>| {
            for slot in slots {
                let mut name = *b"FILLER  TXT";
                name[6] = b'0' + (slot / 10) as u8;
                name[7] = b'0' + (slot % 10) as u8;
                set_entry(&mut fs.device.0, 4, slot, &name, 0x20, 0, 0);
            }
        };
        // Full root directory grows by one cluster for a long name.
        let mut fs = fixture(true, 0);
        fill_root(&mut fs, 4..16);
        fs.create_file("grown directory file.txt").unwrap();
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 2), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), FAT32_MASK);
        }
        assert_eq!(
            fs.write("grown directory file.txt", 0, b"grown").unwrap(),
            5
        );
        assert_eq!(read_all(&mut fs, "GROWND~1.TXT"), b"grown");

        // A trailing terminator with too little room after it: the
        // run starts at the terminator and spans into the grown
        // cluster, so the entries are not past the terminator.
        let mut fs = fixture(true, 0);
        fill_root(&mut fs, 4..15);
        fs.create_file("spanning long name.txt").unwrap();
        assert_eq!(fs.device.0[4 * SECTOR_SIZE + 15 * 32], 0x42);
        assert_eq!(fs.device.0[8 * SECTOR_SIZE], 0x01);
        assert_eq!(&fs.device.0[8 * SECTOR_SIZE + 32..8 * SECTOR_SIZE + 43], b"SPANNI~1TXT");
        assert_eq!(fs.device.0[8 * SECTOR_SIZE + 64], 0);
        assert_eq!(read_all(&mut fs, "spanning long name.txt"), b"");

        // A 200-unit name needs 16 LFN entries plus the short
        // entry: more than one 16-slot cluster, so a full directory
        // grows by two clusters and the run crosses the boundary.
        let mut fs = fixture(true, 0);
        fill_root(&mut fs, 4..16);
        let long_name = "a".repeat(196) + ".txt";
        fs.create_file(&long_name).unwrap();
        for fat_sector in [2usize, 3] {
            assert_eq!(fat_value(&fs.device.0, fat_sector, 2), 6);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 6), 7);
            assert_eq!(fat_value(&fs.device.0, fat_sector, 7), FAT32_MASK);
        }
        assert_eq!(&fs.device.0[9 * SECTOR_SIZE..9 * SECTOR_SIZE + 11], b"AAAAAA~1TXT");
        assert_eq!(fs.write(&long_name, 0, b"big").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "AAAAAA~1.TXT"), b"big");
        assert_eq!(read_all(&mut fs, &long_name), b"big");

        // Growth that cannot fit is ENOSPC, byte-identical: two
        // clusters needed, one free.
        let mut fs = fixture(true, 0);
        fill_root(&mut fs, 4..16);
        for fat_sector in [2usize, 3] {
            for cluster in 7..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.create_file(&long_name),
            Err(FsError::OutOfSpace)
        );
        assert_eq!(fs.device.0, before);
        // Mkdir counts its own directory cluster plus parent
        // growth: two needed, one free.
        assert_eq!(
            fs.mkdir("long directory name"),
            Err(FsError::OutOfSpace)
        );
        assert_eq!(fs.device.0, before);

        // Rename into a full destination directory with no free
        // cluster for growth is likewise ENOSPC, byte-identical.
        let mut fs = fixture(true, 0);
        for slot in 3..16usize {
            let mut name = *b"FILLER  TXT";
            name[6] = b'0' + (slot / 10) as u8;
            name[7] = b'0' + (slot % 10) as u8;
            set_entry(&mut fs.device.0, 7, slot, &name, 0x20, 0, 0);
        }
        for fat_sector in [2usize, 3] {
            for cluster in 6..=33u32 {
                set_fat(&mut fs.device.0, fat_sector, cluster, FAT32_MASK);
            }
        }
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("WRITE.TXT", "SUBDIR/a long renamed file.txt", true),
            Err(FsError::OutOfSpace)
        );
        assert_eq!(fs.device.0, before);
    }

    #[test]
    fn invalid_long_names_rejected_and_non_ascii_round_trips() {
        let mut fs = fixture(true, 0);
        let before = fs.device.0.clone();
        for name in [
            "bad|name.txt",
            "bad\\name.txt",
            "bad:name.txt",
            "bad<name>.txt",
            "bad?name.txt",
            "bad*name.txt",
            "bad\"name.txt",
            "bad\u{1}name.txt",
            "bad\u{7f}name.txt",
            "COM1.longname",
            "lpt9.txt",
            "name.txt ",
            "long name.",
        ] {
            assert_eq!(
                fs.create_file(name),
                Err(FsError::InvalidPath),
                "{name}"
            );
        }
        assert_eq!(
            fs.create_file(&"a".repeat(256)),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.mkdir("PRN.longname"), Err(FsError::InvalidPath));
        assert_eq!(
            fs.rename("WRITE.TXT", "aux.longname", true),
            Err(FsError::InvalidPath)
        );
        assert_eq!(fs.device.0, before);

        // Non-ASCII names round-trip through the LFN sequence; the
        // alias drops non-ASCII characters when cleaning.
        fs.create_file("caf\u{e9} r\u{e9}sum\u{e9}.txt").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 6 * 32..4 * SECTOR_SIZE + 6 * 32 + 11],
            b"CAFRSU~1TXT"
        );
        assert_eq!(
            fs.write("caf\u{e9} r\u{e9}sum\u{e9}.txt", 0, b"menu")
                .unwrap(),
            4
        );
        assert_eq!(read_all(&mut fs, "CAFRSU~1.TXT"), b"menu");
        let mut entry = crate::vfs::DirectoryEntry::empty();
        assert!(fs.read_dir("", 4, &mut entry).unwrap());
        assert_eq!(
            entry.name(),
            "caf\u{e9} r\u{e9}sum\u{e9}.txt".as_bytes()
        );
        // Leading-dot names are valid long names.
        fs.create_file(".hidden file").unwrap();
        assert_eq!(
            &fs.device.0[4 * SECTOR_SIZE + 8 * 32..4 * SECTOR_SIZE + 8 * 32 + 11],
            b"HIDDEN~1   "
        );
        assert_eq!(fs.write(".hidden file", 0, b"hid").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "HIDDEN~1"), b"hid");
        // A surrogate-pair name round-trips; the alias is cleaned
        // from the ASCII remainder.
        fs.create_file("\u{1f600} file.txt").unwrap();
        assert_eq!(
            fs.write("\u{1f600} file.txt", 0, b"emoji").unwrap(),
            5
        );
        assert_eq!(read_all(&mut fs, "FILE~1.TXT"), b"emoji");
        // The maximum 255-unit name (20 LFN entries) is accepted.
        let longest = "b".repeat(255);
        fs.create_file(&longest).unwrap();
        assert_eq!(fs.write(&longest, 0, b"max").unwrap(), 3);
        assert_eq!(read_all(&mut fs, "BBBBBB~1"), b"max");
        assert_eq!(read_all(&mut fs, &longest), b"max");
        assert_eq!(read_all(&mut fs, "WRITE.TXT"), b"hello");
    }

    #[test]
    fn non_mirrored_volume_updates_only_the_active_fat() {
        let mut fs = fixture(false, 1);
        assert_eq!(fs.write("EMPTY.TXT", 0, b"data").unwrap(), 4);
        assert_eq!(read_all(&mut fs, "EMPTY.TXT"), b"data");
        // Active FAT1 records the allocation; FAT0 is left alone.
        assert_eq!(fat_value(&fs.device.0, 3, 6), FAT32_MASK);
        assert_eq!(fat_value(&fs.device.0, 2, 6), 0);
    }
}

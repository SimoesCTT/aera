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

    /// Validate a requested file name as a FAT 8.3 short name and render
    /// its on-disk form (upper-case, space-padded). D59 creates short
    /// entries only: a name that needs a long-file-name entry is
    /// `NameTooLong` when it exceeds 8.3, and `InvalidPath` when it uses
    /// characters 8.3 cannot represent (including reserved device names
    /// such as `CON`). Existing LFN files remain readable as before.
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
            let valid = byte.is_ascii_alphanumeric()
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
                );
            if !valid {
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

    /// Append a freshly zeroed cluster to a full directory and return
    /// its first slot. The cluster is marked end-of-chain and zeroed
    /// before it is linked, so a crash can orphan it but can never
    /// expose stale bytes as directory entries.
    fn grow_directory(&mut self, directory_cluster: u32) -> Result<FreeDirSlot, FsError> {
        let (_, tail) = self.chain_shape(directory_cluster)?;
        let tail = tail.ok_or(FsError::CorruptFilesystem)?;
        let cluster = self
            .find_free_cluster(self.next_free_hint)?
            .ok_or(FsError::OutOfSpace)?;
        self.set_fat_entry(cluster, FAT32_MASK)?;
        self.zero_cluster(cluster)?;
        self.set_fat_entry(tail, cluster)?;
        self.next_free_hint = if cluster >= self.max_cluster()? {
            2
        } else {
            cluster + 1
        };
        self.invalidate_fsinfo()?;
        // The cluster is zeroed, so slot 1 already terminates the
        // directory once slot 0 becomes a live entry.
        Ok(FreeDirSlot {
            cluster,
            sector_index: 0,
            slot: 0,
            next: None,
        })
    }

    /// Create a new empty regular file (D59 `O_CREAT`). The parent
    /// directory must exist; the final component must be a valid 8.3
    /// name (see `short_name_83`) and must not already exist under any
    /// case or long name. The entry is created with the archive
    /// attribute, no cluster, and size 0; timestamps stay zero because
    /// the filesystem layer has no wall clock yet. A full directory
    /// grows by one cluster, or fails with `OutOfSpace` unchanged.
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
        let rendered = Self::short_name_83(name)?;
        match self.find_child(parent.cluster, name) {
            Ok(_) => return Err(FsError::AlreadyExists),
            Err(FsError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let slot = match self.find_free_slot(parent.cluster)? {
            Some(slot) => slot,
            None => self.grow_directory(parent.cluster)?,
        };
        // Re-terminate after a converted terminator before publishing
        // the live entry, so no crash window exposes undefined bytes
        // past the new entry as directory records.
        if let Some((cluster, sector_index, next_slot)) = slot.next {
            let mut sector = [0u8; SECTOR_SIZE];
            self.read_cluster_sector(cluster, sector_index, &mut sector)?;
            sector[next_slot as usize * 32] = 0;
            self.write_cluster_sector(cluster, sector_index, &sector)?;
        }
        let mut sector = [0u8; SECTOR_SIZE];
        self.read_cluster_sector(slot.cluster, slot.sector_index, &mut sector)?;
        let offset = slot.slot as usize * 32;
        sector[offset..offset + 32].fill(0);
        sector[offset..offset + 11].copy_from_slice(&rendered);
        sector[offset + 11] = 0x20; // archive; regular file, writable
        self.write_cluster_sector(slot.cluster, slot.sector_index, &sector)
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
    /// valid 8.3 name (see `short_name_83`); renaming a long-name
    /// file or directory to an 8.3 name drops its LFN sequence.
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
        let rendered = Self::short_name_83(new_name)?;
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
        new_entry[..11].copy_from_slice(&rendered);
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
        // A cross-parent rename with no destination to replace
        // publishes into a free slot in the destination directory,
        // growing it by one cluster when full. Find the slot (and
        // pre-count the growth cluster) before any change, so
        // `OutOfSpace` leaves the volume byte-identical.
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
        let new_parent_dotdot = if new_parent.cluster == self.root_cluster {
            0
        } else {
            new_parent.cluster
        };
        match destination {
            Some(record) => {
                // Publish into the destination slot first, fix up a
                // moved directory's `..`, then delete the source
                // entry and both LFN sequences; the replaced chain
                // is freed last.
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
                // Same directory: rename in place (works in a full
                // directory), then drop any LFN sequence the new
                // short name invalidates. `..` is unchanged.
                self.write_entry(
                    source.dir_cluster,
                    source.dir_sector_index,
                    source.dir_slot,
                    &new_entry,
                )?;
                self.delete_lfn_sequence(source)
            }
            None => {
                // Across directories: publish into a free slot in
                // the destination directory (growing it if full,
                // as D59 creation does), fix up a moved directory's
                // `..`, then delete the old entry.
                let slot = match free_slot {
                    Some(slot) => slot,
                    None => self.grow_directory(new_parent.cluster)?,
                };
                if let Some((cluster, sector_index, next_slot)) = slot.next {
                    let mut sector = [0u8; SECTOR_SIZE];
                    self.read_cluster_sector(cluster, sector_index, &mut sector)?;
                    sector[next_slot as usize * 32] = 0;
                    self.write_cluster_sector(cluster, sector_index, &sector)?;
                }
                self.write_entry(slot.cluster, slot.sector_index, slot.slot, &new_entry)?;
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
    /// Create a new subdirectory (D62 `mkdirat`) in an existing parent
    /// directory. The final component must be a valid 8.3 name (see
    /// `short_name_83`, the D59/D61 creation rule) and must not already
    /// exist under any case or long name (`AlreadyExists`, including
    /// `.`/`..` and the root itself). A trailing slash is accepted, as
    /// on Linux. A read-only-attribute parent directory is `ReadOnly`,
    /// matching the D58-D61 write policy on this volume.
    ///
    /// One cluster is allocated for the new directory, zeroed, and
    /// given `.` (itself) and `..` (the parent, or 0 when the parent
    /// is the root, per the FAT specification) entries before the
    /// parent entry is published last, so a crash or I/O error
    /// mid-mkdir can only orphan clusters — never publish a directory
    /// entry pointing at stale bytes. A full parent directory grows by
    /// one cluster (D59 growth); the clusters needed for the new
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
        let rendered = Self::short_name_83(name)?;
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
        // the parent is full) before the first persistent change.
        self.chain_shape(parent.cluster)?;
        let slot = self.find_free_slot(parent.cluster)?;
        let needed = if slot.is_some() { 1 } else { 2 };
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
        // Publish the parent entry last, growing a full parent
        // directory first (its new cluster is zeroed and linked by
        // `grow_directory`, so the directory stays valid throughout).
        let slot = match slot {
            Some(slot) => slot,
            None => self.grow_directory(parent.cluster)?,
        };
        if let Some((next_cluster, sector_index, next_slot)) = slot.next {
            let mut sector = [0u8; SECTOR_SIZE];
            self.read_cluster_sector(next_cluster, sector_index, &mut sector)?;
            sector[next_slot as usize * 32] = 0;
            self.write_cluster_sector(next_cluster, sector_index, &sector)?;
        }
        let mut entry = [0u8; 32];
        entry[..11].copy_from_slice(&rendered);
        entry[11] = 0x10; // directory, writable
        entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        self.write_entry(slot.cluster, slot.sector_index, slot.slot, &entry)?;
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
        assert_eq!(
            fs.create_file("TOOLONGNAME.TXT"),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.create_file("FILE.TOOLONG"), Err(FsError::NameTooLong));
        assert_eq!(fs.create_file("BAD NAME.TXT"), Err(FsError::InvalidPath));
        assert_eq!(fs.create_file("CON.TXT"), Err(FsError::InvalidPath));
        assert_eq!(fs.create_file(".TXT"), Err(FsError::InvalidPath));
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
        // Renaming onto the LFN file's 8.3 alias replaces it and
        // deletes its LFN sequence and chain. (Renaming onto the long
        // name itself is NameTooLong in this slice: the destination
        // name must be 8.3 even when replacing.)
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        assert_eq!(
            fs.rename("WRITE.TXT", "long file name.txt", true),
            Err(FsError::NameTooLong)
        );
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
        assert_eq!(
            fs.rename("WRITE.TXT", "TOOLONGNAME.TXT", true),
            Err(FsError::NameTooLong)
        );
        assert_eq!(
            fs.rename("WRITE.TXT", "BAD NAME.TXT", true),
            Err(FsError::InvalidPath)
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
        assert_eq!(fs.mkdir("TOOLONGNAME"), Err(FsError::NameTooLong));
        assert_eq!(fs.mkdir("DIR.TOOLONG"), Err(FsError::NameTooLong));
        assert_eq!(fs.mkdir("BAD NAME"), Err(FsError::InvalidPath));
        assert_eq!(fs.mkdir("CON"), Err(FsError::InvalidPath));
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
        // Destination naming rules (D61): too long, unrepresentable,
        // reserved.
        assert_eq!(
            fs.rename("A", "TOOLONGNAME", true),
            Err(FsError::NameTooLong)
        );
        assert_eq!(
            fs.rename("A", "BAD NAME", true),
            Err(FsError::InvalidPath)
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
        // Renaming onto the LFN directory's 8.3 alias replaces it
        // (it is empty once INNER.TXT is removed here by planting
        // without it) and deletes its LFN sequence and chain.
        // Renaming onto the long name itself is NameTooLong in
        // this slice: the destination name must be 8.3.
        let mut fs = fixture(true, 0);
        plant(&mut fs);
        fs.unlink("LONGDI~1/INNER.TXT").unwrap();
        fs.mkdir("SRC").unwrap();
        fs.create_file("SRC/FILE.TXT").unwrap();
        assert_eq!(fs.write("SRC/FILE.TXT", 0, b"kept").unwrap(), 4);
        let before = fs.device.0.clone();
        assert_eq!(
            fs.rename("SRC", "long directory name", true),
            Err(FsError::NameTooLong)
        );
        assert_eq!(fs.device.0, before);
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
    fn non_mirrored_volume_updates_only_the_active_fat() {
        let mut fs = fixture(false, 1);
        assert_eq!(fs.write("EMPTY.TXT", 0, b"data").unwrap(), 4);
        assert_eq!(read_all(&mut fs, "EMPTY.TXT"), b"data");
        // Active FAT1 records the allocation; FAT0 is left alone.
        assert_eq!(fat_value(&fs.device.0, 3, 6), FAT32_MASK);
        assert_eq!(fat_value(&fs.device.0, 2, 6), 0);
    }
}

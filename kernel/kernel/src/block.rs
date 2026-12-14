pub const SECTOR_SIZE: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    OutOfRange,
    DeviceFailure,
}

pub trait BlockDevice {
    fn sector_count(&self) -> u64;

    fn read_sector(&mut self, lba: u64, buffer: &mut [u8; SECTOR_SIZE]) -> Result<(), BlockError>;

    /// Write one complete sector. Read-only devices keep the safe default.
    fn write_sector(&mut self, _lba: u64, _buffer: &[u8; SECTOR_SIZE]) -> Result<(), BlockError> {
        Err(BlockError::DeviceFailure)
    }

    /// Commit cached device writes to stable media when supported.
    fn flush(&mut self) -> Result<(), BlockError> {
        Ok(())
    }
}

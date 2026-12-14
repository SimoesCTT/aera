#![no_std]

use ferrifirm_memory_map::Region;

/// Identifies the contract that supplied platform memory information.
/// This is deliberately explicit: emulator data is not physical-PC discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DiscoverySource {
    QemuFwCfg = 1,
    UefiConfigurationTables = 2,
    LegacyBiosE820 = 3,
    NativePlatform = 4,
}

/// Errors returned by a platform memory-map provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoveryError {
    Unavailable,
    Malformed,
    CapacityExceeded,
    UnsupportedPlatform,
}

/// A provider fills caller-owned storage with raw physical memory regions.
///
/// # Safety
/// Implementations execute in firmware context. They must only write within
/// `regions`, must report the number of initialized entries, and must not
/// claim a source whose discovery contract was not actually used. Returned
/// ranges are untrusted until passed through `ferrifirm-memory-map::sanitize`.
pub unsafe trait MemoryMapProvider {
    const SOURCE: DiscoverySource;

    unsafe fn discover(&mut self, regions: &mut [Region]) -> Result<usize, DiscoveryError>;
}

/// Invoke a provider and reject impossible counts before callers inspect data.
pub unsafe fn collect<P: MemoryMapProvider>(
    provider: &mut P,
    regions: &mut [Region],
) -> Result<(usize, DiscoverySource), DiscoveryError> {
    let count = provider.discover(regions)?;
    if count == 0 {
        return Err(DiscoveryError::Malformed);
    }
    if count > regions.len() {
        return Err(DiscoveryError::CapacityExceeded);
    }
    Ok((count, P::SOURCE))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProvider {
        count: usize,
    }
    unsafe impl MemoryMapProvider for TestProvider {
        const SOURCE: DiscoverySource = DiscoverySource::NativePlatform;
        unsafe fn discover(&mut self, regions: &mut [Region]) -> Result<usize, DiscoveryError> {
            if !regions.is_empty() {
                regions[0] = Region {
                    base: 0x1000,
                    length: 0x9000,
                    kind: 1,
                };
            }
            Ok(self.count)
        }
    }

    #[test]
    fn returns_count_and_source() {
        let mut p = TestProvider { count: 1 };
        let mut regions = [Region::EMPTY; 2];
        let result = unsafe { collect(&mut p, &mut regions) };
        assert_eq!(result, Ok((1, DiscoverySource::NativePlatform)));
        assert_eq!(regions[0].base, 0x1000);
    }

    #[test]
    fn rejects_empty_result() {
        let mut p = TestProvider { count: 0 };
        let mut regions = [Region::EMPTY; 2];
        assert_eq!(
            unsafe { collect(&mut p, &mut regions) },
            Err(DiscoveryError::Malformed)
        );
    }

    #[test]
    fn rejects_provider_count_beyond_capacity() {
        let mut p = TestProvider { count: 3 };
        let mut regions = [Region::EMPTY; 2];
        assert_eq!(
            unsafe { collect(&mut p, &mut regions) },
            Err(DiscoveryError::CapacityExceeded)
        );
    }

    #[test]
    fn source_kinds_are_distinct() {
        assert_ne!(DiscoverySource::QemuFwCfg, DiscoverySource::NativePlatform);
        assert_ne!(
            DiscoverySource::UefiConfigurationTables,
            DiscoverySource::LegacyBiosE820
        );
    }
}

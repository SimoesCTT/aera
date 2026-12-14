#![no_std]

pub const PAGE_SIZE: u64 = 4096;
pub const E820_USABLE: u32 = 1;
pub const E820_RESERVED: u32 = 2;
pub const MAX_REGIONS: usize = 128;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub base: u64,
    pub length: u64,
    pub kind: u32,
}

impl Region {
    pub const EMPTY: Self = Self {
        base: 0,
        length: 0,
        kind: 0,
    };

    pub fn end(self) -> Option<u64> {
        self.base.checked_add(self.length)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    EmptyMap,
    TooManyRegions,
    EmptyRegion,
    AddressOverflow,
    OverlappingUsableRegion,
    NoUsableMemory,
    OutputCapacity,
}

/// Validate, sort, conservatively classify, and page-normalize a firmware map.
///
/// Unknown E820 types are treated as reserved. Usable ranges are rounded inward;
/// reserved ranges are rounded outward. Overlap between usable regions is rejected.
/// Overlapping reserved regions are merged so no page can become accidentally usable.
pub fn sanitize(regions: &mut [Region], count: usize) -> Result<usize, MapError> {
    if count == 0 {
        return Err(MapError::EmptyMap);
    }
    if count > regions.len() || count > MAX_REGIONS {
        return Err(MapError::TooManyRegions);
    }

    // Normalize classification and validate raw ranges before page rounding.
    for region in &mut regions[..count] {
        if region.length == 0 {
            return Err(MapError::EmptyRegion);
        }
        region.end().ok_or(MapError::AddressOverflow)?;
        if region.kind != E820_USABLE {
            region.kind = E820_RESERVED;
        }
    }
    for i in 1..count {
        let value = regions[i];
        let mut j = i;
        while j > 0 && regions[j - 1].base > value.base {
            regions[j] = regions[j - 1];
            j -= 1;
        }
        regions[j] = value;
    }
    for i in 1..count {
        let previous = regions[i - 1];
        let current = regions[i];
        let previous_end = previous.end().ok_or(MapError::AddressOverflow)?;
        if current.base < previous_end
            && (previous.kind == E820_USABLE || current.kind == E820_USABLE)
        {
            return Err(MapError::OverlappingUsableRegion);
        }
    }

    for region in &mut regions[..count] {
        let end = region.end().ok_or(MapError::AddressOverflow)?;
        if region.kind != E820_USABLE {
            region.base &= !(PAGE_SIZE - 1);
            let aligned_end = end
                .checked_add(PAGE_SIZE - 1)
                .ok_or(MapError::AddressOverflow)?
                & !(PAGE_SIZE - 1);
            region.length = aligned_end
                .checked_sub(region.base)
                .ok_or(MapError::AddressOverflow)?;
        } else {
            let start = region
                .base
                .checked_add(PAGE_SIZE - 1)
                .ok_or(MapError::AddressOverflow)?
                & !(PAGE_SIZE - 1);
            let aligned_end = end & !(PAGE_SIZE - 1);
            if aligned_end <= start {
                region.length = 0;
            } else {
                region.base = start;
                region.length = aligned_end - start;
            }
        }
    }

    // Insertion sort is deterministic and needs no allocator.
    for i in 1..count {
        let value = regions[i];
        let mut j = i;
        while j > 0 && regions[j - 1].base > value.base {
            regions[j] = regions[j - 1];
            j -= 1;
        }
        regions[j] = value;
    }

    let mut output = 0usize;
    let mut usable_found = false;

    for i in 0..count {
        let current = regions[i];
        if current.length == 0 {
            continue;
        }
        let current_end = current.end().ok_or(MapError::AddressOverflow)?;

        if output > 0 {
            let previous = regions[output - 1];
            let previous_end = previous.end().ok_or(MapError::AddressOverflow)?;
            if current.base < previous_end {
                if current.kind == E820_RESERVED && previous.kind == E820_RESERVED {
                    let merged_end = previous_end.max(current_end);
                    regions[output - 1].length = merged_end - previous.base;
                    continue;
                }
                return Err(MapError::OverlappingUsableRegion);
            }
        }

        if output >= regions.len() {
            return Err(MapError::OutputCapacity);
        }
        regions[output] = current;
        usable_found |= current.kind == E820_USABLE;
        output += 1;
    }

    if !usable_found {
        return Err(MapError::NoUsableMemory);
    }
    for region in &mut regions[output..count] {
        *region = Region::EMPTY;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(base: u64, length: u64, kind: u32) -> Region {
        Region { base, length, kind }
    }

    #[test]
    fn sorts_regions_and_preserves_types() {
        let mut map = [r(0x3000, 0x1000, 1), r(0x1000, 0x1000, 2)];
        assert_eq!(sanitize(&mut map, 2), Ok(2));
        assert_eq!(map[0], r(0x1000, 0x1000, 2));
        assert_eq!(map[1], r(0x3000, 0x1000, 1));
    }

    #[test]
    fn rounds_usable_inward_and_reserved_outward() {
        let mut map = [r(0x1001, 0x2ffe, 1), r(0x5001, 0x0ffe, 2)];
        assert_eq!(sanitize(&mut map, 2), Ok(2));
        assert_eq!(map[0], r(0x2000, 0x1000, 1));
        assert_eq!(map[1], r(0x5000, 0x1000, 2));
    }

    #[test]
    fn rejects_zero_length() {
        let mut map = [r(0x1000, 0, 1)];
        assert_eq!(sanitize(&mut map, 1), Err(MapError::EmptyRegion));
    }

    #[test]
    fn rejects_address_overflow() {
        let mut map = [r(u64::MAX - 3, 8, 2)];
        assert_eq!(sanitize(&mut map, 1), Err(MapError::AddressOverflow));
    }

    #[test]
    fn rejects_overlapping_usable_regions() {
        let mut map = [r(0x1000, 0x3000, 1), r(0x2000, 0x3000, 1)];
        assert_eq!(
            sanitize(&mut map, 2),
            Err(MapError::OverlappingUsableRegion)
        );
    }

    #[test]
    fn rejects_raw_overlap_even_if_page_rounding_would_separate_it() {
        let mut map = [r(0x1000, 0x2001, 1), r(0x3000, 0x1000, 1)];
        assert_eq!(
            sanitize(&mut map, 2),
            Err(MapError::OverlappingUsableRegion)
        );
    }

    #[test]
    fn merges_overlapping_reserved_regions() {
        // A valid platform map must also contain usable RAM. Keep that range
        // separate so this test isolates reserved-region merging.
        let mut map = [
            r(0x1000, 0x3000, 2),
            r(0x2000, 0x3000, 5),
            r(0x6000, 0x2000, E820_USABLE),
        ];
        assert_eq!(sanitize(&mut map, 3), Ok(2));
        assert_eq!(map[0], r(0x1000, 0x4000, E820_RESERVED));
        assert_eq!(map[1], r(0x6000, 0x2000, E820_USABLE));
    }

    #[test]
    fn treats_unknown_types_as_reserved() {
        let mut map = [r(0x1000, 0x1000, 99), r(0x4000, 0x2000, 1)];
        assert_eq!(sanitize(&mut map, 2), Ok(2));
        assert_eq!(map[0].kind, E820_RESERVED);
    }

    #[test]
    fn rejects_map_without_usable_memory() {
        let mut map = [r(0x1000, 0x1000, 2)];
        assert_eq!(sanitize(&mut map, 1), Err(MapError::NoUsableMemory));
    }

    #[test]
    fn rejects_empty_and_oversized_maps() {
        let mut map = [Region::EMPTY; 1];
        assert_eq!(sanitize(&mut map, 0), Err(MapError::EmptyMap));
        assert_eq!(sanitize(&mut map, 2), Err(MapError::TooManyRegions));
    }
}

//! Safety rules for choosing a write target.
//!
//! These checks run in Rust on facts read from the device itself. The UI
//! shows the outcome but cannot override it.

use crate::block::DeviceFacts;

/// The only logical block size BootPilot writes to.
pub const REQUIRED_BLOCK_SIZE: u32 = 512;

const GIB: u64 = 1 << 30;

/// Devices larger than this are refused. The limit is binary (512 GiB) so
/// that every drive sold as "512 GB" is still accepted.
pub const HARD_LIMIT_BYTES: u64 = 512 * GIB;

/// Devices larger than this are allowed, with a warning that they look like
/// a backup disk rather than a flash drive.
pub const WARN_LIMIT_BYTES: u64 = 128 * GIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    UnsupportedBlockSize { block_size: u32 },
    NoCapacity,
    NotRemovable,
    TooLarge { capacity_bytes: u64 },
}

impl BlockReason {
    pub fn message(&self) -> String {
        match self {
            BlockReason::UnsupportedBlockSize { block_size } => format!(
                "This drive uses {block_size}-byte sectors. Only drives with 512-byte sectors are supported."
            ),
            BlockReason::NoCapacity => {
                "This drive reports no storage. If it is a card reader, insert a card.".to_string()
            }
            BlockReason::NotRemovable => {
                "This drive identifies itself as a fixed disk, not a removable flash drive. \
                 Fixed disks (SSD and hard-disk enclosures) are never written to."
                    .to_string()
            }
            BlockReason::TooLarge { capacity_bytes } => format!(
                "This drive is {}. Drives larger than 512 GB are never written to.",
                format_capacity(*capacity_bytes)
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    LargeDrive { capacity_bytes: u64 },
}

impl Warning {
    pub fn message(&self) -> String {
        match self {
            Warning::LargeDrive { capacity_bytes } => format!(
                "This drive is {}, which is unusually large for a boot stick. \
                 Make sure it is not a backup disk: everything on it will be erased.",
                format_capacity(*capacity_bytes)
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Eligibility {
    Allowed { warnings: Vec<Warning> },
    Blocked(BlockReason),
}

/// Decides whether a device may be used as a write target.
pub fn evaluate(facts: &DeviceFacts) -> Eligibility {
    if facts.block_size != REQUIRED_BLOCK_SIZE {
        return Eligibility::Blocked(BlockReason::UnsupportedBlockSize {
            block_size: facts.block_size,
        });
    }
    let capacity_bytes = facts.capacity_bytes();
    if capacity_bytes == 0 {
        return Eligibility::Blocked(BlockReason::NoCapacity);
    }
    if !facts.removable {
        return Eligibility::Blocked(BlockReason::NotRemovable);
    }
    if capacity_bytes > HARD_LIMIT_BYTES {
        return Eligibility::Blocked(BlockReason::TooLarge { capacity_bytes });
    }
    let mut warnings = Vec::new();
    if capacity_bytes > WARN_LIMIT_BYTES {
        warnings.push(Warning::LargeDrive { capacity_bytes });
    }
    Eligibility::Allowed { warnings }
}

/// Formats a byte count the way drive packaging does (decimal units).
pub fn format_capacity(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("TB", 1_000_000_000_000),
        ("GB", 1_000_000_000),
        ("MB", 1_000_000),
        ("kB", 1_000),
    ];
    for (unit, size) in UNITS {
        if bytes >= size {
            let tenths = (u128::from(bytes) * 10 + u128::from(size) / 2) / u128::from(size);
            return format!("{}.{} {unit}", tenths / 10, tenths % 10);
        }
    }
    format!("{bytes} bytes")
}

/// Formats an exact byte count with thousands separators, e.g.
/// `30,752,636,928`.
pub fn format_exact_bytes(bytes: u64) -> String {
    let digits = bytes.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(block_size: u32, capacity_bytes: u64, removable: bool) -> DeviceFacts {
        DeviceFacts {
            vendor: "Test".into(),
            product: "Stick".into(),
            block_size,
            block_count: capacity_bytes / u64::from(block_size),
            removable,
        }
    }

    #[test]
    fn ordinary_flash_drive_is_allowed_without_warnings() {
        assert_eq!(
            evaluate(&facts(512, 32 * 1_000_000_000, true)),
            Eligibility::Allowed { warnings: vec![] }
        );
    }

    #[test]
    fn drive_sold_as_128_gb_is_not_warned_but_256_gb_is() {
        assert_eq!(
            evaluate(&facts(512, 128_043_712_512, true)),
            Eligibility::Allowed { warnings: vec![] }
        );
        let capacity_bytes = 256_060_514_304;
        assert_eq!(
            evaluate(&facts(512, capacity_bytes, true)),
            Eligibility::Allowed {
                warnings: vec![Warning::LargeDrive { capacity_bytes }]
            }
        );
    }

    #[test]
    fn drive_sold_as_512_gb_is_allowed_but_1_tb_is_blocked() {
        assert!(matches!(
            evaluate(&facts(512, 512_110_190_592, true)),
            Eligibility::Allowed { .. }
        ));
        let capacity_bytes = 1_000_204_886_016;
        assert_eq!(
            evaluate(&facts(512, capacity_bytes, true)),
            Eligibility::Blocked(BlockReason::TooLarge { capacity_bytes })
        );
    }

    #[test]
    fn fixed_disks_are_blocked() {
        assert_eq!(
            evaluate(&facts(512, 32 * 1_000_000_000, false)),
            Eligibility::Blocked(BlockReason::NotRemovable)
        );
    }

    #[test]
    fn non_512_byte_sectors_are_blocked_before_anything_else() {
        assert_eq!(
            evaluate(&facts(4096, 2_000_000_000_000, false)),
            Eligibility::Blocked(BlockReason::UnsupportedBlockSize { block_size: 4096 })
        );
    }

    #[test]
    fn empty_card_reader_is_blocked() {
        assert_eq!(
            evaluate(&facts(512, 0, true)),
            Eligibility::Blocked(BlockReason::NoCapacity)
        );
    }

    #[test]
    fn capacities_are_formatted_in_decimal_units() {
        assert_eq!(format_capacity(30_752_636_928), "30.8 GB");
        assert_eq!(format_capacity(1_000_204_886_016), "1.0 TB");
        assert_eq!(format_capacity(999), "999 bytes");
        assert_eq!(format_exact_bytes(30_752_636_928), "30,752,636,928");
        assert_eq!(format_exact_bytes(512), "512");
    }
}

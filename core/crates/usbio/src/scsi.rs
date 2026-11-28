//! SCSI command descriptor blocks and response parsing for direct-access
//! (disk) devices.

use crate::block::DeviceError;

pub const INQUIRY_LEN: usize = 36;
pub const SENSE_LEN: usize = 18;
pub const READ_CAPACITY_10_LEN: usize = 8;
pub const READ_CAPACITY_16_LEN: usize = 32;

/// Peripheral device type of a disk.
pub const DEVICE_TYPE_DIRECT_ACCESS: u8 = 0x00;

pub mod sense_key {
    pub const NOT_READY: u8 = 0x02;
    pub const ILLEGAL_REQUEST: u8 = 0x05;
    pub const UNIT_ATTENTION: u8 = 0x06;
    pub const DATA_PROTECT: u8 = 0x07;
}

/// Additional sense codes this crate reacts to.
pub mod asc {
    pub const INVALID_COMMAND: u8 = 0x20;
    pub const MEDIUM_NOT_PRESENT: u8 = 0x3A;
}

pub fn test_unit_ready() -> [u8; 6] {
    [0x00, 0, 0, 0, 0, 0]
}

pub fn request_sense() -> [u8; 6] {
    [0x03, 0, 0, 0, SENSE_LEN as u8, 0]
}

pub fn inquiry() -> [u8; 6] {
    [0x12, 0, 0, 0, INQUIRY_LEN as u8, 0]
}

pub fn read_capacity_10() -> [u8; 10] {
    [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

pub fn read_capacity_16() -> [u8; 16] {
    let mut cdb = [0u8; 16];
    cdb[0] = 0x9E;
    cdb[1] = 0x10;
    cdb[10..14].copy_from_slice(&(READ_CAPACITY_16_LEN as u32).to_be_bytes());
    cdb
}

pub fn read_10(lba: u32, blocks: u16) -> [u8; 10] {
    rw_10(0x28, lba, blocks)
}

pub fn write_10(lba: u32, blocks: u16) -> [u8; 10] {
    rw_10(0x2A, lba, blocks)
}

pub fn read_16(lba: u64, blocks: u32) -> [u8; 16] {
    rw_16(0x88, lba, blocks)
}

pub fn write_16(lba: u64, blocks: u32) -> [u8; 16] {
    rw_16(0x8A, lba, blocks)
}

pub fn synchronize_cache_10() -> [u8; 10] {
    [0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

fn rw_10(opcode: u8, lba: u32, blocks: u16) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn rw_16(opcode: u8, lba: u64, blocks: u32) -> [u8; 16] {
    let mut cdb = [0u8; 16];
    cdb[0] = opcode;
    cdb[2..10].copy_from_slice(&lba.to_be_bytes());
    cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inquiry {
    pub device_type: u8,
    pub removable: bool,
    pub vendor: String,
    pub product: String,
}

pub fn parse_inquiry(data: &[u8]) -> Result<Inquiry, DeviceError> {
    if data.len() < INQUIRY_LEN {
        return Err(DeviceError::Protocol(format!(
            "INQUIRY returned {} bytes, expected {INQUIRY_LEN}",
            data.len()
        )));
    }
    Ok(Inquiry {
        device_type: data[0] & 0x1F,
        removable: data[1] & 0x80 != 0,
        vendor: ascii_field(&data[8..16]),
        product: ascii_field(&data[16..32]),
    })
}

/// Decodes a space-padded ASCII field, dropping anything unprintable.
fn ascii_field(raw: &[u8]) -> String {
    let text: String = raw
        .iter()
        .map(|&b| {
            if (0x20..0x7F).contains(&b) {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Geometry returned by READ CAPACITY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub block_count: u64,
    pub block_size: u32,
}

/// Parses READ CAPACITY(10). Returns `None` when the device has more blocks
/// than the 10-byte command can express and READ CAPACITY(16) is required.
pub fn parse_read_capacity_10(data: &[u8]) -> Result<Option<Capacity>, DeviceError> {
    if data.len() < READ_CAPACITY_10_LEN {
        return Err(DeviceError::Protocol(format!(
            "READ CAPACITY(10) returned {} bytes",
            data.len()
        )));
    }
    let last_lba = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    if last_lba == u32::MAX {
        return Ok(None);
    }
    Ok(Some(Capacity {
        block_count: u64::from(last_lba) + 1,
        block_size: u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
    }))
}

pub fn parse_read_capacity_16(data: &[u8]) -> Result<Capacity, DeviceError> {
    if data.len() < 12 {
        return Err(DeviceError::Protocol(format!(
            "READ CAPACITY(16) returned {} bytes",
            data.len()
        )));
    }
    let mut last_lba = [0u8; 8];
    last_lba.copy_from_slice(&data[0..8]);
    Ok(Capacity {
        block_count: u64::from_be_bytes(last_lba).saturating_add(1),
        block_size: u32::from_be_bytes([data[8], data[9], data[10], data[11]]),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
}

/// Parses REQUEST SENSE data in either fixed or descriptor format.
pub fn parse_sense(data: &[u8]) -> Result<Sense, DeviceError> {
    let short = || DeviceError::Protocol(format!("sense data too short ({} bytes)", data.len()));
    let response_code = data.first().ok_or_else(short)? & 0x7F;
    match response_code {
        0x70 | 0x71 => {
            if data.len() < 14 {
                return Err(short());
            }
            Ok(Sense {
                key: data[2] & 0x0F,
                asc: data[12],
                ascq: data[13],
            })
        }
        0x72 | 0x73 => {
            if data.len() < 4 {
                return Err(short());
            }
            Ok(Sense {
                key: data[1] & 0x0F,
                asc: data[2],
                ascq: data[3],
            })
        }
        other => Err(DeviceError::Protocol(format!(
            "unknown sense response code {other:#04x}"
        ))),
    }
}

impl Sense {
    /// Maps sense data to the error reported to callers.
    pub fn into_error(self) -> DeviceError {
        match (self.key, self.asc) {
            (sense_key::NOT_READY, asc::MEDIUM_NOT_PRESENT) => DeviceError::NoMedium,
            (sense_key::NOT_READY, _) => DeviceError::NotReady,
            (sense_key::DATA_PROTECT, _) => DeviceError::WriteProtected,
            _ => DeviceError::Scsi {
                key: self.key,
                asc: self.asc,
                ascq: self.ascq,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_write_cdbs_are_big_endian() {
        assert_eq!(
            read_10(0x0102_0304, 0x0080),
            [0x28, 0, 1, 2, 3, 4, 0, 0, 0x80, 0]
        );
        assert_eq!(
            write_10(0x0000_0800, 128),
            [0x2A, 0, 0, 0, 8, 0, 0, 0, 128, 0]
        );
        assert_eq!(
            write_16(0x0000_0001_0000_0000, 128),
            [0x8A, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0]
        );
        assert_eq!(read_16(1, 2)[0], 0x88);
    }

    #[test]
    fn inquiry_strings_are_trimmed_and_removable_bit_is_read() {
        let mut data = [0u8; INQUIRY_LEN];
        data[1] = 0x80;
        data[8..16].copy_from_slice(b"SanDisk ");
        data[16..32].copy_from_slice(b"Ultra  USB 3.0\0\0");
        let inquiry = parse_inquiry(&data).unwrap();
        assert_eq!(inquiry.device_type, DEVICE_TYPE_DIRECT_ACCESS);
        assert!(inquiry.removable);
        assert_eq!(inquiry.vendor, "SanDisk");
        assert_eq!(inquiry.product, "Ultra USB 3.0");
    }

    #[test]
    fn short_inquiry_is_a_protocol_error() {
        assert!(matches!(
            parse_inquiry(&[0u8; 20]),
            Err(DeviceError::Protocol(_))
        ));
    }

    #[test]
    fn read_capacity_10_reports_block_count_not_last_lba() {
        let data = [0x03, 0x94, 0x7F, 0xFF, 0, 0, 2, 0];
        assert_eq!(
            parse_read_capacity_10(&data).unwrap(),
            Some(Capacity {
                block_count: 0x0394_8000,
                block_size: 512
            })
        );
    }

    #[test]
    fn read_capacity_10_overflow_requests_the_16_byte_command() {
        let data = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 2, 0];
        assert_eq!(parse_read_capacity_10(&data).unwrap(), None);
        let mut long = [0u8; READ_CAPACITY_16_LEN];
        long[0..8].copy_from_slice(&0x0000_0001_D1C0_BEAFu64.to_be_bytes());
        long[8..12].copy_from_slice(&4096u32.to_be_bytes());
        assert_eq!(
            parse_read_capacity_16(&long).unwrap(),
            Capacity {
                block_count: 0x0000_0001_D1C0_BEB0,
                block_size: 4096
            }
        );
    }

    #[test]
    fn sense_is_parsed_in_fixed_and_descriptor_formats() {
        let mut fixed = [0u8; SENSE_LEN];
        fixed[0] = 0x70;
        fixed[2] = 0x07;
        fixed[12] = 0x27;
        assert_eq!(
            parse_sense(&fixed).unwrap().into_error(),
            DeviceError::WriteProtected
        );
        let descriptor = [0x72, 0x02, 0x3A, 0x00];
        assert_eq!(
            parse_sense(&descriptor).unwrap().into_error(),
            DeviceError::NoMedium
        );
    }
}

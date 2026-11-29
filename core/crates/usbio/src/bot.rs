//! SCSI transparent command set over USB Bulk-Only Transport (BOT).
//!
//! Every command is three phases on two bulk endpoints: a 31-byte Command
//! Block Wrapper out, an optional data phase, and a 13-byte Command Status
//! Wrapper in. Error handling follows the BOT specification: a stalled data
//! or status endpoint is cleared and the status re-read; anything that
//! leaves host and device out of step triggers reset recovery.

use std::thread;
use std::time::Duration;

use crate::block::{check_range, BlockDevice, DeviceError, DeviceFacts};
use crate::guard::REQUIRED_BLOCK_SIZE;
use crate::scsi::{self, asc, sense_key};

const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;
const CBW_LEN: usize = 31;
const CSW_LEN: usize = 13;

const CSW_PASSED: u8 = 0;
const CSW_FAILED: u8 = 1;

/// Largest data phase per command. 64 KiB is what every mass-storage device
/// is exercised with by desktop operating systems; larger transfers trip up
/// cheap flash controllers.
const MAX_TRANSFER_BYTES: usize = 64 * 1024;

const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(120);

const READY_ATTEMPTS: u32 = 20;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Stall,
    Timeout,
    Disconnected,
    Other(String),
}

/// The two bulk pipes and the class requests of a mass-storage interface.
pub trait BulkTransport: Send {
    /// Sends all of `data`.
    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> Result<(), TransportError>;

    /// Receives one transfer of at most `buf.len()` bytes and returns its
    /// length.
    fn bulk_in(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, TransportError>;

    fn clear_halt_in(&mut self) -> Result<(), TransportError>;
    fn clear_halt_out(&mut self) -> Result<(), TransportError>;

    /// Issues the class-specific Bulk-Only Mass Storage Reset request.
    fn mass_storage_reset(&mut self) -> Result<(), TransportError>;
}

enum Data<'a> {
    None,
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

struct Status {
    code: u8,
    residue: u32,
    data_in_len: usize,
}

/// A USB mass-storage disk (LUN 0) driven through a [`BulkTransport`].
pub struct ScsiBotDevice<T: BulkTransport> {
    transport: T,
    tag: u32,
    facts: DeviceFacts,
}

impl<T: BulkTransport> ScsiBotDevice<T> {
    /// Identifies the device and reads its geometry.
    ///
    /// A device without a medium (an empty card reader) opens successfully
    /// with zero capacity so the caller can explain what is wrong.
    pub fn open(transport: T) -> Result<Self, DeviceError> {
        let mut device = ScsiBotDevice {
            transport,
            tag: 0,
            facts: DeviceFacts {
                vendor: String::new(),
                product: String::new(),
                block_size: REQUIRED_BLOCK_SIZE,
                block_count: 0,
                removable: false,
            },
        };

        let mut raw = [0u8; scsi::INQUIRY_LEN];
        let len = device.command(
            &scsi::inquiry(),
            Data::In(&mut raw),
            SETUP_TIMEOUT,
            "INQUIRY",
        )?;
        let inquiry = scsi::parse_inquiry(&raw[..len])?;
        if inquiry.device_type != scsi::DEVICE_TYPE_DIRECT_ACCESS {
            return Err(DeviceError::Unsupported(format!(
                "not a disk (SCSI device type {:#04x})",
                inquiry.device_type
            )));
        }
        device.facts.vendor = inquiry.vendor;
        device.facts.product = inquiry.product;
        device.facts.removable = inquiry.removable;

        match device.wait_until_ready() {
            Ok(()) => {
                let capacity = device.read_capacity()?;
                device.facts.block_size = capacity.block_size;
                device.facts.block_count = capacity.block_count;
            }
            Err(DeviceError::NoMedium) => {}
            Err(other) => return Err(other),
        }
        Ok(device)
    }

    /// Releases the transport, e.g. to inspect it in tests.
    pub fn into_transport(self) -> T {
        self.transport
    }

    fn wait_until_ready(&mut self) -> Result<(), DeviceError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = self.command(
                &scsi::test_unit_ready(),
                Data::None,
                SETUP_TIMEOUT,
                "TEST UNIT READY",
            );
            match result {
                Ok(_) => return Ok(()),
                // Reported once after power-on or a bus reset; the next
                // command succeeds.
                Err(DeviceError::Scsi { key, .. })
                    if key == sense_key::UNIT_ATTENTION && attempt < READY_ATTEMPTS => {}
                Err(DeviceError::NotReady) if attempt < READY_ATTEMPTS => {
                    // The fuzz targets answer at once, however often.
                    if !cfg!(fuzzing) {
                        thread::sleep(READY_POLL_INTERVAL);
                    }
                }
                Err(other) => return Err(other),
            }
        }
    }

    fn read_capacity(&mut self) -> Result<scsi::Capacity, DeviceError> {
        let mut short = [0u8; scsi::READ_CAPACITY_10_LEN];
        let len = self.command(
            &scsi::read_capacity_10(),
            Data::In(&mut short),
            SETUP_TIMEOUT,
            "READ CAPACITY(10)",
        )?;
        if let Some(capacity) = scsi::parse_read_capacity_10(&short[..len])? {
            return Ok(capacity);
        }
        let mut long = [0u8; scsi::READ_CAPACITY_16_LEN];
        let len = self.command(
            &scsi::read_capacity_16(),
            Data::In(&mut long),
            SETUP_TIMEOUT,
            "READ CAPACITY(16)",
        )?;
        scsi::parse_read_capacity_16(&long[..len])
    }

    /// Runs one command and returns the number of data-in bytes received.
    fn command(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
        what: &'static str,
    ) -> Result<usize, DeviceError> {
        let is_write = matches!(data, Data::Out(_));
        let status = self.transact(cdb, data, timeout, what)?;
        match status.code {
            // A short data-in phase is legal and left to the caller, which
            // knows how many bytes it needs. A short write is data loss.
            CSW_PASSED if is_write && status.residue != 0 => Err(DeviceError::Protocol(format!(
                "{what} left {} bytes unwritten",
                status.residue
            ))),
            CSW_PASSED => Ok(status.data_in_len),
            CSW_FAILED => Err(self.fetch_sense()?.into_error()),
            code => {
                self.reset_recovery();
                Err(DeviceError::Protocol(format!(
                    "{what} ended with status {code:#04x}"
                )))
            }
        }
    }

    fn fetch_sense(&mut self) -> Result<scsi::Sense, DeviceError> {
        let mut raw = [0u8; scsi::SENSE_LEN];
        let status = self.transact(
            &scsi::request_sense(),
            Data::In(&mut raw),
            SETUP_TIMEOUT,
            "REQUEST SENSE",
        )?;
        if status.code != CSW_PASSED {
            self.reset_recovery();
            return Err(DeviceError::Protocol(
                "REQUEST SENSE itself failed".to_string(),
            ));
        }
        scsi::parse_sense(&raw[..status.data_in_len])
    }

    fn transact(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
        what: &'static str,
    ) -> Result<Status, DeviceError> {
        self.tag = self.tag.wrapping_add(1);
        let tag = self.tag;

        let (data_len, direction_in) = match &data {
            Data::None => (0, false),
            Data::In(buf) => (buf.len(), true),
            Data::Out(bytes) => (bytes.len(), false),
        };
        let mut cbw = [0u8; CBW_LEN];
        cbw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(data_len as u32).to_le_bytes());
        cbw[12] = if direction_in { 0x80 } else { 0x00 };
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);

        if let Err(error) = self.transport.bulk_out(&cbw, timeout) {
            return Err(self.transport_failure(error, what));
        }

        let mut data_in_len = 0;
        match data {
            Data::None => {}
            Data::In(buf) => match self.transport.bulk_in(buf, timeout) {
                Ok(len) => data_in_len = len,
                Err(TransportError::Stall) => self.clear_halt(true, what)?,
                Err(error) => return Err(self.transport_failure(error, what)),
            },
            Data::Out(bytes) => match self.transport.bulk_out(bytes, timeout) {
                Ok(()) => {}
                Err(TransportError::Stall) => self.clear_halt(false, what)?,
                Err(error) => return Err(self.transport_failure(error, what)),
            },
        }

        let mut csw = [0u8; CSW_LEN];
        let csw_len = match self.transport.bulk_in(&mut csw, timeout) {
            Ok(len) => len,
            Err(TransportError::Stall) => {
                self.clear_halt(true, what)?;
                match self.transport.bulk_in(&mut csw, timeout) {
                    Ok(len) => len,
                    Err(error) => return Err(self.transport_failure(error, what)),
                }
            }
            Err(error) => return Err(self.transport_failure(error, what)),
        };

        let signature = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
        let csw_tag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
        if csw_len != CSW_LEN || signature != CSW_SIGNATURE || csw_tag != tag {
            self.reset_recovery();
            return Err(DeviceError::Protocol(format!(
                "{what} returned an invalid status block"
            )));
        }
        Ok(Status {
            code: csw[12],
            residue: u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]),
            data_in_len,
        })
    }

    fn clear_halt(&mut self, endpoint_in: bool, what: &'static str) -> Result<(), DeviceError> {
        let result = if endpoint_in {
            self.transport.clear_halt_in()
        } else {
            self.transport.clear_halt_out()
        };
        result.map_err(|error| self.transport_failure(error, what))
    }

    /// Converts a transport error into the error reported to callers,
    /// resynchronising with the device where that is possible.
    fn transport_failure(&mut self, error: TransportError, what: &'static str) -> DeviceError {
        match error {
            TransportError::Disconnected => DeviceError::Detached,
            TransportError::Timeout => {
                self.reset_recovery();
                DeviceError::Timeout(what)
            }
            TransportError::Stall => {
                self.reset_recovery();
                DeviceError::Protocol(format!("{what}: endpoint stalled unexpectedly"))
            }
            TransportError::Other(detail) => DeviceError::Io(format!("{what}: {detail}")),
        }
    }

    /// BOT reset recovery. Its own failures are not reported: the caller is
    /// already returning the error that made recovery necessary, and a
    /// device that cannot be recovered fails the next command too.
    fn reset_recovery(&mut self) {
        let _ = self.transport.mass_storage_reset();
        let _ = self.transport.clear_halt_in();
        let _ = self.transport.clear_halt_out();
    }

    fn blocks_per_command(&self) -> usize {
        (MAX_TRANSFER_BYTES / self.facts.block_size as usize).max(1)
    }
}

impl<T: BulkTransport> BlockDevice for ScsiBotDevice<T> {
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError> {
        check_range(&self.facts, lba, buf.len())?;
        let block_size = self.facts.block_size as usize;
        let mut lba = lba;
        for chunk in buf.chunks_mut(self.blocks_per_command() * block_size) {
            let blocks = (chunk.len() / block_size) as u32;
            let expected = chunk.len();
            let received = match u32::try_from(lba) {
                Ok(lba32) => self.command(
                    &scsi::read_10(lba32, blocks as u16),
                    Data::In(chunk),
                    IO_TIMEOUT,
                    "READ(10)",
                )?,
                Err(_) => self.command(
                    &scsi::read_16(lba, blocks),
                    Data::In(chunk),
                    IO_TIMEOUT,
                    "READ(16)",
                )?,
            };
            if received != expected {
                return Err(DeviceError::Protocol(format!(
                    "read at block {lba} returned {received} of {expected} bytes"
                )));
            }
            lba += u64::from(blocks);
        }
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError> {
        check_range(&self.facts, lba, data.len())?;
        let block_size = self.facts.block_size as usize;
        let mut lba = lba;
        for chunk in data.chunks(self.blocks_per_command() * block_size) {
            let blocks = (chunk.len() / block_size) as u32;
            match u32::try_from(lba) {
                Ok(lba32) => self.command(
                    &scsi::write_10(lba32, blocks as u16),
                    Data::Out(chunk),
                    IO_TIMEOUT,
                    "WRITE(10)",
                )?,
                Err(_) => self.command(
                    &scsi::write_16(lba, blocks),
                    Data::Out(chunk),
                    IO_TIMEOUT,
                    "WRITE(16)",
                )?,
            };
            lba += u64::from(blocks);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), DeviceError> {
        let result = self.command(
            &scsi::synchronize_cache_10(),
            Data::None,
            FLUSH_TIMEOUT,
            "SYNCHRONIZE CACHE",
        );
        match result {
            Ok(_) => Ok(()),
            // A device that does not implement the command has no volatile
            // cache to commit.
            Err(DeviceError::Scsi { key, asc, .. })
                if key == sense_key::ILLEGAL_REQUEST && asc == asc::INVALID_COMMAND =>
            {
                Ok(())
            }
            Err(other) => Err(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};

    enum Pending {
        Data(Vec<u8>),
        Stall,
        Csw([u8; CSW_LEN]),
    }

    struct PendingWrite {
        tag: u32,
        lba: u64,
        len: usize,
    }

    /// A scriptable in-memory mass-storage disk speaking BOT.
    struct FakeDisk {
        block_size: u32,
        block_count: u64,
        blocks: HashMap<u64, Vec<u8>>,
        device_type: u8,
        removable: bool,
        medium_present: bool,
        write_protected: bool,
        supports_sync: bool,
        unit_attention: bool,
        not_ready_polls: u32,
        stall_next_read: bool,
        corrupt_next_csw_tag: bool,
        disconnect_after_commands: Option<u32>,
        sense: (u8, u8),
        pending: VecDeque<Pending>,
        pending_write: Option<PendingWrite>,
        opcodes: Vec<u8>,
        largest_data_phase: usize,
        halts_cleared: u32,
        resets: u32,
    }

    impl FakeDisk {
        fn new(block_count: u64) -> Self {
            FakeDisk {
                block_size: 512,
                block_count,
                blocks: HashMap::new(),
                device_type: 0,
                removable: true,
                medium_present: true,
                write_protected: false,
                supports_sync: true,
                unit_attention: false,
                not_ready_polls: 0,
                stall_next_read: false,
                corrupt_next_csw_tag: false,
                disconnect_after_commands: None,
                sense: (0, 0),
                pending: VecDeque::new(),
                pending_write: None,
                opcodes: Vec::new(),
                largest_data_phase: 0,
                halts_cleared: 0,
                resets: 0,
            }
        }

        fn finish(&mut self, tag: u32, sense: Option<(u8, u8)>) {
            let mut csw = [0u8; CSW_LEN];
            csw[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
            let tag = if std::mem::take(&mut self.corrupt_next_csw_tag) {
                tag ^ 0xFFFF
            } else {
                tag
            };
            csw[4..8].copy_from_slice(&tag.to_le_bytes());
            if let Some(sense) = sense {
                self.sense = sense;
                csw[12] = CSW_FAILED;
            }
            self.pending.push_back(Pending::Csw(csw));
        }

        fn reply(&mut self, tag: u32, data: Vec<u8>) {
            self.largest_data_phase = self.largest_data_phase.max(data.len());
            self.pending.push_back(Pending::Data(data));
            self.finish(tag, None);
        }

        fn in_range(&self, lba: u64, blocks: u64) -> bool {
            lba.checked_add(blocks)
                .is_some_and(|end| end <= self.block_count)
        }

        fn handle_command(&mut self, cbw: &[u8]) {
            let tag = u32::from_le_bytes([cbw[4], cbw[5], cbw[6], cbw[7]]);
            let cdb = &cbw[15..15 + cbw[14] as usize];
            self.opcodes.push(cdb[0]);
            match cdb[0] {
                0x00 => {
                    if std::mem::take(&mut self.unit_attention) {
                        self.finish(tag, Some((0x06, 0x29)));
                    } else if !self.medium_present {
                        self.finish(tag, Some((0x02, 0x3A)));
                    } else if self.not_ready_polls > 0 {
                        self.not_ready_polls -= 1;
                        self.finish(tag, Some((0x02, 0x04)));
                    } else {
                        self.finish(tag, None);
                    }
                }
                0x03 => {
                    let mut sense = vec![0u8; scsi::SENSE_LEN];
                    sense[0] = 0x70;
                    sense[2] = self.sense.0;
                    sense[12] = self.sense.1;
                    self.reply(tag, sense);
                }
                0x12 => {
                    let mut inquiry = vec![0u8; scsi::INQUIRY_LEN];
                    inquiry[0] = self.device_type;
                    inquiry[1] = if self.removable { 0x80 } else { 0 };
                    inquiry[8..16].copy_from_slice(b"FakeCo  ");
                    inquiry[16..32].copy_from_slice(b"Pocket Drive    ");
                    self.reply(tag, inquiry);
                }
                0x25 => {
                    let last = u32::try_from(self.block_count - 1).unwrap_or(u32::MAX);
                    let mut data = last.to_be_bytes().to_vec();
                    data.extend_from_slice(&self.block_size.to_be_bytes());
                    self.reply(tag, data);
                }
                0x9E => {
                    let mut data = vec![0u8; scsi::READ_CAPACITY_16_LEN];
                    data[0..8].copy_from_slice(&(self.block_count - 1).to_be_bytes());
                    data[8..12].copy_from_slice(&self.block_size.to_be_bytes());
                    self.reply(tag, data);
                }
                0x28 | 0x88 | 0x2A | 0x8A => {
                    let (lba, blocks) = if cdb.len() == 10 {
                        (
                            u64::from(u32::from_be_bytes([cdb[2], cdb[3], cdb[4], cdb[5]])),
                            u64::from(u16::from_be_bytes([cdb[7], cdb[8]])),
                        )
                    } else {
                        let mut lba = [0u8; 8];
                        lba.copy_from_slice(&cdb[2..10]);
                        (
                            u64::from_be_bytes(lba),
                            u64::from(u32::from_be_bytes([cdb[10], cdb[11], cdb[12], cdb[13]])),
                        )
                    };
                    let is_read = matches!(cdb[0], 0x28 | 0x88);
                    if !self.in_range(lba, blocks) {
                        self.finish(tag, Some((0x05, 0x21)));
                    } else if is_read && std::mem::take(&mut self.stall_next_read) {
                        self.pending.push_back(Pending::Stall);
                        self.finish(tag, Some((0x03, 0x11)));
                    } else if is_read {
                        let size = self.block_size as usize;
                        let mut data = Vec::with_capacity(blocks as usize * size);
                        for block in lba..lba + blocks {
                            match self.blocks.get(&block) {
                                Some(stored) => data.extend_from_slice(stored),
                                None => data.resize(data.len() + size, 0),
                            }
                        }
                        self.reply(tag, data);
                    } else {
                        self.pending_write = Some(PendingWrite {
                            tag,
                            lba,
                            len: blocks as usize * self.block_size as usize,
                        });
                    }
                }
                0x35 => {
                    let sense = (!self.supports_sync).then_some((0x05, 0x20));
                    self.finish(tag, sense);
                }
                other => panic!("fake disk received unexpected opcode {other:#04x}"),
            }
        }
    }

    impl BulkTransport for FakeDisk {
        fn bulk_out(&mut self, data: &[u8], _timeout: Duration) -> Result<(), TransportError> {
            if let Some(write) = self.pending_write.take() {
                assert_eq!(data.len(), write.len, "data phase length matches the CDB");
                self.largest_data_phase = self.largest_data_phase.max(data.len());
                if self.write_protected {
                    self.finish(write.tag, Some((0x07, 0x27)));
                } else {
                    let size = self.block_size as usize;
                    for (index, block) in data.chunks(size).enumerate() {
                        self.blocks.insert(write.lba + index as u64, block.to_vec());
                    }
                    self.finish(write.tag, None);
                }
                return Ok(());
            }
            if let Some(remaining) = self.disconnect_after_commands.as_mut() {
                if *remaining == 0 {
                    return Err(TransportError::Disconnected);
                }
                *remaining -= 1;
            }
            assert_eq!(data.len(), CBW_LEN);
            assert_eq!(&data[0..4], &CBW_SIGNATURE.to_le_bytes());
            self.handle_command(data);
            Ok(())
        }

        fn bulk_in(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, TransportError> {
            match self
                .pending
                .pop_front()
                .expect("host reads only when data is due")
            {
                Pending::Stall => Err(TransportError::Stall),
                Pending::Data(data) => {
                    buf[..data.len()].copy_from_slice(&data);
                    Ok(data.len())
                }
                Pending::Csw(csw) => {
                    buf[..CSW_LEN].copy_from_slice(&csw);
                    Ok(CSW_LEN)
                }
            }
        }

        fn clear_halt_in(&mut self) -> Result<(), TransportError> {
            self.halts_cleared += 1;
            Ok(())
        }

        fn clear_halt_out(&mut self) -> Result<(), TransportError> {
            self.halts_cleared += 1;
            Ok(())
        }

        fn mass_storage_reset(&mut self) -> Result<(), TransportError> {
            self.resets += 1;
            self.pending.clear();
            self.pending_write = None;
            Ok(())
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn open_reports_identity_and_geometry_from_the_device() {
        let device = ScsiBotDevice::open(FakeDisk::new(60_062_500)).unwrap();
        assert_eq!(
            device.facts(),
            &DeviceFacts {
                vendor: "FakeCo".into(),
                product: "Pocket Drive".into(),
                block_size: 512,
                block_count: 60_062_500,
                removable: true,
            }
        );
    }

    #[test]
    fn open_waits_through_unit_attention_and_spin_up() {
        let mut disk = FakeDisk::new(4096);
        disk.unit_attention = true;
        disk.not_ready_polls = 1;
        let device = ScsiBotDevice::open(disk).unwrap();
        assert_eq!(device.facts().block_count, 4096);
    }

    #[test]
    fn empty_card_reader_opens_with_zero_capacity() {
        let mut disk = FakeDisk::new(4096);
        disk.medium_present = false;
        let device = ScsiBotDevice::open(disk).unwrap();
        assert_eq!(device.facts().capacity_bytes(), 0);
        assert_eq!(device.facts().vendor, "FakeCo");
    }

    #[test]
    fn non_disk_devices_are_rejected() {
        let mut disk = FakeDisk::new(4096);
        disk.device_type = 0x05;
        assert!(matches!(
            ScsiBotDevice::open(disk),
            Err(DeviceError::Unsupported(_))
        ));
    }

    #[test]
    fn data_round_trips_in_commands_of_at_most_64_kib() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(8192)).unwrap();
        let data = pattern(300 * 1024);
        device.write_blocks(100, &data).unwrap();
        let mut read_back = vec![0u8; data.len()];
        device.read_blocks(100, &mut read_back).unwrap();
        assert_eq!(read_back, data);

        let disk = device.into_transport();
        assert_eq!(disk.largest_data_phase, MAX_TRANSFER_BYTES);
        assert_eq!(disk.opcodes.iter().filter(|&&op| op == 0x2A).count(), 5);
        assert_eq!(disk.opcodes.iter().filter(|&&op| op == 0x28).count(), 5);
    }

    #[test]
    fn blocks_beyond_32_bit_addresses_use_16_byte_commands() {
        let block_count = (1u64 << 32) + 4096;
        let mut device = ScsiBotDevice::open(FakeDisk::new(block_count)).unwrap();
        assert_eq!(device.facts().block_count, block_count);

        let lba = (1u64 << 32) + 8;
        let data = pattern(1024);
        device.write_blocks(lba, &data).unwrap();
        let mut read_back = vec![0u8; 1024];
        device.read_blocks(lba, &mut read_back).unwrap();
        assert_eq!(read_back, data);

        let disk = device.into_transport();
        assert!(disk.opcodes.contains(&0x9E));
        assert!(disk.opcodes.contains(&0x8A));
        assert!(disk.opcodes.contains(&0x88));
    }

    #[test]
    fn out_of_range_and_misaligned_requests_never_reach_the_device() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(16)).unwrap();
        assert_eq!(
            device.write_blocks(15, &[0u8; 1024]),
            Err(DeviceError::OutOfRange {
                lba: 15,
                end: 17,
                block_count: 16
            })
        );
        assert_eq!(
            device.read_blocks(0, &mut [0u8; 100]),
            Err(DeviceError::Misaligned {
                len: 100,
                block_size: 512
            })
        );
        let disk = device.into_transport();
        assert!(!disk.opcodes.contains(&0x2A) && !disk.opcodes.contains(&0x28));
    }

    #[test]
    fn write_protected_media_report_a_typed_error() {
        let mut disk = FakeDisk::new(4096);
        disk.write_protected = true;
        let mut device = ScsiBotDevice::open(disk).unwrap();
        assert_eq!(
            device.write_blocks(0, &[0u8; 512]),
            Err(DeviceError::WriteProtected)
        );
    }

    #[test]
    fn stalled_data_phase_is_cleared_and_the_device_stays_usable() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(4096)).unwrap();
        device.write_blocks(7, &pattern(512)).unwrap();
        device.transport.stall_next_read = true;

        let mut buf = [0u8; 512];
        assert_eq!(
            device.read_blocks(7, &mut buf),
            Err(DeviceError::Scsi {
                key: 0x03,
                asc: 0x11,
                ascq: 0
            })
        );
        device.read_blocks(7, &mut buf).unwrap();
        assert_eq!(buf.to_vec(), pattern(512));

        let disk = device.into_transport();
        assert_eq!(disk.halts_cleared, 1);
        assert_eq!(disk.resets, 0);
    }

    #[test]
    fn mismatched_status_tag_triggers_reset_recovery() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(4096)).unwrap();
        device.transport.corrupt_next_csw_tag = true;
        assert!(matches!(
            device.write_blocks(0, &[0u8; 512]),
            Err(DeviceError::Protocol(_))
        ));
        device.write_blocks(0, &[0u8; 512]).unwrap();
        assert_eq!(device.into_transport().resets, 1);
    }

    #[test]
    fn disconnection_is_reported_as_detached() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(4096)).unwrap();
        device.transport.disconnect_after_commands = Some(1);
        device.write_blocks(0, &[0u8; 512]).unwrap();
        assert_eq!(
            device.write_blocks(1, &[0u8; 512]),
            Err(DeviceError::Detached)
        );
    }

    #[test]
    fn flush_succeeds_with_or_without_a_cache_command() {
        let mut device = ScsiBotDevice::open(FakeDisk::new(4096)).unwrap();
        device.flush().unwrap();
        device.transport.supports_sync = false;
        device.flush().unwrap();
        let disk = device.into_transport();
        assert_eq!(disk.opcodes.iter().filter(|&&op| op == 0x35).count(), 2);
    }
}

//! The real [`BulkTransport`]: a usbfs file descriptor driven through `nusb`.
//!
//! On Android the descriptor comes from `UsbDeviceConnection`, which keeps
//! ownership of it. This module therefore works on a duplicate, so dropping
//! the transport never closes the platform's descriptor, and the platform
//! must keep its connection open until the transport is dropped.

use std::os::fd::BorrowedFd;
use std::time::Duration;

use nusb::descriptors::TransferType;
use nusb::transfer::{
    Buffer, Bulk, ControlOut, ControlType, Direction, In, Out, Recipient, TransferError,
};
use nusb::{Device, Endpoint, ErrorKind, Interface, MaybeFuture};

use crate::block::DeviceError;
use crate::bot::{BulkTransport, TransportError};

const CLASS_MASS_STORAGE: u8 = 0x08;
const SUBCLASS_SCSI_TRANSPARENT: u8 = 0x06;
const PROTOCOL_BULK_ONLY: u8 = 0x50;
const REQUEST_MASS_STORAGE_RESET: u8 = 0xFF;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

pub struct NusbTransport {
    interface: Interface,
    bulk_in: Endpoint<Bulk, In>,
    bulk_out: Endpoint<Bulk, Out>,
    out_buffer: Option<Buffer>,
}

impl NusbTransport {
    /// Opens the Bulk-Only mass-storage interface of the device behind `fd`,
    /// detaching the kernel's own storage driver from it.
    pub fn open(fd: BorrowedFd<'_>) -> Result<Self, DeviceError> {
        let owned = fd
            .try_clone_to_owned()
            .map_err(|e| DeviceError::Io(format!("cannot duplicate the USB descriptor: {e}")))?;
        let device = Device::from_fd(owned).wait().map_err(open_error)?;

        let configuration = device.active_configuration().map_err(|e| {
            DeviceError::Unsupported(format!("cannot read the USB configuration: {e}"))
        })?;
        let (interface_number, in_address, out_address) = configuration
            .interface_alt_settings()
            .filter(|alt| {
                alt.alternate_setting() == 0
                    && alt.class() == CLASS_MASS_STORAGE
                    && alt.subclass() == SUBCLASS_SCSI_TRANSPARENT
                    && alt.protocol() == PROTOCOL_BULK_ONLY
            })
            .find_map(|alt| {
                let bulk = |direction: Direction| {
                    alt.endpoints()
                        .find(|endpoint| {
                            endpoint.transfer_type() == TransferType::Bulk
                                && endpoint.direction() == direction
                        })
                        .map(|endpoint| endpoint.address())
                };
                Some((
                    alt.interface_number(),
                    bulk(Direction::In)?,
                    bulk(Direction::Out)?,
                ))
            })
            .ok_or_else(|| {
                DeviceError::Unsupported(
                    "no USB mass-storage (SCSI, Bulk-Only) interface found".to_string(),
                )
            })?;

        let interface = device
            .detach_and_claim_interface(interface_number)
            .wait()
            .map_err(open_error)?;
        let bulk_in = interface
            .endpoint::<Bulk, In>(in_address)
            .map_err(open_error)?;
        let bulk_out = interface
            .endpoint::<Bulk, Out>(out_address)
            .map_err(open_error)?;
        Ok(NusbTransport {
            interface,
            bulk_in,
            bulk_out,
            out_buffer: None,
        })
    }
}

fn open_error(error: nusb::Error) -> DeviceError {
    match error.kind() {
        ErrorKind::Disconnected | ErrorKind::NotFound => DeviceError::Detached,
        _ => DeviceError::Io(error.to_string()),
    }
}

fn transfer_error(error: TransferError) -> TransportError {
    match error {
        TransferError::Stall => TransportError::Stall,
        TransferError::Cancelled => TransportError::Timeout,
        TransferError::Disconnected => TransportError::Disconnected,
        other => TransportError::Other(other.to_string()),
    }
}

fn endpoint_error(error: nusb::Error) -> TransportError {
    match error.kind() {
        ErrorKind::Disconnected | ErrorKind::NotFound => TransportError::Disconnected,
        _ => TransportError::Other(error.to_string()),
    }
}

impl BulkTransport for NusbTransport {
    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> Result<(), TransportError> {
        let mut buffer = match self.out_buffer.take() {
            Some(buffer) if buffer.capacity() >= data.len() => buffer,
            _ => Buffer::new(data.len()),
        };
        buffer.clear();
        buffer.extend_from_slice(data);

        let completion = self.bulk_out.transfer_blocking(buffer, timeout);
        let sent = completion.actual_len;
        self.out_buffer = Some(completion.buffer);
        completion.status.map_err(transfer_error)?;
        if sent != data.len() {
            return Err(TransportError::Other(format!(
                "sent {sent} of {} bytes",
                data.len()
            )));
        }
        Ok(())
    }

    fn bulk_in(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, TransportError> {
        // nusb requires IN requests to be whole packets; a shorter reply
        // ends the transfer early, so over-asking is harmless.
        let packet = self.bulk_in.max_packet_size();
        let request = buf.len().div_ceil(packet) * packet;

        let completion = self
            .bulk_in
            .transfer_blocking(Buffer::new(request), timeout);
        completion.status.map_err(transfer_error)?;
        let received = &completion.buffer[..completion.actual_len];
        if received.len() > buf.len() {
            return Err(TransportError::Other(format!(
                "device sent {} bytes where at most {} were expected",
                received.len(),
                buf.len()
            )));
        }
        buf[..received.len()].copy_from_slice(received);
        Ok(received.len())
    }

    fn clear_halt_in(&mut self) -> Result<(), TransportError> {
        self.bulk_in.clear_halt().wait().map_err(endpoint_error)
    }

    fn clear_halt_out(&mut self) -> Result<(), TransportError> {
        self.bulk_out.clear_halt().wait().map_err(endpoint_error)
    }

    fn mass_storage_reset(&mut self) -> Result<(), TransportError> {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: REQUEST_MASS_STORAGE_RESET,
                    value: 0,
                    index: u16::from(self.interface.interface_number()),
                    data: &[],
                },
                CONTROL_TIMEOUT,
            )
            .wait()
            .map_err(transfer_error)
    }
}

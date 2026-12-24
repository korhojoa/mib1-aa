//! Callback-free attachment for synchronous EP0 requests only.
//! QNX libusbdi permits EP0 on this connection but refuses non-control I/O.
//! Native USB ownership experiment: docs/FIRST-UNIT-RUN.md.
use qnx_usbdi::{ffi as f, DeviceDescriptor, Error, Instance, Result};
use std::{ffi::CString, ptr};

pub(crate) struct SharedControl {
    conn: *mut f::UsbdConnection,
    dev: *mut f::UsbdDevice,
    pipe: *mut f::UsbdPipe,
    descriptor: Box<f::UsbdDeviceDescriptor>,
    path: CString,
    ident: Box<f::UsbdDeviceIdent>,
}

fn check(rc: i32) -> Result<()> {
    if rc == f::EOK {
        Ok(())
    } else {
        Err(Error::Errno(rc))
    }
}

impl SharedControl {
    pub(crate) fn open(path: Option<&str>, instance: &Instance) -> Result<Self> {
        let path = CString::new(path.unwrap_or("/dev/io-usb/io-usb"))
            .map_err(|_| Error::Errno(f::EINVAL))?;
        let ident = Box::new(f::UsbdDeviceIdent {
            vendor: u32::MAX,
            device: u32::MAX,
            dclass: u32::MAX,
            subclass: u32::MAX,
            protocol: u32::MAX,
        });
        let mut owned = Self {
            conn: ptr::null_mut(),
            dev: ptr::null_mut(),
            pipe: ptr::null_mut(),
            // Filled from the cached device descriptor before opening EP0.
            descriptor: Box::new(unsafe { std::mem::zeroed() }),
            path,
            ident,
        };
        let mut parm = f::UsbdConnectParm {
            path: owned.path.as_ptr(),
            vusb: f::USB_VERSION,
            vusbd: f::USBD_VERSION,
            flags: 0,
            argc: 0,
            argv: ptr::null_mut(),
            evtbufsz: 0,
            ident: ptr::from_mut(owned.ident.as_mut()),
            funcs: ptr::null_mut(),
            connect_wait: 2,
            evtprio: 0,
            reserved: [0; 13],
        };
        // SAFETY: all pointed-to storage outlives the connection. No callbacks
        // or non-control pipes are registered on this shared attachment.
        unsafe {
            check(f::usbd_connect(&raw mut parm, &raw mut owned.conn))?;
            if owned.conn.is_null() {
                return Err(Error::Errno(f::EIO));
            }
            let mut raw = instance.raw();
            check(f::usbd_attach(
                owned.conn,
                &raw mut raw,
                0,
                &raw mut owned.dev,
            ))?;
            if owned.dev.is_null() {
                return Err(Error::Errno(f::EIO));
            }
            let dd = f::usbd_device_descriptor(owned.dev, ptr::null_mut());
            if dd.is_null() {
                return Err(Error::BadDescriptor);
            }
            *owned.descriptor = ptr::read_unaligned(dd);
            check(f::usbd_open_pipe(
                owned.dev,
                ptr::from_mut(owned.descriptor.as_mut()).cast(),
                &raw mut owned.pipe,
            ))?;
        }
        if owned.conn.is_null() || owned.dev.is_null() || owned.pipe.is_null() {
            return Err(Error::Errno(f::EIO));
        }
        Ok(owned)
    }

    pub(crate) fn descriptor(&self) -> DeviceDescriptor {
        DeviceDescriptor::from_raw(&self.descriptor)
    }

    pub(crate) fn control(
        &self,
        request: u8,
        rtype: u8,
        value_index: (u16, u16),
        data: &mut [u8],
        input: bool,
        timeout: u32,
    ) -> Result<usize> {
        let length = u32::try_from(data.len()).map_err(|_| Error::Errno(f::EINVAL))?;
        let transfer = Transfer::new(data.len().max(1))?;
        // SAFETY: the DMA allocation has at least data.len() bytes, the URB and
        // EP0 remain live until synchronous I/O returns, and copy sizes are bounded.
        unsafe {
            if !input {
                ptr::copy_nonoverlapping(data.as_ptr(), transfer.buffer.cast(), data.len());
            }
            let flags = if input {
                f::URB_DIR_IN | f::URB_SHORT_XFER_OK
            } else {
                f::URB_DIR_OUT
            };
            check(f::usbd_setup_vendor(
                transfer.urb,
                flags,
                u16::from(request),
                u16::from(rtype),
                value_index.0,
                value_index.1,
                transfer.buffer,
                length,
            ))?;
            check(f::usbd_io(
                transfer.urb,
                self.pipe,
                None,
                ptr::null_mut(),
                timeout,
            ))?;
            let mut status = 0;
            let mut received = 0;
            check(f::usbd_urb_status(
                transfer.urb,
                &raw mut status,
                &raw mut received,
            ))?;
            // No-data control requests use EOK alone, as the exclusive wrapper
            // does. Data stages must report successful completion.
            if length != 0 && status & f::USBD_URB_STATUS_MASK != f::USBD_STATUS_CMP {
                return Err(Error::Status(status));
            }
            let received = usize::try_from(received)
                .unwrap_or(usize::MAX)
                .min(data.len());
            if input {
                ptr::copy_nonoverlapping(transfer.buffer.cast(), data.as_mut_ptr(), received);
            }
            Ok(if input { received } else { data.len() })
        }
    }
}

impl Drop for SharedControl {
    fn drop(&mut self) {
        // SAFETY: synchronous I/O has returned; no callback or other user can
        // reference these handles. Close EP0, detach, then disconnect.
        unsafe {
            if !self.pipe.is_null() {
                check_cleanup("EP0 close", f::usbd_close_pipe(self.pipe));
            }
            if !self.dev.is_null() {
                check_cleanup("detach", f::usbd_detach(self.dev));
            }
            if !self.conn.is_null() {
                check_cleanup("disconnect", f::usbd_disconnect(self.conn));
            }
        }
    }
}
fn check_cleanup(operation: &str, rc: i32) {
    if rc != 0 {
        qnx_usbdi::clock::log(format_args!("aa-usb: shared {operation} rc={rc}"));
    }
}
struct Transfer {
    urb: *mut f::UsbdUrb,
    buffer: *mut std::ffi::c_void,
}
impl Transfer {
    fn new(bytes: usize) -> Result<Self> {
        // SAFETY: allocator results are owned here, checked, and freed below.
        let transfer = unsafe {
            Self {
                urb: f::usbd_alloc_urb(ptr::null_mut()),
                buffer: f::usbd_alloc(bytes),
            }
        };
        if transfer.urb.is_null() || transfer.buffer.is_null() {
            return Err(Error::Errno(f::ENOMEM));
        }
        Ok(transfer)
    }
}
impl Drop for Transfer {
    fn drop(&mut self) {
        // SAFETY: synchronous I/O has returned before transfer storage is freed.
        unsafe {
            if !self.urb.is_null() {
                f::usbd_free_urb(self.urb);
            }
            if !self.buffer.is_null() {
                f::usbd_free(self.buffer);
            }
        }
    }
}

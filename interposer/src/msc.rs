#![allow(dead_code)]

use defmt::info;
use embassy_usb::driver::{Driver, EndpointIn, EndpointOut, Endpoint};
use embassy_usb::Builder;
use embassy_usb::Handler;
use embassy_usb::control::{InResponse, OutResponse, Recipient, RequestType};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_time::{with_timeout, Duration};
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;

pub static WP_STATE:     AtomicBool = AtomicBool::new(true);
pub static SCSI_LOG:     AtomicBool = AtomicBool::new(true);
pub static CARD_REMOVED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

const CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC" little-endian
const CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS" little-endian

const CSW_OK:   u8 = 0;
const CSW_FAIL: u8 = 1;

const SCSI_TEST_UNIT_READY:     u8 = 0x00;
const SCSI_REQUEST_SENSE:       u8 = 0x03;
const SCSI_INQUIRY:             u8 = 0x12;
const SCSI_MODE_SENSE_6:        u8 = 0x1A;
const SCSI_MODE_SENSE_10:       u8 = 0x5A;
const SCSI_START_STOP_UNIT:     u8 = 0x1B;
const SCSI_PREVENT_ALLOW:       u8 = 0x1E;
const SCSI_READ_CAPACITY_10:    u8 = 0x25;
const SCSI_READ_10:             u8 = 0x28;
const SCSI_WRITE_10:            u8 = 0x2A;

/// Handles BOT class-specific control requests on behalf of the MSC interface.
/// Must be registered with the USB builder via builder.handler() before build().
pub struct MscControl;

impl Handler for MscControl {
    fn control_out(&mut self, req: embassy_usb::control::Request, _data: &[u8])
            -> Option<OutResponse> {
        // BOT Mass Storage Reset (class, interface, bRequest=0xFF)
        // ACK it so Linux doesn't escalate to a USB device reset.
        if req.request_type == RequestType::Class
            && req.recipient == Recipient::Interface
            && req.request == 0xFF
        {
            return Some(OutResponse::Accepted);
        }
        None
    }

    fn control_in<'a>(&'a mut self, req: embassy_usb::control::Request,
                      buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        // Get Max LUN (class, interface, bRequest=0xFE) — single LUN, index 0.
        if req.request_type == RequestType::Class
            && req.recipient == Recipient::Interface
            && req.request == 0xFE
        {
            buf[0] = 0;
            return Some(InResponse::Accepted(&buf[..1]));
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq)]
enum SenseState { Good, NotReady, UnitAttention, WriteProtected,
    ParametersChanged }

pub struct Msc<'d, D: Driver<'d>> {
    ep_out:        D::EndpointOut,
    ep_in:         D::EndpointIn,
    sense:         SenseState,
    write_protect: bool,
    prev_scsi:     u8,
    in_dots:       bool,
}

pub trait SdAccess {
    async fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> bool;
    async fn write_sector(&mut self, lba: u32, buf: &[u8; 512]) -> bool;
    fn capacity_sectors(&self) -> u32;
    fn is_present(&self) -> bool;
}

impl<'d, D: Driver<'d>> Msc<'d, D> {
    pub fn new(builder: &mut Builder<'d, D>, control: &'d mut MscControl) -> Self {
        builder.handler(control);
        let (ep_out, ep_in) = {
            let mut func = builder.function(0x08, 0x06, 0x50);
            let mut iface = func.interface();
            let mut alt = iface.alt_setting(0x08, 0x06, 0x50, None);
            let ep_out = alt.endpoint_bulk_out(None, 512);
            let ep_in  = alt.endpoint_bulk_in(None, 512);
            (ep_out, ep_in)
        };
        Self { ep_out, ep_in, sense: SenseState::UnitAttention, write_protect: true,
               prev_scsi: 0xFF, in_dots: false }
    }

    pub async fn run<S: SdAccess>(&mut self, sd: &mut S) {
        // Clear any stale removal signal from a previous run cycle.
        CARD_REMOVED.try_take();
        self.ep_out.wait_enabled().await;
        info!("MSC: endpoint enabled");
        loop {
            // Sync WP state at the top of every iteration so that changes made
            // by disconnect_task (soft-disconnect for WP toggle) are picked up
            // before the host's first MODE SENSE after reconnect.
            self.write_protect = WP_STATE.load(Ordering::Relaxed);
            let mut cbw = [0u8; 512];
            let n = match select(
                self.ep_out.read(&mut cbw),
                CARD_REMOVED.wait(),
            ).await {
                Either::First(Ok(n))  => n,
                Either::First(Err(_)) => {
                    self.ep_out.wait_enabled().await;
                    self.write_protect = WP_STATE.load(Ordering::Relaxed);
                    continue;
                }
                Either::Second(_)     => { info!("MSC: card removed"); return; }
            };
            if n < 31 {
                info!("MSC: short CBW ({})", n);
                continue;
            }

            let sig = u32::from_le_bytes(cbw[0..4].try_into().unwrap());
            if sig != CBW_SIGNATURE {
                info!("MSC: bad CBW signature {:08x}", sig);
                continue;
            }

            let tag    = u32::from_le_bytes(cbw[4..8].try_into().unwrap());
            let length = u32::from_le_bytes(cbw[8..12].try_into().unwrap());
            let flags  = cbw[12];
            let cb_len = (cbw[14] & 0x1F) as usize;
            let cb     = &cbw[15..15 + cb_len.min(16)];

            let status = self.handle_scsi(cb, flags, length, sd).await;

            let mut csw = [0u8; 13];
            csw[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
            csw[4..8].copy_from_slice(&tag.to_le_bytes());
            csw[8..12].copy_from_slice(&0u32.to_le_bytes());
            csw[12] = status;
            let _ = self.write_all(&csw).await;
        }
    }

    pub fn signal_unit_attention(&mut self) {
        self.sense = SenseState::UnitAttention;
    }

    pub async fn run_no_card(&mut self, card_present: &AtomicBool) {
        self.sense = SenseState::NotReady;
        loop {
            if card_present.load(Ordering::Relaxed) { return; }

            let mut cbw = [0u8; 512];
            let n = match with_timeout(
                Duration::from_millis(200),
                self.ep_out.read(&mut cbw)
            ).await {
                Ok(Ok(n))  => n,
                Ok(Err(_)) => { self.ep_out.wait_enabled().await; continue; }
                Err(_)     => continue,  // timeout — recheck card_present
            };

            if n < 31 { continue; }
            let sig = u32::from_le_bytes(cbw[0..4].try_into().unwrap());
            if sig != CBW_SIGNATURE { continue; }

            let tag    = u32::from_le_bytes(cbw[4..8].try_into().unwrap());
            let length = u32::from_le_bytes(cbw[8..12].try_into().unwrap());
            let cb_len = (cbw[14] & 0x1F) as usize;
            let cb     = &cbw[15..15 + cb_len.min(16)];

            // INQUIRY and REQUEST_SENSE must succeed (CSW_OK) even without
            // media — INQUIRY lets the host create the SCSI device object,
            // REQUEST_SENSE tells it why TEST_UNIT_READY failed.
            // Everything else fails (CSW_FAIL).
            let status = match cb[0] {
                SCSI_INQUIRY if cbw[12] & 0x80 != 0 => {
                    let mut r = [0u8; 36];
                    r[0] = 0x00;    // direct access block device
                    r[1] = 0x80;    // removable
                    r[2] = 0x02;    // SCSI-2
                    r[3] = 0x02;    // response data format
                    r[4] = 31;      // additional length
                    r[8..16].copy_from_slice(b"Interpos");
                    r[16..32].copy_from_slice(b"SD Card         ");
                    r[32..36].copy_from_slice(b"1.00");
                    let n = (length as usize).min(r.len());
                    let _ = self.write_all(&r[..n]).await;
                    CSW_OK
                }
                SCSI_REQUEST_SENSE if cbw[12] & 0x80 != 0 => {
                    let mut r = [0u8; 18];
                    r[0] = 0x70;
                    r[2] = 0x02; r[12] = 0x3A;  // NOT READY, medium not present
                    r[7] = 10;
                    let n = (length as usize).min(r.len());
                    let _ = self.write_all(&r[..n]).await;
                    CSW_OK
                }
                SCSI_START_STOP_UNIT | SCSI_PREVENT_ALLOW => CSW_OK,
                _ => CSW_FAIL,
            };

            let mut csw = [0u8; 13];
            csw[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
            csw[4..8].copy_from_slice(&tag.to_le_bytes());
            csw[8..12].copy_from_slice(&0u32.to_le_bytes());
            csw[12] = status;
            let _ = self.write_all(&csw).await;
        }
    }

    async fn handle_scsi<S: SdAccess>
            (&mut self, cb: &[u8], flags: u8, length: u32, sd: &mut S) -> u8 {
        if cb.is_empty() { return CSW_FAIL; }
        if SCSI_LOG.load(Ordering::Relaxed) {
            if cb[0] == self.prev_scsi {
                serial_log!(".");
                self.in_dots = true;
            } else {
                if self.in_dots { serial_log!("\r\n"); }
                serial_log!("[scsi {:02x}]\r\n", cb[0]);
                self.prev_scsi = cb[0];
                self.in_dots = false;
            }
        }
        // Standard SCSI: UnitAttention blocks all commands except INQUIRY
        // and REQUEST_SENSE.  This causes the host's block layer to
        // immediately do error recovery (REQUEST_SENSE → sd_revalidate_disk)
        // on any I/O, rather than waiting for the next periodic
        // TEST_UNIT_READY poll which can be 30+ seconds away.
        let dir_in = flags & 0x80 != 0;
        if (self.sense == SenseState::UnitAttention || self.sense == SenseState::NotReady)
            && cb[0] != SCSI_INQUIRY
            && cb[0] != SCSI_REQUEST_SENSE
        {
            // Drain data-out payload before failing so the BOT stream stays
            // intact — otherwise the next CBW read sees write data instead.
            if SCSI_LOG.load(Ordering::Relaxed) { serial_log!("[scsi {:02x} blk]\r\n", cb[0]); }
            if !dir_in && length > 0 {
                let mut buf = [0u8; 512];
                let mut rem = length as usize;
                while rem > 0 {
                    match self.ep_out.read(&mut buf[..rem.min(512)]).await {
                        Ok(n)  => rem = rem.saturating_sub(n),
                        Err(_) => break,
                    }
                }
            }
            return CSW_FAIL;
        }
        match cb[0] {
            SCSI_TEST_UNIT_READY => {
                if self.sense == SenseState::UnitAttention {
                    CSW_FAIL  // leave sense for REQUEST_SENSE to read and clear
                } else if !sd.is_present() {
                    self.sense = SenseState::NotReady;
                    CSW_FAIL
                } else {
                    self.sense = SenseState::Good;
                    CSW_OK
                }
            }
            SCSI_INQUIRY => {
                info!("MSC: INQUIRY");
                if dir_in {
                    let mut r = [0u8; 36];
                    r[0] = 0x00;    // direct access block device
                    r[1] = 0x80;    // removable
                    r[2] = 0x02;    // SCSI-2
                    r[3] = 0x02;    // response data format
                    r[4] = 31;      // additional length = 36 - 5
                    r[8..16].copy_from_slice(b"Interpos");
                    r[16..32].copy_from_slice(b"SD Card         ");
                    r[32..36].copy_from_slice(b"1.00");
                    let n = (length as usize).min(r.len());
                    let _ = self.write_all(&r[..n]).await;
                }
                CSW_OK
            }
            SCSI_REQUEST_SENSE => {
                info!("MSC: REQUEST SENSE");
                if dir_in {
                    let mut r = [0u8; 18];
                    r[0] = 0x70;    // current errors
                    match self.sense {
                        SenseState::Good          => { r[2] = 0x00; }
                        SenseState::NotReady      => {
                            r[2] = 0x02; r[12] = 0x3A; // medium not present
                        }
                        SenseState::UnitAttention => {
                            r[2] = 0x06; r[12] = 0x28; // medium changed
                        }
                        SenseState::WriteProtected => {
                            r[2] = 0x07; r[12] = 0x27;
                        }
                        SenseState::ParametersChanged => {
                            r[2] = 0x06; r[12] = 0x2A; r[13] = 0x01;
                        }
                    }
                    self.sense = SenseState::Good;
                    r[7] = 10;
                    let n = (length as usize).min(r.len());
                    let _ = self.write_all(&r[..n]).await;
                }
                CSW_OK
            }
            SCSI_MODE_SENSE_6 => {
                info!("MSC: MODE SENSE(6)");
                if dir_in {
                    let mut r = [0x03u8, 0x00, 0x00, 0x00];
                    r[2]      = if self.write_protect { 0x80 } else { 0x00 };
                    let n     = (length as usize).min(r.len());
                    let _     = self.write_all(&r[..n]).await;
                }
                CSW_OK
            }
            SCSI_MODE_SENSE_10 => {
                info!("MSC: MODE SENSE(10)");
                if dir_in {
                    // 8-byte header; WP in byte 3 bit 7
                    let mut r = [0u8; 8];
                    r[0] = 0x00; r[1] = 0x06; // mode data length = 6 (excl. these 2 bytes)
                    r[3] = if self.write_protect { 0x80 } else { 0x00 };
                    let n = (length as usize).min(r.len());
                    let _ = self.write_all(&r[..n]).await;
                }
                CSW_OK
            }
            SCSI_START_STOP_UNIT | SCSI_PREVENT_ALLOW => CSW_OK,
            SCSI_READ_CAPACITY_10 => {
                if !sd.is_present() {
                    self.sense = SenseState::NotReady;
                    return CSW_FAIL;
                }
                info!("MSC: READ CAPACITY(10)");
                let last_lba = sd.capacity_sectors() - 1;
                let mut r = [0u8; 8];
                r[0..4].copy_from_slice(&last_lba.to_be_bytes());   // last LBA
                r[4..8].copy_from_slice(&512u32.to_be_bytes());
                let _ = self.write_all(&r).await;
                CSW_OK
            }
            SCSI_READ_10 => {
                if cb.len() < 9 { return CSW_FAIL; }
                let lba     = u32::from_be_bytes(cb[2..6].try_into().unwrap());
                let sectors = u16::from_be_bytes(cb[7..9].try_into().unwrap());
                info!("MSC: READ(10) lba={} sectors={}", lba, sectors);
                let mut buf = [0u8; 512];
                for i in 0..sectors {
                    if !sd.read_sector(lba + i as u32, &mut buf).await {
                        self.sense = SenseState::NotReady;
                        return CSW_FAIL;
                    }
                    if self.write_all(&buf).await.is_err() {
                        self.sense = SenseState::NotReady;
                        return CSW_FAIL;
                    }
                }
                CSW_OK
            }
            SCSI_WRITE_10 => {
                if cb.len() < 9 { return CSW_FAIL; }
                let lba     = u32::from_be_bytes(cb[2..6].try_into().unwrap());
                let sectors = u16::from_be_bytes(cb[7..9].try_into().unwrap());
                if self.write_protect {
                    info!("MSC: WRITE(10) lba={} sectors={} REJECTED (write-protected)",
                            lba, sectors);
                    // Drain the incoming sector data before failing — without
                    // this the next CBW read sees write data instead, breaking BOT.
                    let mut buf = [0u8; 512];
                    for _ in 0..sectors {
                        let _ = self.read_sector_buf(&mut buf).await;
                    }
                    self.sense = SenseState::WriteProtected;
                    return CSW_FAIL;
                }
                info!("MSC: WRITE(10) lba={} sectors={}", lba, sectors);
                let mut buf = [0u8; 512];
                for i in 0..sectors {
                    if self.read_sector_buf(&mut buf).await.is_err() {
                        self.sense = SenseState::NotReady;
                        return CSW_FAIL;
                    }
                    if !sd.write_sector(lba + i as u32, &buf).await {
                        self.sense = SenseState::NotReady;
                        return CSW_FAIL;
                    }
                }
                CSW_OK
            }
            op => {
                info!("MSC: unknown opcode {:02x}", op);
                if SCSI_LOG.load(Ordering::Relaxed) { serial_log!("[scsi {:02x} unk]\r\n", op); }
                CSW_FAIL
            }
        }
    }

    async fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        let mut pos = 0;
        while pos < buf.len() {
            let n = self.ep_out.read(&mut buf[pos..]).await.map_err(|_| ())?;
            pos += n;
        }
        Ok(())
    }

    async fn write_all(&mut self, buf: &[u8]) -> Result<(), ()> {
        let mut pos = 0;
        while pos < buf.len() {
            let end = (pos + 512).min(buf.len());
            self.ep_in.write(&buf[pos..end]).await.map_err(|_| ())?;
            pos = end;
        }
        Ok(())
    }

    async fn read_sector_buf(&mut self, buf: &mut [u8; 512]) ->
                Result<(), ()> {
        let mut pos = 0;
        while pos < 512 {
            let n = self.ep_out.read(&mut buf[pos..]).await.map_err(|_| ())?;
            pos += n;
        }
        Ok(())
    }

}

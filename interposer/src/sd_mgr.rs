//! SD card manager — owns the SDMMC peripheral and arbitrates access between
//! the MSC task (sector-level I/O) and the password manager (file-level I/O).

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::info;
use heapless::String as HString;
use embassy_futures::select::{select3, Either3};
use embassy_stm32::gpio::{Input, Pull};
use embassy_stm32::sdmmc::{Config as SdmmcConfig, Sdmmc};
use embassy_stm32::sdmmc::sd::{Addressable, CmdBlock, DataBlock, StorageDevice};
use embassy_stm32::time::Hertz;
use embassy_stm32::Peri;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;

use crate::msc::SdAccess;
use crate::Irqs;
use crate::serial_log;

// ── Card state (read by MscProxy and msc_task) ────────────────────────────────

pub static CARD_PRESENT:  AtomicBool = AtomicBool::new(false);
static CAPACITY_SECTORS:  AtomicU32  = AtomicU32::new(0);

// ── Shared 512-byte sector buffer ────────────────────────────────────────────
// Access is serialised by the request/response protocol (MSC_REQ capacity = 1).

static SECTOR_BUF: Mutex<CriticalSectionRawMutex, [u8; 512]> = Mutex::new([0u8; 512]);

// ── Credential storage ────────────────────────────────────────────────────────

const MAX_CREDS: usize = 16;

pub struct CredRef {
    pub display:  &'static str,
    pub label:    &'static str,
    pub username: &'static str,
    pub password: &'static str,
}

#[derive(Copy, Clone)]
struct CredBounds {
    display:  (u16, u16),
    label:    (u16, u16),
    username: (u16, u16),
    password: (u16, u16),
}

const EMPTY_BOUNDS: CredBounds = CredBounds {
    display: (0, 0), label: (0, 0), username: (0, 0), password: (0, 0),
};

static mut FILE_BUF:    [u8; 4096]              = [0u8; 4096];
static mut CRED_BOUNDS: [CredBounds; MAX_CREDS] = [EMPTY_BOUNDS; MAX_CREDS];
static     CRED_COUNT:  AtomicU32               = AtomicU32::new(0);
pub static CREDS_READY: AtomicBool              = AtomicBool::new(false);

/// Signal from kbd_task: true = arm (load credentials), false = disarm (clear).
pub static ARM_SIGNAL: Signal<CriticalSectionRawMutex, bool> = Signal::new();

/// Wipe all credential data from memory and mark store as not ready.
pub fn clear_credentials() {
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(FILE_BUF);
        buf.fill(0);
        let bounds = &mut *core::ptr::addr_of_mut!(CRED_BOUNDS);
        for b in bounds.iter_mut() { *b = EMPTY_BOUNDS; }
    }
    CRED_COUNT.store(0, Ordering::Release);
    CREDS_READY.store(false, Ordering::Release);
    info!("CRED: cleared");
}

pub fn cred_count() -> usize {
    CRED_COUNT.load(Ordering::Acquire) as usize
}

pub fn get_cred(i: usize) -> Option<CredRef> {
    if i >= cred_count() { return None; }
    let b = unsafe { (*core::ptr::addr_of!(CRED_BOUNDS))[i] };
    fn s(r: (u16, u16)) -> &'static str {
        if r.0 == r.1 { return ""; }
        unsafe {
            core::str::from_utf8_unchecked(
                &(&(*core::ptr::addr_of!(FILE_BUF)))[r.0 as usize..r.1 as usize]
            )
        }
    }
    Some(CredRef {
        display:  s(b.display),
        label:    s(b.label),
        username: s(b.username),
        password: s(b.password),
    })
}

// ── MSC request / response ────────────────────────────────────────────────────

pub enum MscReq  { Read(u32), Write(u32) }
pub enum MscResp { Read(bool), Write(bool) }

static MSC_REQ:  Channel<CriticalSectionRawMutex, MscReq,  1> = Channel::new();
static MSC_RESP: Signal<CriticalSectionRawMutex, MscResp>     = Signal::new();

// ── PM request / response (stub — expanded when FAT access is added) ──────────

// (to be added)

// ── MscProxy — SdAccess impl routing sector I/O through the SD manager ────────

pub struct MscProxy;

impl SdAccess for MscProxy {
    async fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> bool {
        MSC_REQ.send(MscReq::Read(lba)).await;
        let ok = matches!(MSC_RESP.wait().await, MscResp::Read(true));
        if ok {
            buf.copy_from_slice(&*SECTOR_BUF.lock().await);
        }
        ok
    }

    async fn write_sector(&mut self, lba: u32, buf: &[u8; 512]) -> bool {
        {
            let mut guard = SECTOR_BUF.lock().await;
            guard.copy_from_slice(buf);
        }
        MSC_REQ.send(MscReq::Write(lba)).await;
        matches!(MSC_RESP.wait().await, MscResp::Write(true))
    }

    fn capacity_sectors(&self) -> u32 { CAPACITY_SECTORS.load(Ordering::Relaxed) }
    fn is_present(&self)      -> bool { CARD_PRESENT.load(Ordering::Relaxed) }
}

// ── SD manager task ───────────────────────────────────────────────────────────

#[embassy_executor::task]
pub async fn sd_task(
    sdmmc: Peri<'static, embassy_stm32::peripherals::SDMMC1>,
    dma:   Peri<'static, embassy_stm32::peripherals::DMA2_CH3>,
    clk:   Peri<'static, embassy_stm32::peripherals::PC12>,
    cmd:   Peri<'static, embassy_stm32::peripherals::PD2>,
    d0:    Peri<'static, embassy_stm32::peripherals::PC8>,
    d1:    Peri<'static, embassy_stm32::peripherals::PC9>,
    d2:    Peri<'static, embassy_stm32::peripherals::PC10>,
    d3:    Peri<'static, embassy_stm32::peripherals::PC11>,
    cdet:  Peri<'static, embassy_stm32::peripherals::PE3>,
) {
    let cdet_pin = Input::new(cdet, Pull::None);
    // let mut sd_hw = Sdmmc::new_1bit(sdmmc, dma, Irqs, clk, cmd, d0,
    //                                 SdmmcConfig::default());
    let mut sd_hw = Sdmmc::new_4bit(sdmmc, dma, Irqs, clk, cmd,
                                    d0, d1, d2, d3,
                                    SdmmcConfig::default());
    let mut cmd_block = CmdBlock::new();

    loop {
        // ── Phase 1: no card ─────────────────────────────────────────────────
        // Drain MSC requests and handle ARM_SIGNAL (disarm only — no card to read).
        CARD_PRESENT.store(false, Ordering::Relaxed);
        loop {
            if cdet_pin.is_low() { break; }
            match select3(MSC_REQ.receive(), Timer::after_millis(100),
                          ARM_SIGNAL.wait()).await {
                Either3::First(req) => respond_fail(req),
                Either3::Second(_)  => {}
                Either3::Third(arm) => {
                    if !arm { clear_credentials(); }
                    // arm=true with no card: ignored — card must be present to arm
                }
            }
        }
        Timer::after_millis(100).await; // debounce

        // ── Phase 2: initialise card ──────────────────────────────────────────
        let mut dev = match StorageDevice::new_sd_card(
                // Hertz(400_000) for testing Hertz(12_000_000) is more normal
                &mut sd_hw, &mut cmd_block, Hertz(400_000)).await {
            Ok(dev) => dev,
            Err(e)  => {
                serial_log!("SD: init failed: {:?}\r\n",
                            defmt::Debug2Format(&e));

                info!("SD: init failed: {:?}", e);
                Timer::after_millis(500).await;
                continue;
            }
        };
        let sectors = (dev.card().size() / 512) as u32;
        CAPACITY_SECTORS.store(sectors, Ordering::Relaxed);
        CARD_PRESENT.store(true, Ordering::Relaxed);
        serial_log!("SD: {} sectors ready\r\n", sectors);
        info!("SD: {} sectors ready", sectors);
        fat_list_root(&mut dev).await;
        // Credentials loaded at boot via ARM_SIGNAL=true from main.
        // Reloaded on arm (Pause), cleared on disarm or card removal.

        // ── Phase 3: service requests until card removed ──────────────────────
        loop {
            match select3(MSC_REQ.receive(), Timer::after_millis(100),
                          ARM_SIGNAL.wait()).await {
                Either3::First(MscReq::Read(lba)) => {
                    // Read from SD into local block, then copy to shared buf.
                    let mut block = DataBlock::new();
                    let ok = dev.read_block(lba, &mut block).await.is_ok();
                    if ok {
                        let mut buf = SECTOR_BUF.lock().await;
                        for (i, w) in block.0.iter().enumerate() {
                            buf[i*4..i*4+4].copy_from_slice(&w.to_le_bytes());
                        }
                    }
                    MSC_RESP.signal(MscResp::Read(ok));
                }
                Either3::First(MscReq::Write(lba)) => {
                    // Copy from shared buf into local block, then write to SD.
                    let mut block = DataBlock::new();
                    {
                        let buf = SECTOR_BUF.lock().await;
                        for (i, w) in block.0.iter_mut().enumerate() {
                            *w = u32::from_le_bytes(buf[i*4..i*4+4].try_into().unwrap());
                        }
                    }
                    let ok = dev.write_block(lba, &block).await.is_ok();
                    MSC_RESP.signal(MscResp::Write(ok));
                }
                Either3::Second(_) => {
                    if cdet_pin.is_high() {
                        serial_log!("SD: card removed\r\n");
                        info!("SD: card removed");
                        crate::msc::CARD_REMOVED.signal(());
                        clear_credentials();
                        break; // → Phase 1
                    }
                }
                Either3::Third(arm) => {
                    if arm { load_credentials(&mut dev).await; }
                    else   { clear_credentials(); }
                }
            }
        }
    }
}

fn respond_fail(req: MscReq) {
    match req {
        MscReq::Read(_)  => MSC_RESP.signal(MscResp::Read(false)),
        MscReq::Write(_) => MSC_RESP.signal(MscResp::Write(false)),
    }
}

// ── Minimal async FAT reader ──────────────────────────────────────────────────
// Read a sector from the SD card, converting DataBlock ([u32;128]) → [u8;512].

async fn fat_sector<'a, 'b, T: Addressable>(
    dev: &mut StorageDevice<'a, 'b, T>,
    lba: u32,
) -> Option<[u8; 512]> {
    let mut block = DataBlock::new();
    dev.read_block(lba, &mut block).await.ok()?;
    let mut buf = [0u8; 512];
    for (i, &w) in block.0.iter().enumerate() {
        buf[i*4..i*4+4].copy_from_slice(&w.to_le_bytes());
    }
    Some(buf)
}

/// Follow one step in the FAT cluster chain; returns None at end-of-chain.
async fn fat_next_cluster<'a, 'b, T: Addressable>(
    dev: &mut StorageDevice<'a, 'b, T>,
    fat_start: u32,
    is_fat32: bool,
    cluster: u32,
) -> Option<u32> {
    let off  = cluster as usize * if is_fat32 { 4 } else { 2 };
    let fsec = fat_start + (off / 512) as u32;
    let fbyt = off % 512;
    let fs   = fat_sector(dev, fsec).await?;
    let next = if is_fat32 {
        u32::from_le_bytes(fs[fbyt..fbyt+4].try_into().unwrap()) & 0x0FFF_FFFF
    } else {
        u16::from_le_bytes(fs[fbyt..fbyt+2].try_into().unwrap()) as u32
    };
    let eoc = if is_fat32 { 0x0FFF_FFF8u32 } else { 0xFFF8u32 };
    if next >= eoc { None } else { Some(next) }
}

/// Parse MBR + BPB, then log every short-name directory entry in the root.
/// Called once after card init to prove FAT reading works.
pub async fn fat_list_root<'a, 'b, T: Addressable>(dev: &mut StorageDevice<'a, 'b, T>) {
    // ── MBR ──────────────────────────────────────────────────────────────────
    let mbr = match fat_sector(dev, 0).await {
        Some(s) => s,
        None => { info!("FAT: sector 0 read failed"); return; }
    };
    if mbr[510] != 0x55 || mbr[511] != 0xAA {
        info!("FAT: no MBR signature");
        return;
    }
    let part_start = u32::from_le_bytes(mbr[454..458].try_into().unwrap());

    // ── BPB ──────────────────────────────────────────────────────────────────
    let bpb = match fat_sector(dev, part_start).await {
        Some(s) => s,
        None => { info!("FAT: BPB read failed"); return; }
    };
    let spc          = bpb[13] as u32;
    let reserved     = u16::from_le_bytes(bpb[14..16].try_into().unwrap()) as u32;
    let num_fats     = bpb[16] as u32;
    let root_entries = u16::from_le_bytes(bpb[17..19].try_into().unwrap()) as u32;
    let fat16_size   = u16::from_le_bytes(bpb[22..24].try_into().unwrap()) as u32;
    let fat32_size   = u32::from_le_bytes(bpb[36..40].try_into().unwrap());
    let root_cluster = u32::from_le_bytes(bpb[44..48].try_into().unwrap());
    let fat_size     = if fat16_size != 0 { fat16_size } else { fat32_size };
    let is_fat32     = root_entries == 0;

    let fat_start    = part_start + reserved;
    let root_start   = fat_start + num_fats * fat_size;
    let root_sectors = (root_entries * 32 + 511) / 512;
    let data_start   = root_start + if is_fat32 { 0 } else { root_sectors };

    info!("FAT: {} part={} spc={} data_start={}",
          if is_fat32 { "FAT32" } else { "FAT16" }, part_start, spc, data_start);

    // ── Root directory ────────────────────────────────────────────────────────
    let (mut cluster, is_fixed) = if is_fat32 {
        (root_cluster, false)
    } else {
        (0u32, true)
    };

    'dir: loop {
        let (lba0, count) = if is_fixed {
            (root_start, root_sectors)
        } else {
            (data_start + (cluster - 2) * spc, spc)
        };

        for s in 0..count {
            let sec = match fat_sector(dev, lba0 + s).await {
                Some(s) => s,
                None    => break 'dir,
            };
            for e in sec.chunks_exact(32) {
                if e[0] == 0x00 { break 'dir; }           // no more entries
                if e[0] == 0xE5 { continue; }             // deleted
                if e[11] & 0x0F == 0x0F { continue; }     // LFN entry
                if e[11] & 0x08 != 0    { continue; }     // volume label
                let size = u32::from_le_bytes(e[28..32].try_into().unwrap());
                let attr = e[11];
                // Build trimmed 8.3 name for logging
                let mut dname: HString<16> = HString::new();
                for &b in &e[0..8] {
                    let _ = dname.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' });
                }
                while dname.as_str().ends_with(' ') { dname.pop(); }
                if e[8..11].iter().any(|&b| b != b' ') {
                    let _ = dname.push('.');
                    for &b in &e[8..11] {
                        let _ = dname.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' });
                    }
                    while dname.as_str().ends_with(' ') { dname.pop(); }
                }
                info!("FAT: {} attr={:x} size={}", dname.as_str(), attr, size);
                // Read and log first sector of regular files
                if attr & 0x10 == 0 && size > 0 {
                    let first_cluster = (e[26] as u32) | ((e[27] as u32) << 8)
                                      | ((e[20] as u32) << 16) | ((e[21] as u32) << 24);
                    let file_lba = data_start + (first_cluster - 2) * spc;
                    if let Some(fdata) = fat_sector(dev, file_lba).await {
                        let n = (size as usize).min(512);
                        match core::str::from_utf8(&fdata[..n]) {
                            Ok(s)  => info!("  -> {}", s),
                            Err(_) => info!("  -> {} bytes (binary)", n),
                        }
                    }
                }
            }
        }

        if is_fixed { break; }

        // Follow cluster chain
        match fat_next_cluster(dev, fat_start, is_fat32, cluster).await {
            Some(next) => cluster = next,
            None       => break,
        }
    }
    info!("FAT: listing done");
}

// ── Credential file loader ────────────────────────────────────────────────────

/// Search the FAT root directory for a file matching `name8` + `ext3` (uppercase,
/// space-padded to 8 and 3 bytes) and read its entire content into `buf`.
/// Returns the number of bytes read on success.
async fn fat_find_and_read_file<'a, 'b, T: Addressable>(
    dev:   &mut StorageDevice<'a, 'b, T>,
    name8: &[u8; 8],
    ext3:  &[u8; 3],
    buf:   &mut [u8; 4096],
) -> Option<usize> {
    // ── MBR ──────────────────────────────────────────────────────────────────
    let mbr = fat_sector(dev, 0).await?;
    if mbr[510] != 0x55 || mbr[511] != 0xAA { return None; }
    let part_start = u32::from_le_bytes(mbr[454..458].try_into().unwrap());

    // ── BPB ──────────────────────────────────────────────────────────────────
    let bpb = fat_sector(dev, part_start).await?;
    let spc          = bpb[13] as u32;
    let reserved     = u16::from_le_bytes(bpb[14..16].try_into().unwrap()) as u32;
    let num_fats     = bpb[16] as u32;
    let root_entries = u16::from_le_bytes(bpb[17..19].try_into().unwrap()) as u32;
    let fat16_size   = u16::from_le_bytes(bpb[22..24].try_into().unwrap()) as u32;
    let fat32_size   = u32::from_le_bytes(bpb[36..40].try_into().unwrap());
    let root_cluster = u32::from_le_bytes(bpb[44..48].try_into().unwrap());
    let fat_size     = if fat16_size != 0 { fat16_size } else { fat32_size };
    let is_fat32     = root_entries == 0;

    let fat_start  = part_start + reserved;
    let root_start = fat_start + num_fats * fat_size;
    let root_sectors = (root_entries * 32 + 511) / 512;
    let data_start = root_start + if is_fat32 { 0 } else { root_sectors };

    // ── Search root directory ─────────────────────────────────────────────────
    let (mut dir_cluster, is_fixed) = if is_fat32 {
        (root_cluster, false)
    } else {
        (0u32, true)
    };

    let (first_cluster, file_size) = 'find: loop {
        let (lba0, count) = if is_fixed {
            (root_start, root_sectors)
        } else {
            (data_start + (dir_cluster - 2) * spc, spc)
        };
        for s in 0..count {
            let sec = fat_sector(dev, lba0 + s).await?;
            for e in sec.chunks_exact(32) {
                if e[0] == 0x00 { return None; }           // end of directory
                if e[0] == 0xE5 { continue; }              // deleted
                if e[11] & 0x0F == 0x0F { continue; }     // LFN entry
                if e[11] & 0x08 != 0    { continue; }     // volume label
                if &e[0..8] == name8 && &e[8..11] == ext3 {
                    let fc = (e[26] as u32) | ((e[27] as u32) << 8)
                           | ((e[20] as u32) << 16) | ((e[21] as u32) << 24);
                    let sz = u32::from_le_bytes(e[28..32].try_into().unwrap()) as usize;
                    break 'find (fc, sz);
                }
            }
        }
        if is_fixed { return None; }
        dir_cluster = fat_next_cluster(dev, fat_start, is_fat32, dir_cluster).await?;
    };

    // ── Read file sectors following the cluster chain ─────────────────────────
    let mut written = 0usize;
    let mut cluster = first_cluster;
    'read: loop {
        let lba0 = data_start + (cluster - 2) * spc;
        for s in 0..spc {
            if written >= file_size || written >= buf.len() { break 'read; }
            let sec = match fat_sector(dev, lba0 + s).await {
                Some(s) => s,
                None    => break 'read,
            };
            let n = (file_size - written).min(512).min(buf.len() - written);
            buf[written..written + n].copy_from_slice(&sec[..n]);
            written += n;
        }
        match fat_next_cluster(dev, fat_start, is_fat32, cluster).await {
            Some(c) => cluster = c,
            None    => break,
        }
    }
    Some(written)
}

fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Parse an IPCRED-format credential file into CRED_DATA.
fn parse_cred_file(n: usize) {
    let raw  = unsafe { &(&(*core::ptr::addr_of!(FILE_BUF)))[..n] };
    let text = match core::str::from_utf8(raw) {
        Ok(s)  => s,
        Err(_) => { info!("CRED: not valid UTF-8"); return; }
    };
    let base = text.as_ptr() as usize;

    let mut lines = text.lines();
    if lines.next().map(|l| l.trim()) != Some("IPCRED") {
        info!("CRED: missing magic line");
        return;
    }

    let store        = unsafe { &mut *core::ptr::addr_of_mut!(CRED_BOUNDS) };
    let mut count    = 0usize;
    let mut current  = EMPTY_BOUNDS;
    let mut in_entry = false;

    for line in lines {
        let line = line.trim();
        if line.is_empty() { continue; }

        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if in_entry { store[count - 1] = current; }
            if count >= MAX_CREDS { break; }
            current = EMPTY_BOUNDS;
            let s = inner.as_ptr() as usize - base;
            current.display = (s as u16, (s + inner.len()) as u16);
            count += 1;
            in_entry = true;
            continue;
        }

        if !in_entry { continue; }

        let set = |field: &mut (u16, u16), val: &str| {
            let v = strip_quotes(val);
            let s = v.as_ptr() as usize - base;
            *field = (s as u16, (s + v.len()) as u16);
        };

        if let Some(val) = line.strip_prefix("label=") {
            set(&mut current.label, val);
        } else if let Some(val) = line.strip_prefix("username=") {
            set(&mut current.username, val);
        } else if let Some(val) = line.strip_prefix("password=") {
            set(&mut current.password, val);
        }
    }

    if in_entry && count > 0 { store[count - 1] = current; }

    CRED_COUNT.store(count as u32, Ordering::Release);
    CREDS_READY.store(true, Ordering::Release);
    info!("CRED: loaded {} credentials", count);
}

async fn load_credentials<'a, 'b, T: Addressable>(
    dev: &mut StorageDevice<'a, 'b, T>)
{
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(FILE_BUF) };
    match fat_find_and_read_file(dev, b"CRED    ", b"TXT", buf).await {
        Some(n) => {
            info!("CRED: read {} bytes from CRED.TXT", n);
            parse_cred_file(n);
        }
        None => info!("CRED: CRED.TXT not found on card"),
    }
}

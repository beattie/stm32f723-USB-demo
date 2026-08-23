//! SD card manager — owns the SDMMC peripheral and arbitrates access between
//! the MSC task (sector-level I/O) and the password manager (file-level I/O).

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::info;
use embassy_futures::select::{select, Either};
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

// ── Card state (read by MscProxy and msc_task) ────────────────────────────────

pub static CARD_PRESENT:  AtomicBool = AtomicBool::new(false);
static CAPACITY_SECTORS:  AtomicU32  = AtomicU32::new(0);

// ── Shared 512-byte sector buffer ────────────────────────────────────────────
// Access is serialised by the request/response protocol (MSC_REQ capacity = 1).

static SECTOR_BUF: Mutex<CriticalSectionRawMutex, [u8; 512]> = Mutex::new([0u8; 512]);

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
    _d1:   Peri<'static, embassy_stm32::peripherals::PC9>,
    _d2:   Peri<'static, embassy_stm32::peripherals::PC10>,
    _d3:   Peri<'static, embassy_stm32::peripherals::PC11>,
    cdet:  Peri<'static, embassy_stm32::peripherals::PE3>,
) {
    let cdet_pin = Input::new(cdet, Pull::None);
    let mut sd_hw = Sdmmc::new_1bit(sdmmc, dma, Irqs, clk, cmd, d0, SdmmcConfig::default());
    let mut cmd_block = CmdBlock::new();

    loop {
        // ── Phase 1: no card ─────────────────────────────────────────────────
        // Drain any incoming MSC requests with failure so msc_task never blocks.
        CARD_PRESENT.store(false, Ordering::Relaxed);
        loop {
            if cdet_pin.is_low() { break; }
            match select(MSC_REQ.receive(), Timer::after_millis(100)).await {
                Either::First(req) => respond_fail(req),
                Either::Second(_)  => {}
            }
        }
        Timer::after_millis(100).await; // debounce

        // ── Phase 2: initialise card ──────────────────────────────────────────
        let mut dev = match StorageDevice::new_sd_card(
                &mut sd_hw, &mut cmd_block, Hertz(12_000_000)).await {
            Ok(dev) => dev,
            Err(e)  => {
                info!("SD: init failed: {:?}", e);
                Timer::after_millis(500).await;
                continue;
            }
        };
        let sectors = (dev.card().size() / 512) as u32;
        CAPACITY_SECTORS.store(sectors, Ordering::Relaxed);
        CARD_PRESENT.store(true, Ordering::Relaxed);
        info!("SD: {} sectors ready", sectors);

        // ── Phase 3: service requests until card removed ──────────────────────
        loop {
            match select(MSC_REQ.receive(), Timer::after_millis(100)).await {
                Either::First(MscReq::Read(lba)) => {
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
                Either::First(MscReq::Write(lba)) => {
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
                Either::Second(_) => {
                    if cdet_pin.is_high() {
                        info!("SD: card removed");
                        break; // → Phase 1
                    }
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

# STM32F723 USB Passthrough Demo

Custom board bring-up and USB password manager demo in C.

## Board

- SoC: STM32F723VET6, Cortex-M7, LQFP100, 0.5mm pitch, 512KB flash, 256KB SRAM
- Power: USB-C input → AMS1117 3.3V LDO
- Debug: SWD via LPC-LINK2 CMSIS-DAP (1fc9:0090) or STLink V2-1 (0483:374b)

## Toolchain

- Compiler: arm-none-eabi-gcc
- Flash: probe-rs
- 8MHz crystal installed on v0.1 (bodged 0603 caps); HSE confirmed 710ppm
- Clock: PLLM=4, PLLN=192, PLLP=2 → SYSCLK=192MHz; PLLQ=8 → 48MHz for USB
- CLK48SEL on F72x only routes PLLQ — no PLLSAI option for USB clock

## Flash Commands

```bash
probe-rs download --chip STM32F723VETx --probe 1fc9:0090 ~/projects/stm32f723-USB-demo/bringup/build/STM32F723_bringup.elf
probe-rs reset --chip STM32F723VETx --probe 1fc9:0090
probe-rs attach --chip STM32F723VETx --probe 1fc9:0090 ~/projects/stm32f723-USB-demo/bringup/build/STM32F723_bringup.elf  # RTT
```

## Project Structure

```
bringup/    bare-metal C bring-up firmware (in progress)
kicad/      schematic and PCB (USB-pasthrough.kicad_sch)
Pictures/   board photos
```

## GPIO Map

| Signal   | Pin  | Net       |
|----------|------|-----------|
| LED1     | N/A  | Power LED (+5V via R9 330Ω) — not GPIO |
| LED2     | PE9  | BLUE LED — TIM1_CH1 (AF1), PWM capable |
| LED3     | PE11 | GREEN LED — TIM1_CH2 (AF1), PWM capable |
| LED4     | PE13 | YELLOW LED — TIM1_CH3 (AF1), PWM capable |
| LED5_R   | PB4  | RGB RED |
| LED5_G   | PB5  | RGB GREEN |
| LED5_B   | PB6  | RGB BLUE |
| SWDIO    | PA13 | Debug |
| SWCLK    | PA14 | Debug |
| USBA+    | PA12 (pin 71) | USB-A host D+ — OTG_FS |
| USBA-    | PA11 (pin 70) | USB-A host D- — OTG_FS |
| USBA_EN  | PB0           | USB-A VBUS enable — TPS2065C active-high EN (v0.2) |
| USBC+    | PB15 (pin 57) | USB-C device D+ — OTG_HS internal FS PHY |
| USBC-    | PB14 (pin 56) | USB-C device D- — OTG_HS internal FS PHY |
| SD1_CLK  | PC12 | SD card clock |
| SD1_CMD  | PD2  | SD card command |
| SD1_D0   | PC8  | SD card data |
| SD1_D1   | PC9  | SD card data |
| SD1_D2   | PC10 | SD card data |
| SD1_D3   | PC11 | SD card data |
| SD1_CDET | PE3  | SD card detect |
| SPI1_SCK | PA5  | Display SCK |
| SPI1_MOSI| PA7  | Display MOSI |
| SPI1_MISO| PA6  | Display MISO |
| LCD_CS   | PA4  | Display CS |
| LCD_DC   | PB1  | Display D/C (v0.2; was PA8) |
| LCD_BL   | PA15 | Display backlight |
| LCD_RST  | PA1    | Display reset (v0.2) |
| VERSION_ID | PD3–PD7 | Board version strapping inputs (v0.2) |
| UART2_TX | PA2    | USART2 TX (AF7) — v0.2 |
| UART2_RX | PA3    | USART2 RX (AF7) — v0.2 |
| SW3      | PB8 (pin 95) | User button — v0.3, dual-diode OR with BOOT0 (pin 94) |

## Board v0.1 Known Issues

- LED current limiter footprints: R_0201_0603Metric where 0603 imperial needed
- VDDA bypass caps were in series (schematic bug) — workaround applied
- VDDPHYHS caps same series bug — apply same fix when installing FB2/C23/C24
- Pin 69 (LCD_RST / PA10) disconnected — not a problem for LCD, but PA10 is OTG_FS_ID; floating ID pin keeps OTG core in B-device/device mode. **v0.1 bodge: wire PA10 to GND. v0.2 fix: add 10kΩ pull-down on PA10.**
- PB13 (pin 52, OTG_HS_VBUS) is NC — VBUS comparator has no input, D+ pull-up never activates, USB-C device invisible to host. **v0.2 fix: connect PB13 to VBUS_DATA net (post-fuse VBUS from J8).**
- No UART on board — use SWO/ITM via J7 for debug output

## Schematic v0.2 Change List — COMPLETE

1. [x] **PA10 pull-down**: add 10kΩ from PA10 (pin 69) to GND — fixes OTG_FS_ID float, enables USB-A host mode without FHMOD hack
2. [x] **PB13 to VBUS_DATA**: connect PB13 (pin 52) to VBUS_DATA net (J8 VBUS post-fuse) — enables OTG_HS VBUS comparator for USB-C device detection
3. [x] **LED resistor footprints**: change from R_0201_0603Metric to R_0603 (imperial) for all LED current limiters
4. [x] **VDDA/VDDPHYHS cap topology**: fix bypass caps from series to parallel (schematic matches the hardware bodge already applied)
5. [x] **UART2**: add PA2 (TX) / PA3 (RX) 3-pin header for USART2 debug (note: USART2 is NOT a ROM bootloader UART — use USART3 on PB10/PB11 for DFU, added in v0.3)
6. [x] **LED2/3/4 pins**: move from PE0/PE1/PE2 to PE9/PE11/PE13 (TIM1 CH1/2/3 AF1) for PWM brightness control
7. [x] **LCD_RST**: PA1 (was disconnected pin 69 / PA10)
8. [x] **Version ID inputs**: move from PE11–PE15 to PD3–PD7 (frees PE9/PE11/PE13 for LEDs)
9. [x] **SD connector**: switch from microSD to full-size SD (SD-1-A footprint); both microSD and full-size SD footprints included on PCB as an experiment — only one to be populated
10. [x] **RGB LED resistor footprints**: 0201 → 0603
11. [x] **TPS2065C USB-A VBUS switch**: EN on PB0 (active-high), replaces polyfuse — soft-start, overcurrent latch-off, GPIO-controlled power
12. [x] **LCD_DC**: moved from PA8 to PB1; PA8 broken out as test point (MCO1/OTG_FS_SOF)
13. [x] **PA9 VBUS divider removed**: fixed host mode with VBUS sensing disabled in firmware

## Bring-Up Status

- [x] Smoke test — SWD connects, VCAP reads 1.2V, VDD 3.285V, VDDA 3.2V
- [x] LED chase firmware written and verified (bringup/main.c) — blue LED confirmed blinking 2026-07-10
- [x] Install FB2 + C23 + C24 (VDDPHYHS filter, parallel cap fix) — done 2026-07-10
- [x] Bodge R19/R22/R23, install LED2/3/4 — all four LEDs verified 2026-07-10
- [x] USB-A host bring-up — AnnePro2 enumerates as LS HID keyboard, URB_DONE confirmed on keypress 2026-07-20
  - FHMOD workaround for damaged PA10 (OTG_FS_ID) confirmed working
  - SET_PROTOCOL STALL handled non-fatally (AnnePro2 quirk)
  - Keypress ASCII decoding in place; RTT output confirmed
  - Commit: aac26ba
- [x] ST7735 1.44" display bring-up — "Hello World" confirmed on v0.1 via J5 jumper wires 2026-07-30
  - v0.1 pinout: CS=PA4, DC=PA8, RST=PA10, BL=PA15, SPI1 at 12MHz
  - PA10 (previously bodged to GND for OTG_FS_ID) repurposed for LCD_RST; FHMOD handles host mode
- [x] USB-A host bring-up on v0.2 — AnnePro2 enumerates as FS HID keyboard, class active 2026-08-12
  - PA8 configured as OTG_FS_SOF (AF10) test point; SOF/D+/D- signals confirmed on TP8/TP14/TP15
  - Plug keyboard after host init (not before) for reliable enumeration
- [x] UART2 debug logging on v0.2 — PA2/PA3 J7 header working 2026-08-13
  - ISR-safe _write: direct USART2 TXE/TDR register writes (no HAL_GetTick dependency)
  - setvbuf(stdout, NULL, _IONBF, 0) required to disable newlib-nano stdout buffering
  - J7 connector is unpolarized — GND/TX/RX order must be verified (was plugged in backwards initially)
  - Commit: 771b445
- [x] USB-C device bring-up — enumerates as HS HID on PC 2026-08-13
  - Root cause of D+=0V: cold solder joint on STM32 pin 57 (PB15/OTG_HS_DP); fix: reflow
  - Config: USB_OTG_HS_EMBEDDED_PHY (OTGPHYC), PCD_SPEED_HIGH (DSPD=00, 480 Mbps)
  - PC sees: idVendor=0483 idProduct=572b, "STM32 Human interface", new high-speed USB device
  - Commit: e2db57c
- [x] USB keyboard passthrough demo — USB-A host → STM32 → USB-C device, boot keyboard HID, confirmed working 2026-08-13 (commit bf10687)
- [x] Rust/Embassy firmware (interposer/) — active development, see below
- [x] MicroSD bring-up on v0.2 — 1-bit mode confirmed (PNY 64GB, 62226MB); 4-bit mode fails with STBITERR (D1/D2/D3 issue, root cause unknown); 1-bit in use
- [x] ST7735 display in Rust/Embassy — dual-font text, DisplayCmd channel, display_offset(2,1) fix 2026-08-19
- [x] USB MSC composite device — HID keyboard + mass storage, enumerates on Linux, SD card exposed via SCSI/BOT 2026-08-20
- [x] MSC READ(10) with real SD data — Linux mounts SD card as sdb, filesystem visible 2026-08-20 (commit a480921)
- [x] MSC WRITE(10) — confirmed working, echo to FAT partition verified via USB reader 2026-08-20 (commit 8447d64)
- [x] SD card removal/insertion/change detection — clean unmount on removal, UnitAttention on reinsertion, card swap confirmed working 2026-08-21
  - BOT Mass Storage Reset (0xFF) and Get Max LUN (0xFE) handled via embassy_usb::Handler — fixes USB reset loop on removal
  - run_no_card() services bulk endpoint while card absent; INQUIRY answered with CSW_OK so SCSI device object is created immediately
  - Known issue: starting with no card inserted → Linux does not automount on first card insertion (udisks2 treats hot media insert differently from new device attach); start with card inserted for automount
- [x] SD shared access — sd_mgr task owns SDMMC peripheral, arbitrates MSC and PM via MSC_REQ/MSC_RESP channel 2026-09-09
- [x] WP write-protect enforcement — WRITE_10 rejected with WRITE_PROTECTED sense when armed; WP state synced at top of every run() loop 2026-09-09
- [x] WP state transitions via USB soft-disconnect — Pause triggers DCTL.SDIS disconnect (1.5s) via disconnect_task; host unmounts cleanly and remounts RO or RW; keyboard passthrough unaffected 2026-09-09 (commit bbc5895)
- [x] ARM_SIGNAL credential lifecycle — credentials loaded on arm, wiped on disarm or card removal; CARD_REMOVED signal for instant removal detection 2026-09-09
- [x] SCSI hardening — zero-length CDB and short CDB panics fixed; data drain before CSW_FAIL on write-protected and UnitAttention paths 2026-09-09
- [x] SW3 user button (PB8) — ExtiInput task toggles WP; v0.2 bodge: jumper pins 94–95 on STM32 for testing with Boot0 button 2026-12-27 (commit b6b0022)
- [x] Password manager state machine — basic flow working on Linux and Windows 2026-12-27
  - Password-only credentials (no label/username) go directly to PmTypePass (commit aaa0a5a)
  - 10ms inter-character delay prevents dropped chars on slow hosts (commit 83f7664)
  - Shift+Pause toggles SCSI serial logging; SCSI log uses dot-compression for repeated opcodes (commits 5ffcb19, 20404bf)
  - Windows MSC: dirty bit causes mount failure after Linux use; fix with fsck.fat; long-term: clear in firmware at arm time
  - [ ] quick=N credential slots not yet implemented
  - [ ] Credential encryption not yet implemented (see DESIGN.md WIP section)

## v0.2 Status

- [x] Schematic complete — all 13 changes applied, ERC/DRC clean — 2026-07-21
- [x] PCB routed — 2026-07-21
- [x] Fab / assemble
- [x] USB-A host bring-up — AnnePro2 FS HID keyboard enumerated and active 2026-08-12
- [x] UART2 debug logging — PA2/PA3 J7 header confirmed working 2026-08-13
- [x] USB-C device bring-up — HS HID (480 Mbps) enumerating on PC 2026-08-13 (commit e2db57c)
- [x] MicroSD bring-up — 1-bit mode confirmed 2026-08-17; 4-bit STBITERR pending investigation
- [x] ST7735 display — dual-font, DisplayCmd channel, working 2026-08-19
- [x] USB MSC composite device — HID + MSC enumerating on Linux 2026-08-20 (commit 20502af)
- [x] MSC READ(10) — SD card mounts as sdb on Linux, filesystem readable 2026-08-20 (commit a480921)
- [x] MSC WRITE(10) — confirmed working 2026-08-20 (commit 8447d64)
- [x] SD card removal/insertion/change detection — 2026-08-21; card swap confirmed working
  - Known issue: no automount when starting with no card inserted (udisks2 limitation)
- [x] SD shared access — sd_mgr task, MSC_REQ/MSC_RESP channel 2026-09-09
- [x] WP enforcement + soft-disconnect — armed/disarmed via Pause, clean host remount 2026-09-09 (commit bbc5895)
- [x] SW3 user button — PB8 ExtiInput task, WP toggle, v0.2 bodge pins 94–95 2026-12-27
- [x] Password manager state machine — basic flow working on Linux and Windows 2026-12-27
- [x] Windows MSC compatibility — both FAT32 partitions mount; dirty bit fix via fsck.fat 2026-12-27

## Schematic v0.3 Change List

- [ ] **R20 (green LED, PE11)**: change to 2.2kΩ — confirmed well-matched in brightness to yellow LED (R22=100Ω). Green eye sensitivity requires much higher R than other colors.
- [ ] **USART3 header**: replace PA2/PA3 USART2 debug header with PB10/PB11 USART3 header — one connector serves both debug and ROM bootloader DFU.
- [ ] **J7 silkscreen**: add TX/RX/GND pin labels — connector is unpolarized and easy to plug in backwards.
- [ ] **LED PWM**: PE9/PE11/PE13 are TIM1 CH1/2/3 (AF1) — PWM brightness control possible if global dimming is wanted.
- [ ] **User button (SW3)**: add a momentary pushbutton with dual-diode OR isolation to both BOOT0 and a free GPIO (PB8, pin 95). Circuit: SW3 drives a junction node; D_BOOT0 (anode→junction, cathode→BOOT0) and D_GPIO (anode→junction, cathode→GPIO) route the button press to each signal independently. Pull-downs on both BOOT0 and GPIO. Pressing SW3 drives both BOOT0 and GPIO high; the diodes prevent either signal from back-driving the other, so GPIO output state cannot affect BOOT0. Assembly-time selection: populate both diodes for normal use (button = BOOT0 trigger + firmware-readable user button); omit D_BOOT0 to make it a GPIO-only button with no DFU trigger risk; omit D_GPIO for BOOT0-only. Note: this circuit does NOT allow software to assert BOOT0 via GPIO — the diodes are oriented to prevent that. A direct GPIO→BOOT0 connection (no diode, or reversed diode) would be needed for software-driven BOOT0 selection, at the cost of losing isolation.

  ```
                     VDD (3.3V)
                       │
                    [Button]
                       │
              ┌────────┴────────┐
              ▼ (D1)            ▼ (D2)
            ──┴──             ──┴──
              │                 │
              ├────► BOOT0      ├────► GPIO_IN
              │                 │
            [10kΩ]            [10kΩ]
              │                 │
             GND               GND
  ```

  Pressing the button pulls both BOOT0 and GPIO_IN high through Schottky diodes (BAT54C packages both diodes in a single SOT-23 footprint). When released, the 10 kΩ pull-downs hold both lines cleanly at GND.

  **Firmware tip**: Keep GPIO_IN configured as a high-impedance input (no pull), and ignore the button state for the first few milliseconds after boot so holding it to enter the bootloader does not trigger an unintended UI action.

- [ ] **Display header (dual-row, adaptable)**: replace single-row display header with two parallel rows of 0.1" through-hole pins. Inner row connects to STM32 SPI1 signals (VCC, GND, SCK, MOSI, CS, DC, RST, BL); outer row is the display-side connector. Default traces connect inner↔outer straight-through. Any pin can be remapped by cutting the trace between the rows and bridging to the correct inner pin with a wire — accommodates different display module pinouts without board respins. Larger header (8-pin × 2 rows) also provides stronger mechanical support for a display module plugged in directly. Target: Adafruit ST7789 or ST7735 SPI module with right-angle header soldered to the display PCB, plugging vertically into the board so the screen faces the user. ST7789 preferred — same SPI interface as ST7735, supports larger/higher-res panels if display is upgraded later. No I2C option pursued: no free hardware I2C pin pair available (I2C1 SCL options PB6/PB8 conflict with RGB LED and SW3; I2C2 PB10/PB11 reserved for USART3 DFU header; I2C3 SDA PC9 conflicts with SD).

## Security Model

### Threat model
The device sits between an untrusted PC (USB-C) and a trusted keyboard (USB-A). The PC is treated as a potentially hostile host. The SD card holds credentials in plaintext (CRED.TXT); encryption is planned but not yet implemented.

**Physical security is nearly as critical as key security.** An attacker with physical access to the interposer or SD card can read or overwrite CRED.TXT without any involvement from the firmware — the SD card is a standard card and any SD reader can mount it. The write-protect mechanism is a USB-layer control only; the SD hardware write-protect pin is not used. Keep the device and card physically secure at all times.

### What is protected
- **Writes to the SD card via USB**: WRITE_10 is rejected with WRITE_PROTECTED sense when armed (WP=true). The PC cannot modify CRED.TXT over USB while the device is armed.
- **Credential data in MCU RAM**: credentials are wiped immediately on disarm or card removal; they never leave the MCU via any interface other than HID keystrokes.
- **WP transitions**: Pause triggers a USB soft-disconnect (1.5s); the PC is off the bus during the state change, eliminating the race between WP change and write acceptance.

### What is NOT protected (by design or current limitation)
- **READ access to CRED.TXT**: the SD card is always readable via MSC regardless of WP state. The credential file is visible to the PC at all times. This is a fundamental architectural constraint — the same SD interface serves both MSC and the credential reader. Encryption of CRED.TXT is the planned mitigation.
- **Physical access to the SD card**: anyone who can remove the SD card can mount it on any standard reader and read or overwrite CRED.TXT freely, bypassing all firmware controls. The interposer and SD card must be treated as physical secrets on par with the credentials themselves.

### MSC attack surface
Because the credential file is always readable, key security depends on preventing the PC from **replacing** credentials (write-protect) and on firmware correctness. Known MSC attack vectors to keep in mind:

- **Credential substitution via MSC write when disarmed**: the only window where the PC can write to the SD card is when WP=false. A compromised PC could overwrite CRED.TXT with attacker-controlled credentials that would be typed on next arm. Mitigation: only disarm in a trusted environment; the disarm window should be brief.
- **BOT stream desynchronization**: if the data-drain logic before a CSW_FAIL is wrong, the host can shift the BOT framing and inject a crafted CBW in place of sector data. All write-reject and UnitAttention paths explicitly drain the data-out payload before sending CSW.
- **Malformed SCSI commands**: zero-length or short CDB could previously panic the firmware (HardFault → reset, losing armed state). Fixed — zero-length CDB returns CSW_FAIL; READ_10/WRITE_10 validate cb.len() >= 9 before indexing.
- **Unknown SCSI opcodes**: fall through to CSW_FAIL with no SD access. No write path is reachable via unrecognised commands.
- **Physical SD card removal and external modification**: an attacker with physical access can remove the card, mount it on any reader, overwrite CRED.TXT with arbitrary content, and reinsert it — firmware write-protect provides no protection against this. Physical security of the device is required.
- **SWD debug port**: full firmware access via the LPC-LINK2 header. Disable or protect in a production device.

### Security invariant
At all times: if WP=true (armed), no WRITE_10 via USB completes successfully, and credentials in RAM are current with the card. If WP=false (disarmed), credentials in RAM are zeroed. Physical access to the SD card or SWD header defeats all firmware-level protections.

## DFU Notes

The STM32F723 ROM bootloader supports UART and USB DFU (per AN2606 Table 44 — STM32F72xxx/73xxx):

**UART DFU (preferred):**
- USART1 (PA9/PA10): conflicts — PA9=OTG_FS VBUS, PA10=OTG_FS_ID. Do not use.
- USART3 (PB10/PB11): free on v0.2, **correct path**. PB10/PB11 not broken out on v0.2.
- USART3 alt pins (PC10/PC11): conflict with SD card. Do not use.
- USART2 is NOT supported by the STM32F723 ROM bootloader.
- Host tool: `stm32flash` (not dfu-util). Bootloader auto-detects baud via 0x7F sync byte.
- v0.2 PA2/PA3 header (USART2) is debug UART only — not a bootloader UART.
- **v0.3 plan**: replace PA2/PA3 USART2 debug header with PB10/PB11 USART3 header — one connector serves both debug and ROM bootloader DFU.

**USB DFU:**
- OTG_FS (PA11/PA12) ROM bootloader DFU: wired to USB-A host connector — requires PC connected there.
- OTG_HS (USB-C) DFU: requires custom firmware implementation — ROM bootloader does not use OTG_HS.

For now, SWD via LPC-LINK2 is the primary flashing method.

## PCB Layout Notes (v0.2)

- Avoid placing microSD connector keep-out area beneath power vias
- v0.2: remove PA9 VBUS sensing voltage divider — fixed host mode (FHMOD=1) with VBUS sensing disabled in firmware
- Activate_SOF (PA8, OTG_FS): outputs 1ms USB Start-Of-Frame pulse on PA8 — not needed for normal operation but useful for bring-up/testing to confirm host is active and frame timing is correct; probe on scope to verify USB host enumeration is running
- SD-1-A footprint is correct; previous confusion was a schematic wiring error (D1 connected to both D0 and D1) — now fixed

## Free Pins Summary (v0.2)

Ports F/G not bonded out in LQFP100 — only ports A–E available.

| Port | Free Pins | Notable AFs |
|------|-----------|-------------|
| PA | PA0 | TIM2_CH1, TIM5_CH1 |
| PB | PB2, PB7, PB9–PB12 | PB7: USART1_RX (AF7); PB9: TIM4_CH4 + I2C1; PB10/11: TIM2_CH3/4 + I2C2 |
| PC | PC0–PC7, PC13–PC15 | PC0–5: ADC1_IN10–15; PC6/7: TIM3_CH1/2 + USART6; PC14/15: OSC32 |
| PD | PD0, PD1, PD11–PD15 | PD0/1: CAN1; PD11–15: TIM4_CH1–4 (AF2) |
| PE | PE0–PE2, PE4–PE8, PE10, PE12, PE14, PE15 | PE5/6: TIM9_CH1/2; PE14: TIM1_CH4; PE8/10/12: TIM1 complementary; PE0/1: UART8; PE7/8: UART7 |

## Reference Project

Password manager logic implemented in Rust/Embassy at ~/projects/stm32f746-disc.
See src/usb_fs_host.rs, src/pm.rs, src/usb_hs.rs for the state machine to port.

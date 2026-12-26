# Interposer Secure Storage Device — Design Draft

## Overview

A USB interposer device that sits between a keyboard and a host computer. It presents as a composite USB device: a HID keyboard (passthrough) and a mass storage device (SD card). The device provides two security services:

1. **Password manager** — stores credentials encrypted on SD; types them via HID on user request
2. **Secure file store** — stores encrypted files on SD; decrypts and transfers content to host via HID typing or a temporary plaintext staging file

The host requires no special software. All security operations are performed on the device using the passthrough keyboard for input and the ST7735 display for UI.

---

## Threat Model

**Protected against:**
- Theft of SD card alone — all sensitive content is encrypted
- Theft of device alone — requires user passphrase to derive key
- Brute force of passphrase — KDF is intentionally slow; device secret adds a second factor

**Not protected against:**
- Physical possession of device AND knowledge of passphrase
- Host keyloggers (HID typing path exposes plaintext to a compromised host)
- Destruction or corruption of SD card contents

**Out of scope:**
- Protection against a sophisticated attacker with lab equipment and the physical device
- Forward secrecy
- Multi-user access

---

## Hardware

- **SoC**: STM32F723VET6, Cortex-M7, 216MHz
- **Storage**: Full-size SD card via SDMMC1 (1-bit mode, 4-bit pending)
- **Display**: ST7735 1.44" 128×128 SPI
- **USB device**: OTG_HS (USB-C), composite HID keyboard + MSC
- **USB host**: OTG_FS (USB-A), HID keyboard input
- **TRNG**: STM32 hardware RNG — used for salt/nonce/key generation
- **Unique ID**: STM32 96-bit factory UID at 0x1FF0F420 — part of device secret

---

## Key Derivation

```
device_secret = flash_secret || uid_96bit
encryption_key = Argon2id(
    passphrase  = user_passphrase,
    salt        = device_secret,
    m = 65536,          // 64MB memory — adjust for RAM constraints
    t = 3,              // iterations
    p = 1               // parallelism
)
```

**flash_secret**: 32 bytes of TRNG-generated random data, written to a dedicated flash sector during first-boot provisioning. Never exposed over any interface. Protected by STM32 RDP Level 1 when device is sealed.

**uid_96bit**: Factory-programmed, read-only. Ensures encryption_key is device-specific even if flash_secret is somehow compromised.

**Note**: STM32F723 has 256KB RAM. Argon2id memory parameter must fit — 64MB does not. Realistic target is 128–256KB. This weakens brute-force resistance; compensate with a stronger passphrase.

---

## Flash Layout

```
Sector 0–N-1   Firmware
Sector N        Device secret (32 bytes TRNG, written once at provisioning)
                [ remainder of sector unused ]
```

Sector N chosen to avoid firmware overlap. At RDP Level 1, entire flash is unreadable externally. At RDP Level 2, device is permanently sealed.

---

## SD Card Layout

Ordinary FAT32 filesystem, mountable on any host. Sensitive files use the `.sec` extension — opaque encrypted blobs to any host without the key.

```
/
├── password.sec       — encrypted password database
├── README.txt         — plaintext, explains the device to a curious host user
└── files/
    └── *.sec          — user encrypted files
```

The host can freely copy, move, or delete `.sec` files. The device manages their contents.

---

## Encrypted Object Format

```
Offset  Size  Field
0       4     Magic: "ISEC"
4       1     Version: 0x01
5       1     Type: 0x01=password_db, 0x02=text_file, 0x03=binary_file
6       2     Reserved
8       12    Nonce (TRNG-generated per encryption)
20      4     Plaintext length
24      N     ChaCha20-Poly1305 ciphertext + 16-byte tag
```

**Cipher**: ChaCha20-Poly1305 (AEAD) — software implementation via RustCrypto, no hardware CRYP needed. Provides confidentiality + integrity; a tampered file will fail authentication.

---

## Password Database Format (plaintext, before encryption)

INI-style, section-per-entry. Human-readable and editable with any text editor.

```ini
IPCRED
[https://github.com/]
label=github.com
username=beattie
password=Kx7!mP2#qL
comments=work account

[https://gmail.com/]
label="gmail.com"
username=beattie@gmail.com
password=correct-horse-battery
```

**Rules:**
- First line is the magic header `IPCRED`
- Each entry begins with a `[display]` line — the text shown on the device display while navigating; typically the site URL
- Fields are `key=value` — no spaces around `=`
- `label=` is the text typed to the host username field while navigating; quoted values have quotes stripped
- Blank lines between entries are ignored
- `comments=` is optional — terminated by the next field or section header

**Known fields:** `label`, `username`, `password`, `comments`, `quick`

**`quick=N` (0–9):** marks a credential as a quick-access slot. Quick entries are placed at the top of CRED.TXT by convention (not enforced). Two traversal modes over the same array:
- **ScrollLock + digit N:** linear scan from top, selects entry with `quick=N`. Entries at the top = fast find.
- **Up/Down navigation:** linear scan skipping any entry with a `quick=` field.

Quick-access example:
```ini
IPCRED

[Windows AWS]
quick=0
password=mywindowspassword

[github.com]
quick=1
label=github.com
username=beattie
password=s3cr3t

[some normal site]
label=example.com
username=foo
password=bar
```

### Credential Patterns

**Normal — web login form:**
```ini
[https://github.com/]
label=github.com
username=beattie
password=Kx7!mP2#qL
```
Scroll Lock → navigate (label appears in username field) → Enter/Tab (erases label, types username) → Enter/Tab (types password).

**Command credential — shell command + password:**
```ini
[slogin eris]
label=slogin sshtest@eris
username=slogin -o PreferredAuthentications=password sshtest@eris
password=secret
```
Scroll Lock → navigate (label visible in shell) → Enter (erases label, types and submits command) → Enter (types password). Used for `su`, `sudo`, `slogin` and similar.

**Password-only — inject password at an existing prompt:**
```ini
[send password]
username=
password=secret
```
No label, empty username — device types nothing on activation. Enter sends Enter to host (submits a manually-typed command or is ignored at a password prompt) → Enter types password. A general-purpose building block.

**Password-only with silent prompt (`read -s`):**
```ini
[xmr wallet]
password=chartbodyarmyalone
```
Used for programs that prompt for a password with echo suppressed (e.g. `read -s -p "Password: "`, `su`, `sudo`). The current Enter/Tab advance from PM_TYPE_USER sends a key to the host before the password — this is fatal for `read -s` because the host consumes it as the (empty) password input before the actual password arrives.

**Known issue:** the PM_TYPE_USER → PM_TYPE_PASS transition always emits Enter or Tab to the host. For `read -s` prompts this is wrong — the host consumes the inter-field key as the (empty) password input before the actual password arrives.

**Proposed fix:** when `username=` is empty, suppress the inter-field key entirely. No Right arrow hack or state machine restructuring needed — just make `send_key: None` in PmTypeUser advance when username is empty.

```rust
send_key: if get_cred(cursor).map_or(true, |e| e.username.is_empty()) {
    None
} else {
    Some(send_key)
},
```

This also covers Windows lock screen and similar single-field password prompts. A credential with no label and no username:
```ini
[Windows AWS]
password=mywindowspassword
```
Gives: Scroll Lock → navigate → Enter (nothing typed, no key sent) → Enter (types password + Enter).

**Open question:** verify that `read -s` correctly processes BS (backspace) keystrokes to erase unseen typed characters when navigating Up/Down between credentials. If `read -s` ignores BS, Up/Down navigation is not safe in this mode and a different erase strategy is needed.

After encryption stored as `password.sec`.

---

## Device Modes / State Machine

```
PASSTHROUGH
  │  Scroll Lock (credentials loaded)
  ▼
PM_SELECT(cursor)          — label typed to host username field; Up/Down navigates
  │  Enter / Tab           — erase label, type username → PM_TYPE_USER
  │  Scroll Lock           — erase label → PASSTHROUGH
  ▼
PM_TYPE_USER(cursor)       — username live in host username field
  │  Enter / Tab           — send Tab/Enter to host (move to password field) → PM_TYPE_PASS
  │  Up / Down             — erase username, navigate → PM_SELECT or PM_TYPE_USER
  │  Scroll Lock           — erase username → PASSTHROUGH
  ▼
PM_TYPE_PASS(cursor)       — host is at password field; waiting for user confirmation
  │  Enter / Tab           — type password, send Enter/Tab → PASSTHROUGH
  │  Scroll Lock           — cancel without erasing (avoids revealing password length)
  ▼
PASSTHROUGH
```

**Trigger**: Scroll Lock switches from Passthrough to PM_SELECT (or PM_TYPE_USER if the first credential has no label). No effect if no credentials are loaded.

**Navigation**: Up/Down arrows move between credentials while in PM_SELECT or PM_TYPE_USER. The current field content is erased before navigating.

**send_key**: the device forwards whichever key the user pressed — Tab or Enter — at each advance step, so the host receives the key that matches its expected input (Tab to move between form fields, Enter to submit).

**Cancel**: Scroll Lock at any PM state returns to Passthrough. In PM_TYPE_PASS, the host field is not erased to avoid revealing password length by the number of backspaces sent.

**Lock**: not yet implemented — device re-locks after idle timeout; derived key zeroed from RAM.

---

## Transfer Mechanisms

**Password typing (PM path):**
1. Device decrypts `password.sec` in RAM
2. User selects entry on display
3. On Enter: device types username via HID
4. On next Enter: device types password via HID
5. Plaintext held in RAM only; zeroed after use

**Secure file transfer:**
1. User selects `.sec` file on display
2. Device decrypts to RAM (size limited by available RAM — ~200KB usable)

**Secure export via public-key handoff:**

Motivation: making a `.sec` file available as plaintext on the SD (even temporarily) creates a window where it can be copied. For high-value secrets — Monero seed phrases, recovery codes — plaintext should never appear on the SD at all. Instead the device acts as a decryption oracle that re-encrypts the plaintext bound to a specific recipient.

Protocol:
1. Host generates or reuses a keypair — private key never leaves the host
2. Host writes its public key to a well-known file on the SD (e.g. `HOST.pub`) while device is disarmed (WP=false, MSC writable)
3. User enters unlock passphrase on keyboard → device arms, decrypts vault into RAM
4. User selects a credential or file for export via device UI
5. Device re-encrypts the plaintext with the host public key → writes `EXPORT.enc` to SD
6. Host reads `EXPORT.enc` via MSC and decrypts with its private key
7. Device wipes `EXPORT.enc` on timeout, explicit confirm, or card removal

Security properties:
- Plaintext never appears on the SD — `EXPORT.enc` is useless without the host's private key
- Anyone who copies `EXPORT.enc` from the SD gets an encrypted blob bound to one host
- If the host is compromised, the attacker still needs the private key to decrypt
- The device never needs to trust the host — it only needs the public key

Suitable for:
- Monero seed phrases (never type to host via HID — use this instead)
- Wallet recovery data
- TOTP seeds
- Any secret where HID typing is unacceptable

**Key format:** Ed25519 or X25519 public key in a simple binary or PEM file. X25519 is the natural fit — ChaCha20-Poly1305 with an ECDH-derived key (X25519 + HKDF) is a standard construction (used by age, libsodium). RustCrypto has `x25519-dalek` and `hkdf`.

**Credential schema addition:** a `secret=` field that is stored encrypted but never sent via HID — only available via secure export or displayed on LCD. Distinct from `password=` which is intended for HID typing.
3. Device creates `PLAIN.TXT` on FAT, writes plaintext
4. Host reads file normally (no special software)
5. After timeout (e.g. 60s) or explicit lock: device overwrites `PLAIN.TXT` with zeros, deletes it
6. Display shows countdown

**Encrypt a host-written file:**
1. Host writes plaintext file to FAT (e.g. `newfile.txt`)
2. User selects it on device display, confirms
3. Device reads plaintext, encrypts, writes `newfile.sec`, deletes `newfile.txt`

---

## Password Entry & Generation

### Manual entry

New credentials entered on-device using the passthrough keyboard:

1. User triggers "new entry" mode from PM_SELECT
2. Display shows `Site:` — user types site/username, presses Enter
3. Display shows `Password:` — user types password, OR presses a key to generate
4. Device appends entry to `password.sec` (decrypt → append → re-encrypt)

### Random generation

- **Source**: STM32 hardware TRNG — already present, used for nonces
- **Character set**: `a-z A-Z 0-9 !@#$%^&*-_+=` (no ambiguous chars like `0O1lI`)
- **Default length**: 20 characters; configurable 12–32
- **UX**: generated password shown on display before committing — user can confirm or regenerate
- **On confirm**: entry stored in `password.sec` AND typed to host via HID so the site receives it immediately

Word-based (diceware) passwords not implemented: wordlist (~80KB) would need to live on SD card, adds complexity, and many sites reject passphrases.

### Implementation dependency

Both manual entry and random generation require a **text input loop**: reading keystrokes from the passthrough keyboard (already captured in `kbd_task`) and echoing masked input on the display. This is the foundation all password manager UI builds on.

---

## Write Protect Workflow

The SD card is kept read-only at the SCSI layer by default. The interposer enforces this: WRITE_10 commands are rejected with WRITE_PROTECTED sense while `write_protect = true`. The host sees the volume as read-only and mounts it accordingly.

### Toggling Write Protect

The **Pause** key is the physical presence confirmation for WP state changes. It is intercepted by the interposer (never forwarded to the host) and toggles the WP state:

- `WP_STATE: AtomicBool` — current WP state, read by msc_task
- `WP_CHANGED: AtomicBool` — set by kbd_task, cleared by msc_task after next CSW
- On WP change: msc_task sets `SenseState::UnitAttention` (ASC 0x28, medium changed)
- Linux receives UnitAttention, calls `sd_revalidate_disk()`, re-reads MODE_SENSE_6, updates `/sys/block/sdb/ro`

The filesystem remains mounted with its original mount options until the user unmounts and remounts. UnitAttention with ASC 0x28 is required (not ASC 0x2A "parameters changed") — only 0x28 triggers `sd_revalidate_disk()` in the Linux kernel.

### Mount State Inference

The interposer can infer host mount state from SCSI traffic:

| Signal | Inference |
|--------|-----------|
| PREVENT_ALLOW (0x1E) byte4=1 | Host has mounted the volume |
| PREVENT_ALLOW (0x1E) byte4=0 | Host is unmounting |
| WRITE_10 received | Host has mounted RW and is writing |
| WP bit in MODE_SENSE_6 | What the host was told at mount time |

**Auto-relock option (not yet implemented):** set a `writes_seen` flag on first WRITE_10 while WP=false; auto-set WP=true and signal UnitAttention on the next PREVENT_ALLOW=0 if `writes_seen`. This means the user never has to manually press Pause to re-lock — eject from the file manager after writing is sufficient.

### PM Mode Security Invariant

The password manager is only accessible when WP=true (SD read-only). If WP is toggled off while in a PM state, the device returns immediately to Passthrough. Scroll Lock (PM entry) is ignored while WP=false. This ensures credentials cannot be typed to the host while the SD is writable — an attacker with write access to the SD could not silently replace credentials.

---

## Credential Management Tool

A host-side command-line (or GUI) tool manages the credential file. The interposer firmware only reads credentials at runtime; all creation, editing, and encryption happens on the host via this tool.

### Workflow

```
sd-credentials [add|edit|remove|list|import|export]

  1. Prompt: "Press Pause to unlock SD, then Enter"   ← physical presence confirmation
  2. udisksctl mount -b /dev/sdb1                      (mounts RW; /sys/block/sdb/ro=0)
  3. Decrypt CRED.TXT / password.sec → plaintext
  4. Apply operation (add/edit/remove entry, open $EDITOR, etc.)
  5. Re-encrypt → write back to SD
  6. udisksctl unmount -b /dev/sdb1
  7. Prompt: "Press Pause to re-lock SD, then Enter"   ← physical presence confirmation
```

Both Pause presses are explicit physical gestures confirming the user is present at the device. The tool owns the mount/unmount lifecycle; the interposer owns the WP enforcement.

### Tool Responsibilities

- Parse and validate the IPCRED format
- Encrypt/decrypt with ChaCha20-Poly1305 using the derived key
- Add, remove, and edit credential entries
- Generate random passwords (character set: `a-z A-Z 0-9 !@#$%^&*-_+=`, default 20 chars)
- Orchestrate unmount → WP toggle prompt → remount → edit → unmount → WP toggle prompt
- Optionally: wrap an external editor (e.g. `$EDITOR`) for manual entry editing on the plaintext

### Phased Implementation

**Phase 1 (plaintext, no crypto):** CRED.TXT is a plaintext IPCRED file on the SD. The tool just handles mount/unmount prompts and file editing. The interposer reads it directly. This is the current state.

**Phase 2 (encrypted):** Tool decrypts `password.sec` to a tmpfs file, opens editor, re-encrypts on save, wipes tmpfs. Interposer reads and decrypts at runtime using the derived key (requires passphrase entry on device and Argon2id KDF — see Key Derivation).

The transition from Phase 1 to Phase 2 requires no changes to the PM state machine or display logic; only the credential loading path in `sd_mgr.rs` changes.

---

## Future Features

### URL-Based Credential Lookup

The interposer has no direct inbound channel from the host — HID is output-only and the LED state (Num Lock, Caps Lock, Scroll Lock) provides only 3 bits. The MSC volume is the practical reverse channel.

**Proposed flow:**
1. Host-side browser extension (or script) writes current URL to a well-known file on the SD — e.g. `LOOKUP.TXT`
2. User presses Pause to arm the device
3. During credential load, interposer reads `LOOKUP.TXT` and pre-selects the best-matching credential
4. User confirms with Scroll Lock → Enter → Enter as normal

**WP timing works naturally:** the SD is writable while disarmed, so the URL can be written freely. On arm (Pause), WP goes true and the pre-selected credential is ready. No new firmware state, no new hardware.

**Host-side implementation:** a small browser extension that writes the active tab URL to the SD on a keyboard shortcut, or a script triggered from a password manager workflow.

**Note:** `LOOKUP.TXT` is visible to the host and reflects browsing activity — treat it as non-sensitive metadata, or wipe it on arm.

---

### FIDO2 / WebAuthn

A FIDO2 token eliminates the need to type passwords entirely for supported sites. The site sends a challenge, the device signs it with a per-site private key, the site verifies. The secret never leaves the device — immune to host keyloggers and phishing, stronger than HID typing for authentication.

**What's needed:**
- CTAP2 protocol over USB HID (usage page 0xF1D0) — a separate HID interface alongside the keyboard HID; embassy-usb supports multiple HID interfaces
- Per-site EC key pairs (P-256 or Ed25519), generated on device, stored encrypted on SD
- User presence confirmation — button press or PIN; display can show which site is requesting
- Resident keys (discoverable credentials) for passwordless login
- Spec: FIDO Alliance CTAP2 (open); reference implementation: SoloKeys (open source)

**Fit with this hardware:**
- Display is a genuine advantage over most FIDO2 tokens — can show the relying party ID before confirming
- RustCrypto has P-256 (`p256`) and Ed25519 (`ed25519-dalek`)
- Flash estimate: ~80KB additional

**Priority:** High — clean security model, open spec, good open source reference, doesn't require host software once registered.

---

### Monero Support

Monero's view key / spend key separation is well-suited to a hardware wallet: share the view key with a watch-only wallet to monitor incoming transactions, keep the spend key on the device.

**Realistic subset (feasible on this hardware):**
- Seed storage (Monero 25-word or BIP39 format) — encrypted on SD, same key derivation as secure storage
- View key export — derive and display/type the view key for import into Feather Wallet or Monero CLI
- Ed25519-Monero signing for simple transactions
- Host interface: Trezor protocol (Feather Wallet already supports it) or custom

**What's probably out of reach:**
- Full RingCT / Bulletproofs proving — computationally and memory intensive; Bulletproofs require significant RAM for the proof construction
- Full privacy-preserving transaction signing on-device

**What's needed:**
- Ed25519-Monero curve arithmetic (a variant of standard Ed25519) — RustCrypto `curve25519-dalek` is a starting point
- Monero key derivation (Keccak-256, not SHA-3) — RustCrypto `tiny-keccak`
- Companion software on host required (Feather Wallet or Monero CLI with hardware wallet support)
- Reference: Trezor Monero implementation (open source)

**Flash estimate:** ~100KB for Ed25519-Monero + key derivation + Trezor protocol subset.

**Priority:** Medium — personally useful (eris Monero node), simpler subset is feasible, full RingCT is not.

---

### Code Space Reality Check (STM32F723: 512KB flash, 256KB RAM)

| Component | Flash estimate |
|-----------|---------------|
| Current firmware (USB host+device, MSC, display, SD) | ~150KB |
| Secure storage (ChaCha20-Poly1305, Argon2id, FAT) | ~100KB |
| FIDO2 (CTAP2, P-256/Ed25519, key storage) | ~80KB |
| Monero subset (Ed25519-Monero, seed, view key) | ~100KB |
| **All four** | **~430KB** — tight but possibly feasible |

RAM is the harder constraint. Argon2id memory parameter and crypto buffers compete with USB stack and task stacks. Measure actual usage after core secure storage is implemented before committing to FIDO2 + Monero simultaneously.

---

---

## WIP: Public-Key Credential Encryption (Alternative Design)

> **Status: Work in progress — not committed.** This is an alternative to the Argon2id + device secret scheme above. The two approaches are mutually exclusive; this section captures the idea for future evaluation.

### Motivation

The Argon2id scheme requires a passphrase entry mechanism on the device (keyboard input, masked display). The public-key scheme eliminates that requirement: all encryption/decryption is automatic, bound to the device hardware, with no user secret needed at runtime.

Additionally, the public-key scheme allows offline encryption of new credentials without the device — only the public key (stored on the SD) is needed to add a new encrypted entry.

### Key Scheme (X25519)

At **SD initialization** (first time a blank SD is inserted):

- Device generates an X25519 keypair using the hardware TRNG
- **Private key**: stored in MCU flash (dedicated sector, RDP Level 1 protected) — never exposed over any interface
- **Public key**: written to `KEY.PUB` on the SD — readable by anyone

Encryption uses hybrid construction: X25519 ephemeral ECDH + ChaCha20-Poly1305 (same as `age` file encryption). RustCrypto has compatible no_std crates (`x25519-dalek`, `chacha20poly1305`).

### In-Place Credential Encryption

CRED.TXT remains a human-readable text file. Unencrypted password fields are tagged with no prefix; encrypted fields use `enc:`:

```ini
[github.com]
username=beattie
password=hunter2               ← plaintext — user-written, "new"

[aws-windows]
username=
password=enc:nonce:ciphertext  ← encrypted in place by interposer
```

**At arm time** (Pause / SW3), during the existing USB soft-disconnect window:

1. Read CRED.TXT
2. Find any `password=` entries without `enc:` prefix
3. Encrypt each with the device public key
4. Write CRED.TXT back with `password=enc:...` fields
5. Load decrypted credentials into RAM as usual
6. Reconnect USB (RO)

### Workflow — No Host Software Required

1. Disarm (Pause) → USB remounts RW
2. User opens CRED.TXT in any text editor, adds plaintext entry
3. Save, close editor
4. Arm (Pause) → interposer detects plaintext field, encrypts it, remounts RO
5. Done — CRED.TXT now contains the encrypted entry; device can type it

### Offline Encryption (host only, no device)

Using `KEY.PUB` from the SD and a compatible tool (e.g. `age`), a user can pre-encrypt a password field on any machine and paste the `enc:` ciphertext directly into CRED.TXT. No device present required.

### Offline Decryption

Not required for normal operation. Options:

- **One-time key export**: device exports the private key via a special UI gesture; user stores it securely; standard `age -d` decrypts offline
- **Passphrase-protected export**: private key is exported encrypted under a passphrase — adds a user secret only when needed for offline access, not at runtime

### Open Questions (WIP)

- **SD initialization trigger**: how does the device know an SD is "new" vs. one that belongs to a different device? Proposal: check for `KEY.PUB`; if absent, generate keypair and initialize.
- **Multiple devices, one SD**: not supported in this scheme — private key is device-specific. A credential file encrypted to device A's public key cannot be decrypted by device B. Cross-device sharing requires re-encryption or key export.
- **Private key rotation**: if the MCU is replaced, the private key is lost. No recovery path without a prior export. Needs UX for backup/export at provisioning time.
- **`enc:` format**: exact encoding of nonce + ciphertext in the `enc:` field (Base64? hex? length-prefixed?). Must be text-safe for the INI-style CRED.TXT format.
- **Passphrase option**: device-bound-only key means anyone who can read MCU flash (SWD + RDP bypass) decrypts everything. An optional passphrase as a second factor (derive final key from X25519 shared secret + Argon2id(passphrase)) would address this, at the cost of requiring passphrase entry on arm.
- **Comparison with existing design**: existing design uses a monolithic encrypted `password.sec`; this scheme keeps CRED.TXT as a text file with per-field encryption. Per-field is more transparent but leaks metadata (labels, usernames, structure). Monolithic hides everything.

---

## Open Questions

1. **Argon2id memory parameter** — 256KB RAM leaves very little headroom after firmware stack/data. May need PBKDF2 instead, with a stronger passphrase requirement.
2. **Key caching** — re-derive key on each operation, or cache in RAM for the session? Caching is faster but key lives in RAM longer.
3. **Passphrase entry UX** — display shows character count only (no echo), or masked echo (dots)? Confirmation by retyping?
4. **File size limit** — decrypt-to-RAM limits secure files to ~150–200KB. Larger files need streaming decrypt, which is more complex.
5. **Staging file timing** — fixed timeout for `PLAIN.TXT` exposure, or user-initiated wipe?
6. **Provisioning UX** — first boot generates and writes flash_secret automatically, or requires an explicit provisioning step?
7. **RDP sealing** — manual step, or triggered from device UI?

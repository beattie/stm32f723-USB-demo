# USB Interposer — SD Card

This SD card belongs to a USB interposer device. The interposer sits between
a PC (USB-C) and a USB keyboard (USB-A) and acts as a hardware password manager.

When plugged into a PC this card appears as a USB mass storage device. Files
on it can be read and (when unlocked) written from the PC like any USB drive.

---

## Files on this card

| File | Description |
|------|-------------|
| `README.md` | This file |
| `CRED.TXT` | Credential store (plaintext IPCRED format) |
| `cred_edit.py` | Python script to add, remove, and edit credentials |

---

## CRED.TXT format

Credentials are stored in a simple text format called IPCRED. The file must
begin with the line `IPCRED` and contain one or more named entries.

```
IPCRED

[My Bank]
label=checking
username=jsmith
password=correct-horse-battery-staple

[Work VPN]
username=john.smith@example.com
password=s3cr3t!

[SSH key passphrase]
password=hunter2
```

### Rules

- The first line must be exactly `IPCRED`.
- Each entry starts with a `[Name]` header. The name is shown on the device
  display when selecting credentials.
- `label`, `username`, and `password` fields are all optional.
- Values may optionally be enclosed in double quotes:
  `password="correct horse battery staple"`
- Blank lines and leading/trailing whitespace are ignored.
- Maximum 16 entries. File size limit 4096 bytes.
- Use UTF-8 encoding, Unix line endings preferred.

---

## Security

**Physical security of this card is as important as the security of your
passwords.** Anyone who can remove this card and read it with a standard SD
reader has full access to all credentials. The interposer's write-protect
feature only applies to USB writes from the PC — it does not prevent direct
card access.

Keep the interposer and this SD card physically secure at all times.

**Current limitation:** credentials are stored in plaintext. Encryption is
planned for a future firmware version. Until then, treat this card with the
same care as a written-down password list.

---

## Editing credentials

Use `cred_edit.py` (included on this card) to safely add, remove, and update
entries. It validates the file format before writing.

```
python3 cred_edit.py list
python3 cred_edit.py add "My Bank" --username jsmith --password s3cr3t
python3 cred_edit.py edit "My Bank" --password newpassword
python3 cred_edit.py remove "My Bank"
```

You can also edit `CRED.TXT` directly in any text editor. Make sure the first
line remains `IPCRED` and save as plain text (not rich text or Word format).

---

## Using the interposer

### Arming and disarming

The `Pause` key arms and disarms the device:

- **Arm** (`Pause`): credentials are loaded from `CRED.TXT` into device RAM.
  The SD card becomes write-protected over USB — the PC cannot modify files.
- **Disarm** (`Pause` again): credentials are wiped from RAM and USB write
  access to the card is restored.

The device performs a brief USB disconnect (~1.5s) on each Pause to ensure
the host remounts with the correct read-only or read-write state.

---

### Typing credentials

With the device armed and a credential entry selected:

1. **Activate** — press `Scroll Lock`. The device enters credential selection
   mode. If the credential has a `label=` field, it is typed into the current
   host input field as a navigation hint.

2. **Navigate** — press `Up` / `Down` to move between credentials. The
   previous label is erased and the new one typed as you navigate. The device
   display shows the current credential name.

3. **Select** — press `Enter` or `Tab`. The label is erased and the
   `username=` is typed. `Tab` moves the host's focus to the next field
   (typical for web forms); `Enter` submits (typical for shell prompts).

4. **Send password** — press `Enter` or `Tab` again. The `password=` is typed
   followed by the same key, completing the login.

5. **Cancel** — press `Scroll Lock` at any point to abort and erase whatever
   the device has typed into the host field.

---

### Credential patterns

**Web login (label + username + password):**
```
[https://github.com/]
label=github.com
username=beattie
password=s3cr3t
```
Scroll Lock → navigate (label visible) → Enter (types username) → Enter (types password).

**Shell command + password** (e.g. `slogin`, `sudo`):
```
[slogin eris]
label=slogin user@eris
username=slogin user@eris
password=s3cr3t
```
Scroll Lock → Enter (submits command) → Enter (types password at prompt).

**Password-only** (no username field):
```
[Wallet password]
password=correct-horse-battery-staple
```
Scroll Lock → Enter → Enter (types password). Useful for `su`, `sudo`, wallet CLI tools.

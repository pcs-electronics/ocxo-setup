# Serial Protocol Reference

This project uses `/home/dn/WORK/MINIOCXO/CH552/CH552.ino` as the canonical reference for the current device-side serial protocol.

The notes below are derived from that firmware so the Rust application can implement the same host behavior without repeatedly reverse-engineering the Arduino source.

## Transport

- Transport is USB CDC serial exposed as a normal serial port by the CH552 firmware.
- Commands are plain ASCII text.
- A command is executed when the device receives `\n` or `\r`.
- Responses are plain text lines such as `OK`, `ERR`, status dumps, or EEPROM dumps.
- There is no binary framing, checksum, CRC, or packet header in the current firmware command path.

## Buffering Constraints

- Firmware defines `MAX_COMMAND_LEN` as `20`.
- Incoming bytes are appended while `char_cmd_len < MAX_COMMAND_LEN`.
- The terminator writes a trailing NUL before interpretation.
- Practical host-side rule: keep commands at `19` characters or fewer before `\r` or `\n` to avoid relying on firmware edge behavior.

## Command Set

- Empty line, `?`, or `help`
  - Prints help/status output.
- `dump`
  - Dumps all 128 bytes of DataFlash as hex text.
- `fact`
  - Resets DataFlash to factory defaults and replies `OK`.
- `erase`
  - Erases all DataFlash bytes to `0xFF` and replies `OK`.
- `load`
  - Loads saved register values into the PLL chip.
- `poke <addr_hex> <data_hex>`
  - Writes one DataFlash byte at the given hex address.
- `pro<n>` or `pro <n>`
  - Selects the active profile. Valid profiles are `1..2`.
- `ocxo<hz>` or `ocxo <hz>`
  - Sets the OCXO reference frequency in Hz. Valid range is `1_000_000..200_000_000`.
- `mult<n>` or `mult <n>`
  - Sets the integer VCO multiplier, subject to VCO range checks.
- `fq<n> <hz>` or `fq <n> <hz>`
  - Sets the output frequency for a channel and recalculates divider values.

## Command Semantics

- Success is usually acknowledged with `OK`.
- Invalid input is usually acknowledged with `ERR`.
- Some commands emit extra diagnostic lines after `ERR`, for example when the computed VCO frequency is out of range.
- `fq` accepts channels `1..4` in the parser even though one help string mentions outputs `1,2 or 3`.
- `help`/status output is human-readable and should not be treated as a stable machine-readable schema.

## EEPROM / State Layout

- DataFlash bytes `0..1` store a signature: `0x23`, `0x9B`.
- Byte `2` stores the current profile.
- Bytes `3..6` store the OCXO frequency as big-endian `u32`.
- Per-profile blocks start at byte `7`.
- Each profile block is `47` bytes long.
- Output frequencies are stored as big-endian `u32` values inside the profile block.

## Host Implementation Guidance

- Treat the firmware source as the source of truth when behavior and comments disagree.
- Prefer writing a tolerant line-based parser on the Rust side.
- Read until line endings and handle multi-line replies.
- Do not assume every successful command returns only a single line.
- For commands that mutate state, expect `OK`/`ERR` and optionally trailing diagnostics.

## Source Pointers

Key sections in `/home/dn/WORK/MINIOCXO/CH552/CH552.ino`:

- Help text and saved-variable printing: around lines `500..558`
- DataFlash initialization/layout: around lines `563..651`
- Command parser: around lines `690..929`
- Serial character accumulation and line termination: around lines `931..957`

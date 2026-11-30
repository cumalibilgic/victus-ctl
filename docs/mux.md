# MUX (Graphics Switcher): research notes

**Status: notes only. victus-ctl does not implement, and has never sent, a
graphics mode write.** Nothing in this document has been tested on hardware
unless it says so.

## What the switch is

OMEN Gaming Hub's "Graphics Switcher" selects how the laptop's display is
wired, which is the same setting as the graphics mode option in BIOS Setup:

| Mode     | Meaning                                                  |
|----------|----------------------------------------------------------|
| Hybrid   | Integrated GPU drives the panel; NVIDIA renders via Optimus |
| Discrete | NVIDIA GPU drives the panel directly (MUX switched)      |
| Optimus  | NVIDIA Optimus mode (OmenMon notes the value predates Advanced Optimus) |

This is **not** NVIDIA Advanced Optimus (dynamic switching without a reboot),
which is controlled from the NVIDIA Control Panel.

## What public sources say

From [OmenMon](https://github.com/OmenMon/OmenMon) (GPL-3.0). Only facts are
recorded here; no code was taken.

| Item | OmenMon | Source |
|---|---|---|
| Read mode | Command `0x00001`, CommandType `0x52`, no input, 4-byte output; mode in byte 0 | `Hardware/BiosCtl.cs` |
| Write mode | Command `0x00002`, CommandType `0x52`, input `{mode, 0, 0, 0}` | `Hardware/BiosCtl.cs` |
| Mode values | `0x00` Hybrid, `0x01` Discrete, `0x02` Optimus | `Hardware/BiosData.cs` |
| Reboot | "A reboot is required for it to take effect." | [omenmon.github.io/cli](https://omenmon.github.io/cli) |
| Unsupported models | The read "will silently fail and return Hybrid"; the write is "likely to return an error" | [omenmon.github.io/cli](https://omenmon.github.io/cli) |
| Support flag | System data (Command `0x20008`, CommandType `0x28`, 128 bytes) byte 7: bit 3 (`0x08`) "Supported", bit 2 (`0x04`) "Also Supported (?)" | `Hardware/BiosData.cs` |
| Observed models | 8A14: bit 3 set, Discrete/Optimus used, Hybrid unused. 88F7: bit 2 set, Optimus unused and errors when set | [omenmon.github.io/cli](https://omenmon.github.io/cli) |

Note the different **Command** values: every command victus-ctl uses is
`0x20008`, but the mode read uses `0x00001` and the write `0x00002`. The
`Request` type in `victus-core` hard-codes `0x20008`, so MUX support would need
a deliberate change there.

## What we know about 8C99 / F.15

- `victus status` reads system design data (0x28) as
  `E6 00 32 01 01 C8 01 06 23`. **Byte 7 is `0x06`**: bit 2 (`0x04`) and bit 1
  (`0x02`) are set, bit 3 (`0x08`) is not.
- By OmenMon's reading, bit 3 is the clear "supported" flag and bit 2 is
  uncertain, so this does **not** confirm that the BIOS supports switching on
  this board. Bit 1 is listed as "observed unset" on OmenMon's test models;
  its meaning here is unknown.
- BIOS Setup and OMEN Gaming Hub on this laptop have not yet been checked for
  a graphics mode option.

## Risks of a write

- The change only applies after a reboot, so a wrong value cannot be undone
  without booting into it first.
- In Discrete mode the integrated GPU no longer drives the panel. If the
  NVIDIA driver fails to load, the internal display may stay black until the
  mode is reset (BIOS Setup or an external monitor).
- Battery life drops in Discrete mode.
- A model that does not support the switch may still accept the write
  (`rc = 0`) and do something undocumented.

## Before any implementation (open questions)

1. Does BIOS Setup on 8C99 / F.15 offer a graphics mode option? If so, which
   values? That is the safe reference.
2. Does OMEN Gaming Hub show the Graphics Switcher on this laptop?
3. What does the read (`0x00001` / `0x52`) return? This is a read, but it uses
   an unverified command and would need explicit approval before being sent.
4. How can a black screen be recovered on this model (BIOS Setup reset, F2/F10
   key combinations, external display)?

Until these are answered, victus-ctl keeps MUX out of scope.

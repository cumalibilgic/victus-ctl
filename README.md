# victus-ctl

[![CI](https://github.com/cumalibilgic/victus-ctl/actions/workflows/ci.yml/badge.svg)](https://github.com/cumalibilgic/victus-ctl/actions/workflows/ci.yml)

A lightweight alternative to OMEN Gaming Hub for the **HP Victus 16-r1xxx
(board 8C99, BIOS F.15)**. A single Rust executable for Windows that talks to
the BIOS through the WMI interface the firmware already exposes. No drivers,
no direct EC access, no WinRing0.

> **Not affiliated with HP.** "HP", "Victus" and "OMEN" are trademarks of HP
> Inc. This project comes with **no warranty** (see [LICENSE](LICENSE)). It has
> only been tested on board **8C99** with BIOS **F.15**. Other models or BIOS
> versions may use different command layouts. Do not run it on them.

## Status

| Feature                         | State                        |
|---------------------------------|------------------------------|
| `status` (fans, GPU modes, ...) | implemented, verified        |
| Fan max / auto                  | implemented, verified (incl. restore on Ctrl+C and window close) |
| Fan manual speed                | implemented, verified (independent CPU/GPU targets) |
| GPU power mode                  | implemented, verified (balanced/performance) |
| Tray app                        | implemented, verified (GPU modes, fan max/auto, keep-alive, restore on Exit) |
| Start at login (no UAC prompt)  | implemented                  |
| MUX (Graphics Switcher)         | research notes only, no writes |

## Download

Prebuilt executables are on the
[Releases](https://github.com/cumalibilgic/victus-ctl/releases) page:
`victus-ctl-<version>-x86_64-windows.zip` contains `victus.exe`,
`victus-tray.exe`, this README and the license. No installer and no runtime
are needed. Extract the zip to a permanent folder.

The executables are not code-signed, so Windows SmartScreen may warn on the
first start. Each release lists the zip's SHA256. Check it with:

```
Get-FileHash .\victus-ctl-<version>-x86_64-windows.zip -Algorithm SHA256
```

## Usage

Run from an **elevated** terminal. The `hpqBIntM` WMI instance is invisible to
non-admin processes, and the executable's manifest requests elevation.

```
victus status
victus gpu <base|balanced|performance>
victus fan auto
victus fan max [--for <s>]      # held until Ctrl+C (or <s> seconds), then auto
victus fan set <cpu_rpm> <gpu_rpm>
victus fan timeout-test [--silent <s> | --poll <s>]
```

Add `--dry-run` to any command to see the exact BIOS calls without sending
writes. Every write is followed by a read-back. While `fan max` / `fan set`
runs, the mode is re-sent every 30 s. On exit, Ctrl+C, window close or a
panic, the fans are returned to automatic control (on Ctrl+C within
~150 ms; the fans then spin down within seconds). A forced kill
(`taskkill /F`) cannot be caught; run `victus fan auto` afterwards.

## Tray app

`victus-tray.exe` puts an icon in the notification area. The disc shows the
fan mode (blue auto, red max, purple manual), the centre shows the GPU mode
(white balanced, yellow performance), and the tooltip shows both fan speeds.
The menu offers GPU Balanced / Performance, Fan Auto / Max / Manual
(2000-5000 RPM presets), Start at login, Open log and Exit.

- Starting it only reads; the BIOS is written only when you pick a menu item.
- A held fan mode is re-sent every 30 s and after resume from sleep. Fans go
  back to auto on Exit, Windows shutdown/logoff and on a panic.
- Writes and errors are logged to `%LOCALAPPDATA%\victus-ctl\tray.log`.
- `victus-tray --dry-run` shows the full UI but never sends writes.

Start at login without a UAC prompt (a Task Scheduler task with "run with
highest privileges", allowed on battery, no time limit):

```
victus-tray --install
victus-tray --uninstall
```

or use **Start at login** in the menu. The task points to the executable's
current location, so install it after moving the exe to its final folder.

## Footprint

Measured on the test laptop with `Get-Process` (working set), 2026-11-30:

|                         | OMEN Gaming Hub (background only) | victus-tray |
|-------------------------|-----------------------------------|-------------|
| Processes               | OmenCommandCenterBackground 320 MB, TouchpointAnalyticsClientService 86 MB, OmenInstallMonitor 15 MB, OmenCap 12 MB | 1 |
| RAM                     | **~433 MB** (Hub window not open) | **~2.6 MB** (2.0 MB private) |
| Start-up                | not measured yet                  | **140 ms** to tray icon (74 ms of it WMI connect) |
| CPU                     |                                   | 0.06 s in the first 35 s |
| Executable              |                                   | 320 KB |

## Firmware notes (8C99 / F.15)

- Fan max (0x27) only takes effect right after a 0x10 call; otherwise it
  returns rc=0 and does nothing. 0x26 (fan max state) reads 0 even while max
  is on, so state is tracked by the tool itself.
- Fan max reaches ~5800/6000 RPM (CPU/GPU) within ~10 s.
- **The firmware drops fan max ~120 s after the last 0x27 write.** Measured
  with OMEN Gaming Hub stopped (`HPOmenCap` disabled):

  | Test                               | Result                          |
  |------------------------------------|---------------------------------|
  | 0x2D read every 5 s                | at max until 121 s, gone at 126 s |
  | no commands for 60 s               | still at max                    |
  | no commands for 100 s              | still at max                    |
  | no commands for 125 s              | reverted (~1600 RPM)            |

  Reads do **not** reset the timer; only re-sending the mode does. `victus`
  re-sends trigger + 0x27 every 30 s while holding fan max (4x margin).
  With OMEN Gaming Hub running, results were erratic (reverted at 100 s,
  still at max at 125 s), because the Hub also talks to the BIOS.
- Manual speed (0x2E `{cpu, gpu}` in 100 RPM units) is applied as sent,
  after trigger + 0x27 `{0}`. Each fan settles on its target within ~5-10 s
  and the two are independent:

  | Target (CPU / GPU) | Read back while held        |
  |--------------------|-----------------------------|
  | 3000 / 3000        | 3000 / 3000 for 60 s        |
  | 4500 / 2000        | 4500 (±100) / 2000 for 60 s |

  A target held for 30 s without re-sending stayed in effect, so any firmware
  timeout is longer than 30 s; the exact value was not measured. `victus`
  re-sends it every 30 s like fan max.

## Build

```
cargo build --release
cargo test
```

Requires the Rust MSVC toolchain (`stable-x86_64-pc-windows-msvc`).

## Layout

- `crates/victus-core`: WMI transport (`IWbemServices::ExecMethod` on
  `root\wmi : hpqBIntM`), typed commands, a mock transport and unit tests.
- `crates/victus-cli`: the `victus` command-line tool.
- `crates/victus-tray`: the tray app (pure Win32, no GUI framework).

## Acknowledgements

The protocol knowledge comes from the public work of
[OmenMon](https://github.com/OmenMon/OmenMon) (GPL-3.0) and the Linux
`hp-wmi` kernel driver (GPL-2.0). No code was copied from either; only
documented facts such as command numbers and data layouts were used, and
each one was verified against the hardware. This is an independent
implementation under the MIT license.

## License

MIT

---

## Türkçe

**HP Victus 16-r1xxx (anakart 8C99, BIOS F.15)** için OMEN Gaming Hub'a hafif
bir alternatif. Windows için tek bir Rust programı; BIOS ile, firmware'in
zaten sunduğu WMI arayüzü üzerinden konuşur. Sürücü kurmaz, EC'ye doğrudan
erişmez, WinRing0 kullanmaz.

> **HP ile bağlantısı yoktur.** "HP", "Victus" ve "OMEN" HP Inc.'in ticari
> markalarıdır. Proje **hiçbir garanti** vermez (bkz. [LICENSE](LICENSE)).
> Yalnızca **8C99** anakart ve **F.15** BIOS üzerinde test edildi. Başka model
> veya BIOS sürümlerinde komut düzeni farklı olabilir; bunlarda çalıştırmayın.

### Ne yapar

- Fan hızlarını ve GPU güç modunu okur (`victus status`).
- GPU güç modu: **Balanced** veya **Performance**.
- Fan: **Max**, **Auto** veya **manuel hız** (CPU ve GPU fanı ayrı ayrı,
  100 RPM adımlarla).
- Bildirim alanında simge: renkler fan ve GPU modunu, ipucu fan hızlarını
  gösterir; menüden mod değiştirilir.
- Kaynak kullanımı: OMEN Gaming Hub'ın arka plan servisleri ~433 MB RAM
  kullanırken `victus-tray` ~2.6 MB kullanır ve ~0.1 s'de açılır.

### Kurulum

[Releases](https://github.com/cumalibilgic/victus-ctl/releases) sayfasından
zip'i indirip kalıcı bir klasöre açın. Kurulum ve ek çalışma ortamı gerekmez.
Programlar imzasız olduğu için Windows SmartScreen ilk açılışta uyarabilir;
her sürümde zip'in SHA256 özeti verilir.

### Kullanım

Komutları **yönetici** terminalinde çalıştırın (WMI arayüzü yönetici olmayan
süreçlere görünmez):

```
victus status
victus gpu <balanced|performance>
victus fan auto
victus fan max [--for <s>]
victus fan set <cpu_rpm> <gpu_rpm>
```

Her komuta `--dry-run` eklenirse BIOS'a ne gönderileceği yazdırılır ama
yazma yapılmaz. Her yazmadan sonra değer geri okunur. `fan max` açıkken mod
30 saniyede bir yeniden gönderilir (firmware ~120 s sonra kendiliğinden
bırakıyor). Çıkışta, Ctrl+C'de ve pencere kapatılınca fanlar otomatiğe döner.

`victus-tray.exe` bildirim alanına simge koyar. Oturum açılışında UAC
sormadan başlaması için:

```
victus-tray --install
victus-tray --uninstall
```

Kayıt dosyası: `%LOCALAPPDATA%\victus-ctl\tray.log`.

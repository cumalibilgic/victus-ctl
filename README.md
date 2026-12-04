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
| Fan max / auto                  | implemented, verified (incl. restore on Ctrl+C; auto never stops the fans, see below) |
| Fan manual speed                | implemented, verified (independent CPU/GPU targets) |
| GPU power mode                  | implemented, verified (base/balanced/performance) |
| Tray app                        | implemented, verified (GPU modes, fan max/manual/auto, keep-alive, restore on Exit) |
| Start at login (no UAC prompt)  | implemented                  |
| Board check before writes       | implemented, verified on 8C99 (other boards refused, other BIOS versions warn) |
| `status --json`, `watch`        | implemented, verified (read-only) |
| GPU temperature                 | implemented, verified (graphics driver, no BIOS call) |
| CPU temperature                 | implemented, only while LibreHardwareMonitor runs (see [Temperatures](#temperatures)) |
| Warning when OMEN Gaming Hub / the tray also control the fans | implemented |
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
victus status [--json]
victus watch [--interval <s>]   # fan speeds, GPU mode and temperatures every <s> s (default 2)
victus gpu <base|balanced|performance>
victus fan auto
victus fan max [--for <s>]      # held until Ctrl+C (or <s> seconds), then auto
victus fan set <cpu_rpm> <gpu_rpm>   # 1500-6000 RPM each; `0 0` = auto
victus fan timeout-test [--silent <s> | --poll <s>]
```

`status` and `watch` only read, and their reads do not affect a held fan
mode. Add `--dry-run` to any other command to see the exact BIOS calls
without sending anything. Every write is followed by a read-back. While
`fan max` / `fan set` runs, the mode is re-sent every 30 s.

**Returning to auto.** On exit, Ctrl+C, window close or a panic (and with
`victus fan auto`), the fans are set to 3000 RPM and the firmware takes them
back into its own automatic control ~2 minutes later (measured 121-125 s).
The fans never stop on the way: the obvious "auto" command (0x2E `{0,0}`)
stopped both fans on this laptop, so it is never sent (see
[Firmware notes](#firmware-notes-8c99--f15)). A forced kill (`taskkill /F`)
cannot be caught: the held mode then stays until the firmware drops it ~2
minutes after the last write, also without stopping the fans.

Manual targets below 1500 RPM, or `0` for only one fan, are refused: the
firmware idles at ~1600 RPM and a stopped fan under load is not something a
typo should cause. `victus fan set 0 0` is the same as `victus fan auto`.

### Board check

Before any command that can write (`fan`, `gpu`), `victus` reads the board
and BIOS version from `HKLM\HARDWARE\DESCRIPTION\System\BIOS` and shows them
in `victus status`:

| Board / BIOS            | Behaviour                                           |
|-------------------------|-----------------------------------------------------|
| 8C99 / F.15             | runs normally                                       |
| 8C99 / other version    | runs, with a warning                                |
| any other board         | refuses writes (exit code 3); `--dry-run` and `status` still work, `--force` overrides at your own risk |

### Temperatures

`victus status`, `victus watch` and the tray show temperatures. None of them
comes from a BIOS call, so reading them never affects a held fan mode.

| Sensor | Source | Notes |
|--------|--------|-------|
| GPU    | the graphics driver (WDDM performance data, the same source as Task Manager) | no extra software; a GPU that is asleep (Optimus) reports nothing |
| CPU    | [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) or OpenHardwareMonitor over WMI, while it runs | the "CPU Package" sensor; otherwise "unavailable" |

Why the CPU needs another program: Windows only exposes the CPU die
temperature to kernel drivers (it is read from a CPU register), and victus
deliberately installs none. The ACPI thermal zones Windows does expose are
static on this laptop (27.9 °C and 10.1 °C, unchanged under load). The HP
BIOS answers a temperature query (0x23, used by OmenMon), but on 8C99 / F.15
that value is not the CPU: it stayed at 48-50 °C under a full all-core load
that pushed the fans from 2500 to 4100 RPM. victus does not send it, because
it is not yet known whether it restarts the firmware fan timeout as 0x10
does. While LibreHardwareMonitor runs (it loads its own driver; its WMI
provider is on by default), victus picks its value up within a minute.

### Other programs that set the fans

Before a `fan` or `gpu` command, and in `victus status`, victus warns if
OMEN Gaming Hub (`OmenCap.exe`, `OmenCommandCenterBackground.exe`) or
`victus-tray` is running. Both write the same BIOS settings: the Hub can
override a mode at any time, and the tray re-sends a held fan mode every
30 s, which overrides `victus fan ...`. The tray menu shows the Hub warning
too.

### Scripting

`victus status --json` prints a single JSON object; failed reads are `null`
and listed under `errors`, and the exit code is non-zero if any read failed.
`temperatures.cpu` is `null` unless LibreHardwareMonitor runs;
`temperatures.gpu` lists every GPU that reports a temperature.

```powershell
PS> $s = victus status --json | ConvertFrom-Json
PS> $s.fan_rpm.cpu, $s.gpu.preset, $s.platform.support
2500
balanced
tested
```

```json
{"version":"0.4.0","platform":{"model":"Victus by HP Gaming Laptop 16-r1xxx","board":"8C99","bios":"F.15","support":"tested"},"fan_rpm":{"cpu":2500,"gpu":3100},"gpu":{"ctgp":0,"ppab":1,"dstate":1,"throttle_c":87,"preset":"balanced"},"temperatures":{"cpu":null,"gpu":[{"name":"NVIDIA GeForce RTX 4070 Laptop GPU","celsius":46.0}]},"design_data":"E6 00 32 01 01 C8 01 06 23","errors":[]}
```

## Tray app

`victus-tray.exe` puts an icon in the notification area. The disc shows the
fan mode (blue auto, red max, purple manual), the centre shows the GPU mode
(white balanced, yellow performance), and the tooltip shows both fan speeds
and the temperatures.
The menu offers GPU Balanced / Performance, Fan Auto / Max / Manual
(2000-5000 RPM presets), Start at login, Open log and Exit.

- Starting it only reads; the BIOS is written only when you pick a menu item.
- A held fan mode is re-sent every 30 s and after resume from sleep. Fans go
  back to auto on Exit, Windows shutdown/logoff and on a panic (via 3000 RPM,
  as described under Usage).
- Writes and errors are logged to `%LOCALAPPDATA%\victus-ctl\tray.log`
  (moved to `tray.log.1` at 256 KB).
- A failed periodic read shows an error only until the next read succeeds.
- `victus-tray --dry-run` shows the full UI but never sends writes.
- On a board other than 8C99 it does not start (unless `--dry-run` or
  `--force`); with a different BIOS version the menu shows a warning.

Start at login without a UAC prompt (a Task Scheduler task with "run with
highest privileges", allowed on battery, no time limit):

```
victus-tray --install
victus-tray --uninstall
```

or use **Start at login** in the menu. The task points to the executable's
current location, so install it after moving the exe to its final folder.
`--dry-run` and `--force` given together with `--install` (in any order), or
used to start the instance whose menu installs the task, are passed on to
the login task.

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

  Re-sending the mode resets the timer, and so does the 0x10 "trigger" on
  its own, even though it looks like a read (fan count). Fan speed (0x2D),
  GPU mode (0x21) and design data (0x28) reads do not, measured with a
  manual target and one read every 5 s: the firmware reverted at 121-126 s
  in each case. `victus` therefore treats 0x10 as a write (`status` does not
  send it, `--dry-run` withholds it). It re-sends trigger + 0x27 every 30 s
  while holding fan max (4x margin).
  With OMEN Gaming Hub running, results were erratic (reverted at 100 s,
  still at max at 125 s), because the Hub also talks to the BIOS.
- Manual speed (0x2E `{cpu, gpu}` in 100 RPM units) is applied as sent,
  after trigger + 0x27 `{0}`. Each fan settles on its target within ~5-10 s
  and the two are independent:

  | Target (CPU / GPU) | Read back while held        |
  |--------------------|-----------------------------|
  | 3000 / 3000        | 3000 / 3000 for 60 s        |
  | 4500 / 2000        | 4500 (±100) / 2000 for 60 s |

  A manual target is dropped by the same firmware timeout as fan max: a
  single write of 3000 / 3000 held until 120 s and was replaced by automatic
  control at 121-125 s (measured three times). `victus` re-sends it every
  30 s like fan max.
- **Returning to automatic control** (measured 2026-12-02):

  | Sequence after fan max or manual                | Result                                   |
  |-------------------------------------------------|------------------------------------------|
  | trigger + 0x27 `{0}` + 0x2E `{0,0}` (v0.2.0, and what the Linux `hp-wmi` driver sends) | both fans **0 RPM** within 10 s, still 0 after 3 min at idle, also with HP's `HPOmenCap` service running |
  | trigger + 0x27 `{0}` only                       | fan max stays on                          |
  | no further writes (firmware timeout)            | automatic control after ~120 s: 2200-2600 RPM at idle, rising under load |
  | trigger + 0x27 `{0}` + 0x2E `{30,30}`, then nothing (v0.3.0) | 3000 / 3000 RPM, then automatic control at 121-125 s |

  At the moment the firmware takes over, one 1 s sample reads 0 RPM and the
  fans are back at idle speed 4-5 s later; this happens on every firmware
  timeout, with or without victus. In automatic control the fans react to
  load with a delay: under full load on all 28 threads they stayed at idle
  speed for ~45 s, then rose to ~3900 / 4200 RPM.

## Build

```
cargo build --release
cargo test
```

Requires the Rust MSVC toolchain (`stable-x86_64-pc-windows-msvc`).
The tests run against a mock transport and need neither the laptop nor
administrator rights.

## Reporting results and bugs

Hardware reports are the most useful contribution: please open an
[issue](https://github.com/cumalibilgic/victus-ctl/issues/new/choose) with the
output of `victus status` (it includes the board and BIOS version). Changes
are listed in [CHANGELOG.md](CHANGELOG.md).

## Layout

- `crates/victus-core`: WMI transport (`IWbemServices::ExecMethod` on
  `root\wmi : hpqBIntM`), typed commands, board detection, the status
  report (text and JSON), a mock transport and unit tests.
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

- Fan hızlarını, GPU güç modunu ve sıcaklıkları okur (`victus status`,
  betikler için `victus status --json`, canlı izleme için `victus watch`).
- Sıcaklıklar: GPU sıcaklığı ekran kartı sürücüsünden okunur (ek program
  gerekmez). CPU sıcaklığını Windows yalnızca çekirdek sürücülerine verir;
  victus sürücü kurmadığı için CPU sıcaklığı yalnızca
  [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)
  açıkken onun WMI arayüzünden alınır, yoksa "unavailable" yazar. BIOS'un
  0x23 sıcaklık sorgusu bu laptopta CPU'yu göstermiyor (tam yükte de
  48-50 °C'de kaldı), bu yüzden kullanılmaz.
- OMEN Gaming Hub veya `victus-tray` çalışıyorsa fan/GPU komutlarından önce
  uyarır: ikisi de aynı BIOS ayarlarını yazar ve victus'un ayarını ezebilir.
- GPU güç modu: **Balanced** veya **Performance**.
- Fan: **Max**, **Auto** veya **manuel hız** (CPU ve GPU fanı ayrı ayrı,
  100 RPM adımlarla, fan başına 1500-6000 RPM).
- Yazmadan önce anakartı kontrol eder: 8C99 değilse BIOS'a yazmayı reddeder
  (`--force` ile riski size ait olmak üzere geçilebilir), BIOS sürümü F.15
  değilse uyarır.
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
victus status [--json]
victus watch [--interval <s>]
victus gpu <base|balanced|performance>
victus fan auto
victus fan max [--for <s>]
victus fan set <cpu_rpm> <gpu_rpm>
```

`status` ve `watch` yalnızca okur. Diğer komutlara `--dry-run` eklenirse
BIOS'a ne gönderileceği yazdırılır ama hiçbir şey gönderilmez. Her yazmadan
sonra değer geri okunur. `fan max` açıkken mod 30 saniyede bir yeniden
gönderilir (firmware ~120 s sonra kendiliğinden bırakıyor).
`fan max --for <s>` / `fan set ... --for <s>` modu <s> saniye tutup
otomatiğe döner.

**Otomatiğe dönüş:** Çıkışta, Ctrl+C'de, pencere kapatılınca ve
`victus fan auto` ile fanlar 3000 RPM'e alınır; firmware ~2 dakika sonra
(ölçülen 121-125 s) kendi otomatik kontrolüne geçer. Fanlar bu sırada hiç
durmaz. 0.2.0 sürümünün kullandığı "otomatik" komutu (0x2E `{0,0}`) bu
laptopta iki fanı da durduruyordu; artık hiç gönderilmez. `taskkill /F` ile
zorla kapatılırsa tutulan mod, firmware son yazmadan ~2 dakika sonra
bırakana kadar sürer; fanlar yine durmaz.

`victus-tray.exe` bildirim alanına simge koyar. Oturum açılışında UAC
sormadan başlaması için:

```
victus-tray --install
victus-tray --uninstall
```

`--install` ile birlikte verilen `--dry-run` / `--force` oturum açılış
görevine de aktarılır. Simgenin ipucunda fan hızları ve sıcaklıklar görünür.

Kayıt dosyası: `%LOCALAPPDATA%\victus-ctl\tray.log` (256 KB'ta
`tray.log.1` olarak saklanır).

Sonuç ve hata bildirimleri için
[issue](https://github.com/cumalibilgic/victus-ctl/issues/new/choose) açın;
`victus status` çıktısını eklemeniz yeterli. Değişiklikler
[CHANGELOG.md](CHANGELOG.md) dosyasında.

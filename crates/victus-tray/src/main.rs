//! `victus-tray`: system tray control for the HP Victus 16-r1xxx (board 8C99).
//!
//! Pure Win32: one hidden window, a notification-area icon, a popup menu and
//! two timers (RPM refresh, fan keep-alive). Starting it is read-only; the
//! BIOS is only written when a menu item is chosen.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("victus-tray only runs on Windows");
}

#[cfg(windows)]
fn main() {
    std::process::exit(win::run());
}

#[cfg(windows)]
mod win {
    use std::cell::{Cell, RefCell};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use victus_core::gate::{Action, Gate};
    use victus_core::sensors::{gpu_temperatures, CpuSensor};
    use victus_core::wmi::WmiTransport;
    use victus_core::{platform, Error, GpuPreset, Support, Victus};
    use victus_tray::app::{App, FanMode, FAN_HELD, MANUAL_PRESETS};
    use victus_tray::{autostart, icon, log};
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{
        GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize, TerminateProcess,
    };
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_TRAY: u32 = WM_APP + 1;
    const TRAY_ID: u32 = 1;
    const TIMER_REFRESH: usize = 1;
    const TIMER_KEEPALIVE: usize = 2;
    const REFRESH_MS: u32 = 5_000;
    /// The firmware drops fan max ~120 s after the last write; re-send every 30 s.
    const KEEPALIVE_MS: u32 = 30_000;

    const ID_GPU_BALANCED: usize = 1;
    const ID_GPU_PERFORMANCE: usize = 2;
    const ID_FAN_AUTO: usize = 10;
    const ID_FAN_MAX: usize = 11;
    const ID_FAN_MANUAL0: usize = 20;
    const ID_AUTOSTART: usize = 40;
    const ID_OPEN_LOG: usize = 41;
    const ID_EXIT: usize = 99;

    type Dev = Victus<Gate<WmiTransport>>;

    thread_local! {
        static APP: RefCell<Option<App<Gate<WmiTransport>>>> = const { RefCell::new(None) };
        static ICON: Cell<Option<(HICON, icon::Rgb, icon::Rgb)>> = const { Cell::new(None) };
        static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
        static CPU_SENSOR: RefCell<CpuSensor> = RefCell::new(CpuSensor::new());
    }
    static DRY_RUN: AtomicBool = AtomicBool::new(false);
    static FORCE: AtomicBool = AtomicBool::new(false);

    /// Flags this instance was started with, passed on to the login task.
    fn start_flags() -> Vec<&'static str> {
        [
            ("--dry-run", DRY_RUN.load(Ordering::SeqCst)),
            ("--force", FORCE.load(Ordering::SeqCst)),
        ]
        .into_iter()
        .filter_map(|(a, on)| on.then_some(a))
        .collect()
    }

    const USAGE: &str = "victus-tray [--dry-run] [--force] [--install | --uninstall]\n\n\
        --dry-run    Show the tray, but never send BIOS writes (they are logged)\n\
        --force      Start on a board other than 8C99 (dangerous)\n\
        --install    Start this executable at login (Task Scheduler, no UAC prompt);\n\
        \x20            --dry-run / --force given with it are passed on to the task\n\
        --uninstall  Remove the login task";

    fn message_box(text: &str, error: bool) {
        let style = if error {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
        unsafe { MessageBoxW(None, &HSTRING::from(text), w!("victus-tray"), MB_OK | style) };
    }

    /// Reads the BIOS state, then the temperatures (outside the app borrow:
    /// the CPU sensor may wait on another process's WMI provider).
    fn refresh_all() {
        with_app(|a| a.refresh());
        let cpu = CPU_SENSOR.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.read()));
        let gpus = gpu_temperatures();
        with_app(|a| a.set_temps(cpu, gpus));
    }

    fn with_app<R>(f: impl FnOnce(&mut App<Gate<WmiTransport>>) -> R) -> Option<R> {
        APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
    }

    fn connect(dry_run: bool) -> Result<Dev, Error> {
        let t = WmiTransport::connect()?;
        Ok(Victus::new(Gate::new(
            t,
            dry_run,
            |r, action| match action {
                Action::Read => {}
                Action::Sent => log::line(&format!("sent {r}")),
                Action::Blocked => log::line(&format!("dry-run, NOT sent {r}")),
            },
        )))
    }

    /// Last-resort fan restore, used when the normal path is unavailable (panic).
    fn emergency_restore() {
        if !FAN_HELD.load(Ordering::SeqCst) {
            return;
        }
        let done = with_app(|a| a.release_fans()).is_some();
        if !done {
            log::line("emergency fan restore over a new connection");
            match connect(DRY_RUN.load(Ordering::SeqCst)) {
                Ok(dev) => {
                    if let Err(e) = dev.fan_auto() {
                        log::line(&format!("ERROR emergency fan auto: {e}"));
                    }
                }
                Err(e) => log::line(&format!("ERROR emergency connect: {e}")),
            }
            FAN_HELD.store(false, Ordering::SeqCst);
        }
    }

    fn copy_wide(dst: &mut [u16], s: &str) {
        let n = dst.len() - 1;
        for (d, c) in dst
            .iter_mut()
            .zip(s.encode_utf16().take(n).chain(std::iter::repeat(0)))
        {
            *d = c;
        }
        dst[n] = 0;
    }

    fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    /// Adds (`add`) or updates the tray icon from the current state.
    fn sync_tray(hwnd: HWND, add: bool) {
        let Some((tip, (disc, hub))) = with_app(|a| (a.tooltip(), a.icon_colors())) else {
            return;
        };
        let mut icon = ICON.get();
        if add || !matches!(icon, Some((_, d, h)) if d == disc && h == hub) {
            if let Some(new) = icon::make(disc, hub) {
                if let Some((old, ..)) = icon {
                    // Replaced below; destroy after the shell has the new one.
                    ICON.set(Some((new, disc, hub)));
                    update(hwnd, add, new, &tip);
                    unsafe {
                        let _ = DestroyIcon(old);
                    }
                    return;
                }
                icon = Some((new, disc, hub));
                ICON.set(icon);
            }
        }
        let h = icon.map(|(h, ..)| h).unwrap_or_default();
        update(hwnd, add, h, &tip);
    }

    fn update(hwnd: HWND, add: bool, hicon: HICON, tip: &str) {
        let mut nid = notify_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = hicon;
        copy_wide(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid);
        }
    }

    fn remove_tray(hwnd: HWND) {
        let nid = notify_data(hwnd);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    fn set_keepalive_timer(hwnd: HWND, on: bool) {
        unsafe {
            if on {
                SetTimer(Some(hwnd), TIMER_KEEPALIVE, KEEPALIVE_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_KEEPALIVE);
            }
        }
    }

    fn append(menu: HMENU, id: usize, text: &str, checked: bool, enabled: bool) {
        let mut flags = MF_STRING;
        if checked {
            flags |= MF_CHECKED;
        }
        if !enabled {
            flags |= MF_GRAYED;
        }
        unsafe {
            let _ = AppendMenuW(menu, flags, id, &HSTRING::from(text));
        }
    }

    fn separator(menu: HMENU) {
        unsafe {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
    }

    fn show_menu(hwnd: HWND) {
        // Snapshot the state, then release the borrow: TrackPopupMenu runs a
        // modal loop during which timers re-enter the window procedure.
        refresh_all();
        let Some((fan, gpu, speeds, temps, err, dry, autostart_cached, warning)) = with_app(|a| {
            (
                a.fan,
                a.gpu_preset(),
                a.speeds,
                a.temps_line(),
                a.error().map(str::to_string),
                a.dry_run,
                a.autostart,
                a.platform_warning.clone(),
            )
        }) else {
            return;
        };
        let autostart_on = autostart_cached.unwrap_or_else(|| {
            let v = autostart::is_installed();
            with_app(|a| a.autostart = Some(v));
            v
        });
        sync_tray(hwnd, false);

        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let rpm = speeds.map_or("Fan speed unavailable".to_string(), |s| {
                format!("CPU {} RPM  |  GPU {} RPM", s.cpu_rpm(), s.gpu_rpm())
            });
            append(menu, 0, &rpm, false, false);
            if let Some(t) = &temps {
                append(menu, 0, t, false, false);
            }
            if dry {
                append(menu, 0, "DRY RUN: BIOS writes are not sent", false, false);
            }
            for w in warning.iter().chain(platform::conflicts(false).iter()) {
                let w: String = w.chars().take(90).collect();
                append(menu, 0, &format!("Warning: {w}"), false, false);
            }
            if let Some(e) = &err {
                let e: String = e.chars().take(90).collect();
                append(menu, 0, &format!("Error: {e}"), false, false);
            }
            separator(menu);
            append(
                menu,
                ID_GPU_BALANCED,
                "GPU: Balanced",
                gpu == Some(GpuPreset::Balanced),
                true,
            );
            append(
                menu,
                ID_GPU_PERFORMANCE,
                "GPU: Performance",
                gpu == Some(GpuPreset::Performance),
                true,
            );
            separator(menu);
            append(menu, ID_FAN_AUTO, "Fan: Auto", fan == FanMode::Auto, true);
            append(menu, ID_FAN_MAX, "Fan: Max", fan == FanMode::Max, true);
            if let Ok(sub) = CreatePopupMenu() {
                for (i, rpm) in MANUAL_PRESETS.iter().enumerate() {
                    append(
                        sub,
                        ID_FAN_MANUAL0 + i,
                        &format!("{rpm} RPM"),
                        fan == FanMode::Manual(*rpm),
                        true,
                    );
                }
                let label = match fan {
                    FanMode::Manual(rpm) => format!("Fan: Manual ({rpm} RPM)"),
                    _ => "Fan: Manual".to_string(),
                };
                let flags = MF_POPUP
                    | if matches!(fan, FanMode::Manual(_)) {
                        MF_CHECKED
                    } else {
                        MF_STRING
                    };
                let _ = AppendMenuW(menu, flags, sub.0 as usize, &HSTRING::from(label));
            }
            separator(menu);
            append(menu, ID_AUTOSTART, "Start at login", autostart_on, true);
            append(menu, ID_OPEN_LOG, "Open log", false, true);
            append(menu, ID_EXIT, "Exit (fans back to auto)", false, true);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            )
            .0 as usize;
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            command(hwnd, cmd);
        }
    }

    fn command(hwnd: HWND, cmd: usize) {
        let fan = |mode| {
            with_app(|a| a.set_fan(mode));
            set_keepalive_timer(
                hwnd,
                mode != FanMode::Auto && with_app(|a| a.fan) == Some(mode),
            );
        };
        if cmd != 0 {
            log::line(&format!("menu command {cmd}"));
        }
        match cmd {
            0 => return,
            ID_GPU_BALANCED => drop(with_app(|a| a.set_gpu(GpuPreset::Balanced))),
            ID_GPU_PERFORMANCE => drop(with_app(|a| a.set_gpu(GpuPreset::Performance))),
            ID_FAN_AUTO => fan(FanMode::Auto),
            ID_FAN_MAX => fan(FanMode::Max),
            c if (ID_FAN_MANUAL0..ID_FAN_MANUAL0 + MANUAL_PRESETS.len()).contains(&c) => {
                fan(FanMode::Manual(MANUAL_PRESETS[c - ID_FAN_MANUAL0]))
            }
            ID_AUTOSTART => {
                let on = with_app(|a| a.autostart).flatten().unwrap_or(false);
                let r = if on {
                    autostart::uninstall()
                } else {
                    autostart::install_with(&start_flags())
                };
                match r {
                    Ok(()) => {
                        log::line(if on {
                            "autostart removed"
                        } else {
                            "autostart installed"
                        });
                        with_app(|a| a.autostart = Some(!on));
                    }
                    Err(e) => message_box(&format!("Start at login: {e}"), true),
                }
            }
            ID_OPEN_LOG => {
                if let Some(p) = log::path() {
                    let _ = std::process::Command::new("notepad.exe").arg(p).spawn();
                }
            }
            ID_EXIT => unsafe {
                // Close from the top-level message loop once the menu has
                // fully unwound, not from inside the menu handler.
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                return;
            },
            _ => {}
        }
        sync_tray(hwnd, false);
    }

    /// Once the window is gone (fans already released), the process must end.
    /// If anything in the remaining teardown blocks, end it after 5 s.
    fn arm_exit_watchdog() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(5));
            log::line("exit watchdog: teardown blocked for 5 s, terminating process");
            unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 0);
            }
        });
    }

    fn shutdown(hwnd: HWND) {
        with_app(|a| a.release_fans());
        remove_tray(hwnd);
    }

    fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_TRAY => {
                let ev = (lp.0 as u32) & 0xFFFF;
                if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                    show_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_REFRESH => refresh_all(),
                    TIMER_KEEPALIVE => {
                        with_app(|a| a.keepalive());
                    }
                    _ => {}
                }
                sync_tray(hwnd, false);
                LRESULT(0)
            }
            WM_POWERBROADCAST => {
                if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                    // The firmware may have reset the fans during sleep.
                    with_app(|a| {
                        log::line("resume from sleep");
                        a.keepalive();
                    });
                    refresh_all();
                    sync_tray(hwnd, false);
                }
                LRESULT(1)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    log::line("session ending");
                    shutdown(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                log::line("exit: window destroyed");
                shutdown(hwnd);
                arm_exit_watchdog();
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.get() => {
                // Explorer restarted: the icon has to be added again.
                sync_tray(hwnd, true);
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // A panic must not unwind into Windows; restore the fans and quit instead.
        match catch_unwind(AssertUnwindSafe(|| handle(hwnd, msg, wp, lp))) {
            Ok(r) => r,
            Err(_) => {
                emergency_restore();
                remove_tray(hwnd);
                PostQuitMessage(1);
                LRESULT(0)
            }
        }
    }

    pub fn run() -> i32 {
        let start = Instant::now();
        let mut dry_run = false;
        let mut force = false;
        let (mut install, mut uninstall) = (false, false);
        // Parse everything first, so `--install --force` and `--force --install`
        // mean the same.
        for a in std::env::args().skip(1) {
            match a.as_str() {
                "--dry-run" => dry_run = true,
                "--force" => force = true,
                "--install" => install = true,
                "--uninstall" => uninstall = true,
                _ => {
                    message_box(USAGE, false);
                    return 2;
                }
            }
        }
        if install && uninstall {
            message_box(USAGE, false);
            return 2;
        }
        DRY_RUN.store(dry_run, Ordering::SeqCst);
        FORCE.store(force, Ordering::SeqCst);
        if install {
            let args = start_flags();
            return match autostart::install_with(&args) {
                Ok(()) => {
                    let with = if args.is_empty() {
                        String::new()
                    } else {
                        format!(" with {}", args.join(" "))
                    };
                    message_box(
                        &format!("victus-tray will start at login{with} (no UAC prompt)."),
                        false,
                    );
                    0
                }
                Err(e) => {
                    message_box(&format!("Install failed:\n{e}"), true);
                    1
                }
            };
        }
        if uninstall {
            return match autostart::uninstall() {
                Ok(()) => {
                    message_box("Login task removed.", false);
                    0
                }
                Err(e) => {
                    message_box(&format!("Uninstall failed:\n{e}"), true);
                    1
                }
            };
        }
        std::panic::set_hook(Box::new(|info| log::line(&format!("PANIC {info}"))));

        let machine = platform::detect();
        let platform_warning = machine.warning();
        if let Some(w) = &platform_warning {
            log::line(&format!("WARNING {w} ({machine})"));
            if machine.support() == Support::Unsupported && !dry_run && !force {
                message_box(
                    &format!(
                        "{w}.\n\nDetected: {machine}\n\n\
                         victus-tray will not start. Use --dry-run to look around without \
                         writes, or --force to start anyway at your own risk."
                    ),
                    true,
                );
                return 1;
            }
        }

        unsafe {
            let _mutex = CreateMutexW(None, true, &HSTRING::from(platform::TRAY_MUTEX));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                message_box("victus-tray is already running.", false);
                return 0;
            }
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

            let dev = match connect(dry_run) {
                Ok(d) => d,
                Err(e) => {
                    log::line(&format!("ERROR connect: {e}"));
                    message_box(&format!("Cannot reach the BIOS WMI interface:\n{e}"), true);
                    return 1;
                }
            };
            let connected = start.elapsed();

            let Ok(hinst) = GetModuleHandleW(None) else {
                return 1;
            };
            let class = w!("victus-tray");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                w!("victus-tray"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                message_box("Cannot create the tray window.", true);
                return 1;
            };

            // We run elevated; Explorer does not. Let its messages through.
            let tb = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED.set(tb);
            for m in [WM_TRAY, tb] {
                let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
            }

            let mut app = App::new(dev, dry_run);
            app.platform_warning = platform_warning;
            APP.with(|a| *a.borrow_mut() = Some(app));
            refresh_all();
            if let Some(c) = platform::conflicts(false).first() {
                log::line(&format!("WARNING {c}"));
            }
            sync_tray(hwnd, true);
            SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_MS, None);

            log::line(&format!(
                "started{} in {} ms (WMI connect {} ms)",
                if dry_run { " (dry run)" } else { "" },
                start.elapsed().as_millis(),
                connected.as_millis()
            ));
            // Start-up pages (COM/WMI initialisation) are not needed again.
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);

            let mut msg = MSG::default();
            // GetMessageW returns -1 on error, which `as_bool` would treat as true.
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            log::line("exit: message loop ended");
            emergency_restore();
            // Release the WMI/COM objects here, on this thread, while COM and its
            // RPC threads are still alive. Left to the thread-local destructor,
            // they would be released during ExitProcess under the loader lock.
            let app = APP.with(|a| a.borrow_mut().take());
            drop(app);
            CPU_SENSOR.with(|c| *c.borrow_mut() = CpuSensor::new());
            log::line("exit: WMI connection released");
            if let Some((h, ..)) = ICON.get() {
                let _ = DestroyIcon(h);
            }
            log::line("exited");
            msg.wParam.0 as i32
        }
    }
}

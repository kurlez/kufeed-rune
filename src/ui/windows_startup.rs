//! Keep the opaque reader on Rune's GDI presenter on Windows. The default
//! automatic mode switches to DirectComposition/DX12 after the first paint.
use super::{App, AppState};
use rune::{CpuFirst, FrameOutcome};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

fn startup_log() -> Option<File> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("每日推荐");
    std::fs::create_dir_all(&dir).ok()?;
    File::create(dir.join("startup.log")).ok()
}

pub(super) fn run(app: App<AppState>, init: impl FnOnce() -> AppState + 'static) {
    rune::set_app_icon_resource(1);
    let mode = CpuFirst::Only;
    let app = app.cpu_first(mode);
    if super::headless_capture() {
        app.init(init).run();
        return;
    }

    // Log only startup milestones, not paths, account data, article text or
    // raw error messages. A missing or unwritable log must not prevent startup.
    let started = Instant::now();
    let mut log = startup_log();
    if let Some(f) = &mut log {
        let _ = writeln!(f, "windows renderer={:?}", mode.effective());
    }
    let mut init_log = log.as_ref().and_then(|f| f.try_clone().ok());
    let app = app.init(move || {
        let state = init();
        if let Some(f) = &mut init_log {
            let _ = writeln!(f, "{}ms state ready", started.elapsed().as_millis());
        }
        state
    });
    let mut skipped = 0u32;
    let app = app.on_frame_encoded(move |frame| {
        let Some(f) = &mut log else { return };
        let drawn = frame.outcome() == FrameOutcome::Drawn;
        if drawn || skipped < 3 {
            let _ = writeln!(
                f,
                "{}ms {:?} {:?} {:?}",
                started.elapsed().as_millis(),
                frame.outcome(),
                frame.exec_path(),
                frame.skipped()
            );
        }
        if drawn {
            log = None;
        } else {
            skipped = skipped.saturating_add(1u32);
        }
    });
    if let Err(error) = app.try_run() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let title = windows_sys::w!("每日推荐");
        let message: Vec<u16> = format!("无法显示阅读窗口。\n\n{error}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: Both strings are NUL-terminated and live through the call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title,
                MB_OK | MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}

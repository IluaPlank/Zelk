//! Служебная программа установщика. Окно мастера рисует Inno Setup.
//! Этот файл записывает настройки (`--apply`) и поднимает сервер (`--start`).

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--start") {
        if let Err(message) = run_autostart() {
            let _ = std::fs::write(std::env::temp_dir().join("zelk-autostart-error.txt"), &message);
            std::process::exit(1);
        }
        return;
    }
    let Some(path) = args.iter().position(|arg| arg == "--apply").and_then(|index| args.get(index + 1)) else {
        return;
    };
    let answer_path = Path::new(path);
    match setup::ops::apply_answers(answer_path) {
        Ok(None) => {}
        Ok(Some(note)) => tell(&note, MB_ICONWARNING),
        Err(message) => {
            tell(&message, MB_ICONERROR);
            std::process::exit(1);
        }
    }
}

const MB_ICONERROR: u32 = 0x0000_0010;
const MB_ICONWARNING: u32 = 0x0000_0030;

fn tell(message: &str, icon: u32) {
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = "Установка Zelk".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), icon);
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

fn run_autostart() -> Result<(), String> {
    let lang = i18n::system_lang();
    let dir = setup::model::active_dir().ok_or_else(|| i18n::t(lang, "setup.no-install"))?;
    let failed = |error: String| i18n::tf(lang, "setup.autostart-failed", &[("error", i18n::FluentValue::from(error))]);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| failed(error.to_string()))?;
    rt.block_on(setup::ops::start_all(lang, &dir)).map(|_| ()).map_err(failed)
}

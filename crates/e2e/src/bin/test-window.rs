//! A test app for the Windows end-to-end tests: one top-level window with an edit control,
//! driven through its stdin, one command per line:
//!
//! - `title <text>`: sets the window's caption (as an app does when its document changes);
//! - `close`: destroys the window and exits.
//!
//! With `--editor <app name>` it also behaves like a minimal Notepad: typing into it makes the
//! caption `*Untitled - <app name>`. The tests copy it under the name of the app they stand in
//! for (an excluded password manager, a Notepad stand-in): the watcher knows an app by its
//! executable's name. It closes itself after `--max-seconds` (default 3600) in any case.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    imp::main();
}

#[cfg(windows)]
mod imp {
    use std::io::BufRead;
    use std::sync::Mutex;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_COMMAND_LINE: u32 = WM_APP + 1;
    const EN_CHANGE: u32 = 0x0300;

    static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static EDITOR: Mutex<Option<String>> = Mutex::new(None);
    static EDITED: Mutex<bool> = Mutex::new(false);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn set_title(hwnd: HWND, t: &str) {
        let w = wide(t);
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_CREATE => {
                let class = wide("EDIT");
                let _ = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class.as_ptr()),
                    PCWSTR::null(),
                    WINDOW_STYLE(
                        (WS_CHILD | WS_VISIBLE | WS_VSCROLL).0
                            | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                    ),
                    0,
                    0,
                    600,
                    400,
                    Some(hwnd),
                    Some(HMENU(1 as _)),
                    None,
                    None,
                );
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Ok(edit) = GetDlgItem(Some(hwnd), 1) {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(edit));
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                if (wp.0 >> 16) as u32 == EN_CHANGE {
                    let editor = EDITOR.lock().unwrap().clone();
                    let mut edited = EDITED.lock().unwrap();
                    if let (Some(name), false) = (editor, *edited) {
                        *edited = true;
                        set_title(hwnd, &format!("*Untitled - {name}"));
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND_LINE => {
                let lines: Vec<String> = std::mem::take(&mut *PENDING.lock().unwrap());
                for line in lines {
                    if let Some(t) = line.strip_prefix("title ") {
                        set_title(hwnd, t);
                    } else if line.trim() == "close" {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let flag = |name: &str| {
            args.iter()
                .position(|a| a == name)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let editor = flag("--editor");
        let title = flag("--title").unwrap_or_else(|| match &editor {
            Some(name) => format!("Untitled - {name}"),
            None => "test window".into(),
        });
        let max_s: u64 = flag("--max-seconds")
            .and_then(|s| s.parse().ok())
            .unwrap_or(3600);
        *EDITOR.lock().unwrap() = editor;
        unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let class = wide("e2e test window");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: module.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((5 + 1) as _),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let wtitle = wide(&title);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class.as_ptr()),
                PCWSTR(wtitle.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                120,
                120,
                640,
                460,
                None,
                None,
                Some(module.into()),
                None,
            )
            .unwrap();
            println!("hwnd {}", hwnd.0 as isize);
            let raw = hwnd.0 as isize;
            std::thread::spawn(move || {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines() {
                    let Ok(line) = line else { break };
                    PENDING.lock().unwrap().push(line);
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_COMMAND_LINE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(max_s));
                PENDING.lock().unwrap().push("close".into());
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    WM_COMMAND_LINE,
                    WPARAM(0),
                    LPARAM(0),
                );
            });
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

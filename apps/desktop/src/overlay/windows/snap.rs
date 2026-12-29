use super::Display;
use iced::window::raw_window_handle::RawWindowHandle;
use std::ptr;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetWindowRect, IsZoomed, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
            WM_EXITSIZEMOVE, WM_MOVING, WM_NCDESTROY,
        },
    },
};

pub(crate) fn enable_player_snap(window: &dyn iced::Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // Iced runs this on the window's owning thread. No pointer to Rust state is retained.
    if unsafe { SetWindowSubclass(handle.hwnd.get() as HWND, Some(player_proc), 1, 0) } == 0 {
        eprintln!("Could not enable floating player corner snapping.");
    }
}

unsafe extern "system" fn player_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    moved: usize,
) -> LRESULT {
    // The per-window reference value is just a flag. Windows also sends
    // WM_EXITSIZEMOVE after a resize, which should never reposition the player.
    // SAFETY: all messages and the HWND come from the subclass chain on the UI thread.
    unsafe {
        match message {
            WM_MOVING if moved == 0 => {
                SetWindowSubclass(hwnd, Some(player_proc), id, 1);
            }
            WM_EXITSIZEMOVE if moved != 0 => {
                SetWindowSubclass(hwnd, Some(player_proc), id, 0);
                let mut rect = RECT::default();
                if IsZoomed(hwnd) == 0
                    && GetWindowRect(hwnd, &mut rect) != 0
                    && let Ok(display) = Display::for_window(hwnd)
                    && let Some((x, y)) = target(display, rect)
                {
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(player_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

fn target(display: Display, rect: RECT) -> Option<(i32, i32)> {
    let margin = display.scale(12);
    let reach = display.scale(48) as u32;
    let axis = |low: i32, high: i32, start: i32, end: i32| {
        let span = end.checked_sub(start)?;
        let first = low.checked_add(margin)?;
        let last = high.checked_sub(margin)?.checked_sub(span)?;
        if span <= 0 || last < first {
            return None;
        }
        let closest = if start.abs_diff(first) < start.abs_diff(last) {
            first
        } else {
            last
        };
        (start.abs_diff(closest) <= reach).then_some(closest)
    };
    let x = axis(display.left, display.right, rect.left, rect.right)?;
    let y = axis(display.top, display.bottom, rect.top, rect.bottom)?;
    ((x, y) != (rect.left, rect.top)).then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Display = Display {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
        dpi: 96,
    };

    fn player(x: i32, y: i32) -> RECT {
        RECT {
            left: x,
            top: y,
            right: x + 400,
            bottom: y + 225,
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop and creates a hidden test window"]
    fn native_move_snaps_on_release_and_resize_does_not() {
        use windows_sys::{
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SendMessageW, WM_ENTERSIZEMOVE, WS_POPUP,
            },
            core::w,
        };
        // SAFETY: the hidden window is owned by this thread, and the mutable RECT
        // remains valid for the entire synchronous WM_MOVING call.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Relay corner test"),
                WS_POPUP,
                0,
                0,
                300,
                180,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            assert!(!hwnd.is_null());
            let display = Display::for_window(hwnd).unwrap();
            let (x, y) = (display.left + 2, display.top + 2);
            assert_ne!(
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE
                ),
                0
            );
            assert_ne!(SetWindowSubclass(hwnd, Some(player_proc), 1, 0), 0);
            let mut rect = RECT::default();
            SendMessageW(hwnd, WM_ENTERSIZEMOVE, 0, 0);
            SendMessageW(hwnd, WM_EXITSIZEMOVE, 0, 0);
            assert_ne!(GetWindowRect(hwnd, &mut rect), 0);
            assert_eq!((rect.left, rect.top), (x, y));
            SendMessageW(hwnd, WM_ENTERSIZEMOVE, 0, 0);
            SendMessageW(hwnd, WM_MOVING, 0, (&raw mut rect) as LPARAM);
            assert_ne!(GetWindowRect(hwnd, &mut rect), 0);
            assert_eq!((rect.left, rect.top), (x, y));
            SendMessageW(hwnd, WM_EXITSIZEMOVE, 0, 0);
            assert_ne!(GetWindowRect(hwnd, &mut rect), 0);
            DestroyWindow(hwnd);
            assert_eq!(
                (rect.left, rect.top),
                (
                    display.left + display.scale(12),
                    display.top + display.scale(12)
                )
            );
            assert_eq!((rect.right - rect.left, rect.bottom - rect.top), (300, 180));
        }
    }

    #[test]
    fn all_corners_leave_room_for_the_taskbar_and_a_small_margin() {
        for (x, left) in [(0, 12), (1510, 1508)] {
            for (y, top) in [(4, 12), (820, 803)] {
                assert_eq!(target(WORK, player(x, y)), Some((left, top)));
                assert_eq!(target(WORK, player(left, top)), None);
            }
        }
    }

    #[test]
    fn both_edges_must_be_near_and_the_player_must_fit() {
        assert_eq!(target(WORK, player(0, 250)), None);
        assert_eq!(target(WORK, player(600, 0)), None);
        assert_eq!(target(WORK, player(61, 61)), None);
        assert_eq!(target(Display { right: 410, ..WORK }, player(0, 0)), None);
    }

    #[test]
    fn scaling_and_negative_monitor_positions_use_physical_pixels() {
        let monitor = Display {
            left: -1920,
            right: 0,
            top: -240,
            bottom: 800,
            dpi: 144,
        };
        assert_eq!(target(monitor, player(-1840, -160)), Some((-1902, -222)));
        assert_eq!(target(monitor, player(-410, 578)), Some((-418, 557)));
    }
}

//! Windows media controls for the custom title bar apps: the taskbar thumbnail
//! toolbar (previous / play-pause / next on the preview flyout) and the system
//! media transport controls (the media overlay with title and artist).
//!
//! The page reports its Media Session state through `set_media_state`; button
//! presses come back here and are dispatched into the page, where the injected
//! `media_session.js` replays them to the handlers the site itself registered.
//! Every native call is best-effort: a failure (older Windows, no taskbar
//! button) leaves playback untouched.

/// One page-reported media state, already bounded for the OS surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaState {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The page's `mediaSession.playbackState`: `playing`, `paused` or `none`.
    pub playback_state: String,
    pub has_previous: bool,
    pub has_next: bool,
}

impl MediaState {
    pub fn is_playing(&self) -> bool {
        is_playing(&self.playback_state)
    }

    pub fn has_track(&self) -> bool {
        !self.title.is_empty() || self.is_playing()
    }
}

/// Trim and cap remote-page text before it reaches OS metadata. Remote pages
/// can call this, so nothing unbounded or control-laden passes through.
pub fn sanitize_media_text(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn is_playing(playback_state: &str) -> bool {
    playback_state.eq_ignore_ascii_case("playing")
}

/// The Media Session action names the injected script understands.
pub fn media_action_name(action: &str) -> Option<&'static str> {
    match action {
        "play" => Some("play"),
        "pause" => Some("pause"),
        // The thumbnail play/pause button carries no direction; the page
        // resolves it against its own playback state.
        "toggle" => Some("toggle"),
        "previoustrack" => Some("previoustrack"),
        "nexttrack" => Some("nexttrack"),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::{media_action_name, MediaState};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use tauri::{AppHandle, Manager, WebviewWindow};
    use windows::core::{factory, HSTRING};
    use windows::Foundation::TypedEventHandler;
    use windows::Media::{
        MediaPlaybackAutoRepeatMode, MediaPlaybackStatus, MediaPlaybackType,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsDisplayUpdater,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::Win32::UI::Shell::{
        ITaskbarList3, TaskbarList, THUMBBUTTON, THUMBBUTTONMASK, THB_FLAGS,
        THB_ICON, THB_TOOLTIP, THBN_CLICKED, THBF_DISABLED, THBF_ENABLED,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, SetWindowLongPtrW, HICON, WNDPROC, WM_COMMAND,
        GWLP_WNDPROC,
    };

    pub const THUMB_PREVIOUS_ID: u32 = 1001;
    pub const THUMB_PLAY_PAUSE_ID: u32 = 1002;
    pub const THUMB_NEXT_ID: u32 = 1003;

    const MEDIA_ICON_SIZE: usize = 32;

    static SMTC: OnceLock<Mutex<Option<SystemMediaTransportControls>>> = OnceLock::new();
    static THUMB_INSTALLED: AtomicBool = AtomicBool::new(false);
    static THUMB_ADDED: AtomicBool = AtomicBool::new(false);
    static ORIGINAL_PROC: AtomicIsize = AtomicIsize::new(0);
    static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

    fn smtc_slot() -> &'static Mutex<Option<SystemMediaTransportControls>> {
        SMTC.get_or_init(|| Mutex::new(None))
    }

    /// Replay a transport action into the main window's page, where the
    /// injected script holds the site's own Media Session handlers.
    pub fn dispatch_action(app: &AppHandle, action: &str) {
        let Some(action) = media_action_name(action) else {
            return;
        };
        let Some(window) = app
            .get_webview_window("pake")
            .or_else(|| app.webview_windows().values().next().cloned())
        else {
            return;
        };
        let script = format!("window.__PAKE_MEDIA__?.handle({action:?});");
        let _ = window.eval(script);
    }

    fn button_action(button: SystemMediaTransportControlsButton) -> Option<&'static str> {
        match button {
            SystemMediaTransportControlsButton::Play => Some("play"),
            SystemMediaTransportControlsButton::Pause => Some("pause"),
            SystemMediaTransportControlsButton::Previous => Some("previoustrack"),
            SystemMediaTransportControlsButton::Next => Some("nexttrack"),
            _ => None,
        }
    }

    fn ensure_smtc(app: &AppHandle, hwnd: HWND) -> Option<SystemMediaTransportControls> {
        if let Ok(guard) = smtc_slot().lock() {
            if let Some(controls) = guard.as_ref() {
                return Some(controls.clone());
            }
        }
        let _ = APP_HANDLE.set(app.clone());
        // SAFETY: GetForWindow binds the controls to the live top-level window
        // Tauri handed us; the caller runs this on the window's own thread.
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()
            .ok()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd).ok()? };
        let _ = controls.SetIsEnabled(true);
        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsPreviousEnabled(true);
        let _ = controls.SetIsNextEnabled(true);
        let _ = controls.SetAutoRepeatMode(MediaPlaybackAutoRepeatMode::None);
        let handle = app.clone();
        // Annotate the handler so the closure's argument types are pinned:
        // without it the button enum cannot be inferred.
        let handler: TypedEventHandler<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        > = TypedEventHandler::new(
            move |_sender: windows_core::Ref<SystemMediaTransportControls>,
                  args: windows_core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>|
             -> windows_core::Result<()> {
                // Ref derefs to Option<T>, not T itself, so go through
                // as_ref() (also null-safe) before calling Button().
                if let Some(args) = args.as_ref() {
                    if let Ok(button) = args.Button() {
                        if let Some(action) = button_action(button) {
                            dispatch_action(&handle, action);
                        }
                    }
                }
                Ok(())
            },
        );
        let accepted = controls.ButtonPressed(&handler);
        if accepted.is_err() {
            return None;
        }
        if let Ok(mut guard) = smtc_slot().lock() {
            *guard = Some(controls.clone());
        }
        Some(controls)
    }

    fn update_smtc(controls: &SystemMediaTransportControls, state: &MediaState) {
        let _ = controls.SetPlaybackStatus(if state.is_playing() {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        });
        let _ = controls.SetIsPreviousEnabled(state.has_previous);
        let _ = controls.SetIsNextEnabled(state.has_next);
        if let Ok(updater) = controls.DisplayUpdater() {
            apply_updater(&updater, state);
        }
    }

    fn apply_updater(updater: &SystemMediaTransportControlsDisplayUpdater, state: &MediaState) {
        let _ = updater.SetType(MediaPlaybackType::Music);
        if let Ok(props) = updater.MusicProperties() {
            let _ = props.SetTitle(&HSTRING::from(state.title.as_str()));
            let _ = props.SetArtist(&HSTRING::from(state.artist.as_str()));
            let _ = props.SetAlbumTitle(&HSTRING::from(state.album.as_str()));
            let _ = props.SetAlbumArtist(&HSTRING::from(state.artist.as_str()));
        }
        let _ = updater.Update();
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Glyph {
        Previous,
        Play,
        Pause,
        Next,
    }

    impl Glyph {
        fn key(self) -> u8 {
            match self {
                Glyph::Previous => 0,
                Glyph::Play => 1,
                Glyph::Pause => 2,
                Glyph::Next => 3,
            }
        }
    }

    // One HICON per glyph for the process lifetime, never destroyed: the
    // thumbnail buttons are re-applied on every state change, and handing
    // the shell a destroyed handle made its icons vanish intermittently.
    // Handles are stored as addresses because HICON (*mut c_void) is not
    // Send; the cache mutex serializes access and handles are only handed
    // to the shell from the main-thread apply paths.
    static ICON_CACHE: OnceLock<Mutex<std::collections::HashMap<u8, usize>>> = OnceLock::new();
    static LAST_STATE: OnceLock<Mutex<Option<MediaState>>> = OnceLock::new();

    fn last_state_slot() -> &'static Mutex<Option<MediaState>> {
        LAST_STATE.get_or_init(|| Mutex::new(None))
    }

    fn cached_media_icon(glyph: Glyph) -> Option<HICON> {
        let cache = ICON_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(address) = guard.get(&glyph.key()) {
                return Some(HICON(*address as *mut core::ffi::c_void));
            }
        }
        let icon = create_media_hicon(glyph)?;
        if let Ok(mut guard) = cache.lock() {
            guard.insert(glyph.key(), icon.0 as usize);
        }
        Some(icon)
    }

    fn glyph_pixel(glyph: Glyph, x: usize, y: usize) -> bool {
        // 32x32 canvas. `half` is the triangle half-width on this row: 0 at
        // the top/bottom corners, widest at the vertical middle.
        if !(8..=23).contains(&y) {
            return matches!(glyph, Glyph::Pause) && ((10..=14).contains(&x) || (18..=22).contains(&x));
        }
        let half = (y - 8).min(23 - y);
        match glyph {
            // Right-pointing triangle, vertical edge at x=10, apex x=24.
            Glyph::Play => x >= 10 && x - 10 <= 2 * half && x <= 24,
            Glyph::Pause => (10..=14).contains(&x) || (18..=22).contains(&x),
            // Left-pointing triangle (apex x=11) after a 3px bar.
            Glyph::Previous => {
                (6..=8).contains(&x) || (x >= 25 - 2 * half && x <= 25 && x >= 11)
            }
            // Right-pointing triangle (apex x=21) before a 3px bar.
            Glyph::Next => (24..=26).contains(&x) || (x >= 7 && x - 7 <= 2 * half && x <= 21),
        }
    }

    fn create_media_hicon(glyph: Glyph) -> Option<HICON> {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            DIB_RGB_COLORS,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

        #[allow(non_upper_case_globals)]
        const size: usize = MEDIA_ICON_SIZE;
        let mut bgra = vec![0u8; size * size * 4];
        for y in 0..size {
            for x in 0..size {
                if glyph_pixel(glyph, x, y) {
                    let idx = (y * size + x) * 4;
                    bgra[idx] = 255;
                    bgra[idx + 1] = 255;
                    bgra[idx + 2] = 255;
                    bgra[idx + 3] = 255;
                }
            }
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: bgra.len() as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: unsafe { std::mem::zeroed() },
        };
        unsafe {
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let color_bmp = CreateDIBSection(
                std::ptr::null_mut(),
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if color_bmp.is_null() || bits.is_null() {
                if !color_bmp.is_null() {
                    DeleteObject(color_bmp);
                }
                return None;
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());
            let mask_bytes = [0u8; (size * size) / 8];
            let mask_bmp = CreateBitmap(
                size as i32,
                size as i32,
                1,
                1,
                mask_bytes.as_ptr() as *const core::ffi::c_void,
            );
            if mask_bmp.is_null() {
                DeleteObject(color_bmp);
                return None;
            }
            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let hicon = CreateIconIndirect(&info);
            DeleteObject(mask_bmp);
            DeleteObject(color_bmp);
            (!hicon.is_null()).then_some(HICON(hicon))
        }
    }

    fn tooltip(text: &str) -> [u16; 260] {
        let mut tip = [0u16; 260];
        for (index, unit) in text.encode_utf16().take(259).enumerate() {
            tip[index] = unit;
        }
        tip
    }

    fn thumb_button(id: u32, glyph: Glyph, tip_text: &str, enabled: bool) -> Option<THUMBBUTTON> {
        let icon = cached_media_icon(glyph)?;
        Some(THUMBBUTTON {
            dwMask: THUMBBUTTONMASK(THB_ICON.0 | THB_TOOLTIP.0 | THB_FLAGS.0),
            iId: id,
            iBitmap: 0,
            hIcon: icon,
            szTip: tooltip(tip_text),
            dwFlags: if enabled {
                THBF_ENABLED
            } else {
                THBF_DISABLED
            },
        })
    }

    fn thumb_buttons(state: &MediaState) -> Vec<THUMBBUTTON> {
        let mut buttons = Vec::new();
        if let Some(button) = thumb_button(
            THUMB_PREVIOUS_ID,
            Glyph::Previous,
            "Previous track",
            state.has_previous,
        ) {
            buttons.push(button);
        }
        let (glyph, label) = if state.is_playing() {
            (Glyph::Pause, "Pause")
        } else {
            (Glyph::Play, "Play")
        };
        if let Some(button) = thumb_button(THUMB_PLAY_PAUSE_ID, glyph, label, state.has_track()) {
            buttons.push(button);
        }
        if let Some(button) =
            thumb_button(THUMB_NEXT_ID, Glyph::Next, "Next track", state.has_next)
        {
            buttons.push(button);
        }
        buttons
    }

    unsafe extern "system" fn pake_window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_COMMAND {
            let code = (wparam.0 >> 16) as u32;
            let id = (wparam.0 & 0xffff) as u32;
            if code == THBN_CLICKED {
                let action = match id {
                    THUMB_PREVIOUS_ID => Some("previoustrack"),
                    THUMB_PLAY_PAUSE_ID => Some("toggle"),
                    THUMB_NEXT_ID => Some("nexttrack"),
                    _ => None,
                };
                if let Some(action) = action {
                    if let Some(app) = APP_HANDLE.get() {
                        if action == "toggle" {
                            dispatch_action(app, "toggle");
                        } else {
                            dispatch_action(app, action);
                        }
                    }
                }
            }
        }
        let original = ORIGINAL_PROC.load(Ordering::SeqCst);
        if original == 0 {
            // SAFETY: no previous procedure recorded yet (subclass is being
            // installed); the default procedure owns this message.
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let proc: WNDPROC = unsafe { std::mem::transmute(original as usize) };
        match proc {
            Some(inner) => unsafe { CallWindowProcW(Some(inner), hwnd, msg, wparam, lparam) },
            None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn ensure_thumb_subclass(hwnd: HWND) {
        if THUMB_INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        // SAFETY: wndproc subclassing on the window's own thread (the caller
        // dispatches here). The previous procedure is stored before any
        // message can arrive through the new one, and the new procedure only
        // intercepts our own thumbnail command codes.
        let previous = unsafe {
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, pake_window_proc as *const () as isize)
        };
        if previous == 0 {
            THUMB_INSTALLED.store(false, Ordering::SeqCst);
            return;
        }
        ORIGINAL_PROC.store(previous, Ordering::SeqCst);
    }

    fn taskbar_list() -> Option<ITaskbarList3> {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        let taskbar: ITaskbarList3 =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()? };
        // SAFETY: HrInit initializes the taskbar list object just created;
        // it takes no pointers and is safe on a live COM object.
        if unsafe { taskbar.HrInit() }.is_err() {
            return None;
        }
        Some(taskbar)
    }

    /// Apply one page-reported state to both OS surfaces. Runs on the main
    /// thread so the window subclass and COM calls stay on their apartment.
    pub fn set_media_state(window: &WebviewWindow, state: MediaState) {
        let window = window.clone();
        let app = window.app_handle().clone();
        let dispatched = app.clone().run_on_main_thread(move || {
            let Ok(raw_hwnd) = window.hwnd() else {
                return;
            };
            let hwnd = HWND(raw_hwnd.0);
            let _ = APP_HANDLE.set(app.clone());
            if let Ok(mut slot) = last_state_slot().lock() {
                *slot = Some(state.clone());
            }
            ensure_thumb_subclass(hwnd);
            if let Some(controls) = ensure_smtc(&app, hwnd) {
                update_smtc(&controls, &state);
            }
            apply_thumbbar(hwnd, &state);
        });
        let _ = dispatched;
    }

    fn apply_thumbbar(hwnd: HWND, state: &MediaState) {
        let Some(taskbar) = taskbar_list() else {
            return;
        };
        let buttons = thumb_buttons(state);
        if buttons.is_empty() {
            return;
        }
        let result = if THUMB_ADDED.load(Ordering::SeqCst) {
            unsafe { taskbar.ThumbBarUpdateButtons(hwnd, &buttons) }
        } else {
            let added = unsafe { taskbar.ThumbBarAddButtons(hwnd, &buttons) };
            if added.is_ok() {
                THUMB_ADDED.store(true, Ordering::SeqCst);
            }
            added
        };
        if result.is_err() {
            // Explorer may have dropped the buttons (restart, re-creation);
            // re-add instead of trusting THUMB_ADDED.
            if unsafe { taskbar.ThumbBarAddButtons(hwnd, &buttons) }.is_ok() {
                THUMB_ADDED.store(true, Ordering::SeqCst);
            } else {
                THUMB_ADDED.store(false, Ordering::SeqCst);
            }
        }
    }

    /// Re-apply the last reported state to both surfaces. Called when the
    /// main window gains focus: the taskbar thumbnail buttons are not
    /// guaranteed to survive Explorer restarts or window recreation, and
    /// the page only re-sends on state changes.
    pub fn reapply_thumb_buttons(app: &AppHandle) {
        let state = last_state_slot()
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let Some(state) = state else {
            return;
        };
        let window = app
            .get_webview_window("pake")
            .or_else(|| app.webview_windows().values().next().cloned());
        let Some(window) = window else {
            return;
        };
        let app = app.clone();
        let _ = app.clone().run_on_main_thread(move || {
            let Ok(raw_hwnd) = window.hwnd() else {
                return;
            };
            let hwnd = HWND(raw_hwnd.0);
            ensure_thumb_subclass(hwnd);
            if let Some(controls) = ensure_smtc(&app, hwnd) {
                update_smtc(&controls, &state);
            }
            apply_thumbbar(hwnd, &state);
        });
    }
}

#[cfg(target_os = "windows")]
pub use windows_impl::{reapply_thumb_buttons, set_media_state};

#[cfg(not(target_os = "windows"))]
pub fn set_media_state(_window: &tauri::WebviewWindow, _state: MediaState) {}

#[cfg(not(target_os = "windows"))]
pub fn reapply_thumb_buttons(_app: &tauri::AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_trims_caps_and_strips_controls() {
        let long = format!("  {}  ", "a".repeat(500));
        let cleaned = sanitize_media_text(&long);
        assert_eq!(cleaned.chars().count(), 200);
        assert_eq!(sanitize_media_text("a\u{0007}b\tc"), "abc");
        assert_eq!(sanitize_media_text("  Title  "), "Title");
    }

    #[test]
    fn playing_only_for_playing_state() {
        assert!(is_playing("playing"));
        assert!(is_playing("PLAYING"));
        assert!(!is_playing("paused"));
        assert!(!is_playing("none"));
        assert!(!is_playing(""));
    }

    #[test]
    fn media_actions_are_the_transport_set() {
        assert_eq!(media_action_name("play"), Some("play"));
        assert_eq!(media_action_name("pause"), Some("pause"));
        assert_eq!(media_action_name("previoustrack"), Some("previoustrack"));
        assert_eq!(media_action_name("nexttrack"), Some("nexttrack"));
        assert_eq!(media_action_name("toggle"), Some("toggle"));
        assert_eq!(media_action_name("seekbackward"), None);
        assert_eq!(media_action_name(""), None);
    }

    #[test]
    fn trackless_paused_state_reports_no_track() {
        let state = MediaState {
            title: String::new(),
            playback_state: "paused".into(),
            ..Default::default()
        };
        assert!(!state.has_track());
        assert!(MediaState {
            title: "Song".into(),
            ..state.clone()
        }
        .has_track());
    }
}

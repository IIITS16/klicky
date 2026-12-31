//! Modeless native Win32 disclosure dialog using standard controls only.
use std::cell::RefCell;

use ::windows::core::{w, PCWSTR};
use ::windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use ::windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetDC, GetDeviceCaps, GetStockObject, GetSysColor,
    GetSysColorBrush, ReleaseDC, SelectObject, SetBkMode, SetTextColor, UpdateWindow,
    COLOR_BTNFACE, COLOR_WINDOWTEXT, DEFAULT_GUI_FONT, FW_SEMIBOLD, HBRUSH, HDC, HFONT, HGDIOBJ,
    LOGFONTW, LOGPIXELSY, TRANSPARENT,
};
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use ::windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use anyhow::Result;

use super::{wide, Controller};
use crate::windows::notice::{PRIVACY_POLICY_URL, SECURITY_POLICY_URL};

const CLASS_NAME: PCWSTR = w!("Klicky.InputNotice.v1");
const ID_SECURITY_POLICY: i32 = 1001;
const ID_PRIVACY_POLICY: i32 = 1002;
const ID_ENABLE: i32 = 1003;
const ID_CANCEL: i32 = IDCANCEL.0;
// winuser.h static-control style flags (omitted from enabled windows-rs feature set).
const SS_LEFT_STYLE: u32 = 0x0000_0000;
const SS_NOPREFIX_STYLE: u32 = 0x0000_0080;

pub(super) const NOTICE_HEADING: &str = "Global keyboard input notice";
pub(super) const NOTICE_BODY: &str = concat!(
    "Windows gives classic desktop apps default access to passive Raw Input ",
    "without showing an OS permission prompt. Klicky displays this one-time ",
    "notice before enabling keyboard listening.\r\n\r\n",
    "How Klicky uses keyboard input:\r\n",
    "- Uses passive Raw Input in your interactive user session (no administrator ",
    "elevation, no kernel driver, and it does not block or change your typing).\r\n",
    "- Global key-down events are inherently sensitive, including while typing ",
    "passwords or other sensitive text. Klicky discards key events immediately ",
    "after selecting a sound.\r\n",
    "- Capture stays disabled while your desktop is locked, disconnected, ",
    "suspended, or paused.\r\n\r\n",
    "Privacy and network behavior:\r\n",
    "- Normal playback stores no typed text, logs no key names, does not access ",
    "the microphone, and makes no network requests.\r\n",
    "- Update checks run only when you request them and contact GitHub over HTTPS ",
    "without sending keyboard events or settings. GitHub receives your IP address ",
    "and a Klicky update-check user agent.\r\n",
    "- Microsoft Store packages are signed through Store delivery; standalone ",
    "Windows EXE/ZIP downloads are unsigned."
);

struct DialogState {
    controller: Controller,
    status_hwnd: HWND,
    enable_hwnd: HWND,
    cancel_hwnd: HWND,
    paused_launch: bool,
    saving: bool,
    error: Option<String>,
    body_font: Option<HFONT>,
    heading_font: Option<HFONT>,
    closed: bool,
}

impl Drop for DialogState {
    fn drop(&mut self) {
        if let Some(font) = self.body_font.take() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
        if let Some(font) = self.heading_font.take() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

pub(super) struct NoticeDialog {
    hwnd: HWND,
    state: Box<RefCell<DialogState>>,
}

impl NoticeDialog {
    pub fn show(
        controller: Controller,
        paused_launch: bool,
        saving: bool,
        error: Option<String>,
    ) -> Result<Self> {
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(notice_proc),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            let err = ::windows::core::Error::from_thread();
            if err.code() != ::windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(err.into());
            }
        }

        let dpi = primary_dpi();
        let width = scale(640, dpi);
        let margin = scale(20, dpi);
        let content_width = width - margin * 2;
        let heading_h = scale(28, dpi);
        let body_h = scale(290, dpi);
        let status_h = scale(52, dpi);
        let link_h = scale(30, dpi);
        let action_h = scale(34, dpi);
        let gap = scale(12, dpi);
        let client_h = margin
            + heading_h
            + gap
            + body_h
            + gap
            + status_h
            + gap
            + link_h
            + gap
            + action_h
            + margin;

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: client_h,
        };
        unsafe {
            AdjustWindowRectEx(&mut rect, style, false, WINDOW_EX_STYLE::default())?;
        }
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        let (x, y) = centered_origin(win_w, win_h);

        let title = wide("Klicky - Global Keyboard Input Notice");
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS_NAME,
                PCWSTR(title.as_ptr()),
                style,
                x,
                y,
                win_w,
                win_h,
                None,
                None,
                Some(instance),
                None,
            )?
        };

        let (heading_font, body_font) = create_fonts(dpi);
        let gui_font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
        let use_body = body_font.map_or(gui_font, |f| HGDIOBJ(f.0));
        let use_heading = heading_font.map_or(use_body, |f| HGDIOBJ(f.0));

        let heading = create_child(
            hwnd,
            instance,
            w!("STATIC"),
            NOTICE_HEADING,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_LEFT_STYLE | SS_NOPREFIX_STYLE),
            margin,
            margin,
            content_width,
            heading_h,
            0,
            use_heading,
        )?;
        let _ = heading;

        let body_y = margin + heading_h + gap;
        let body = create_child(
            hwnd,
            instance,
            w!("STATIC"),
            NOTICE_BODY,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_LEFT_STYLE | SS_NOPREFIX_STYLE),
            margin,
            body_y,
            content_width,
            body_h,
            0,
            use_body,
        )?;
        let _ = body;

        // Recompute body height dynamically from measured wrapped text so high DPI
        // or large system fonts never clip lines.
        let measured_body_h =
            measure_wrapped_height(hwnd, use_body, NOTICE_BODY, content_width, body_h);
        let (status_y, link_y, action_y, final_client_h) = if measured_body_h > body_h {
            let status_y = body_y + measured_body_h + gap;
            let link_y = status_y + status_h + gap;
            let action_y = link_y + link_h + gap;
            let final_h = action_y + action_h + margin;
            unsafe {
                let _ = SetWindowPos(
                    body,
                    None,
                    margin,
                    body_y,
                    content_width,
                    measured_body_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            (status_y, link_y, action_y, final_h)
        } else {
            let status_y = body_y + body_h + gap;
            let link_y = status_y + status_h + gap;
            let action_y = link_y + link_h + gap;
            (status_y, link_y, action_y, client_h)
        };

        if final_client_h != client_h {
            let mut resized = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: final_client_h,
            };
            if unsafe { AdjustWindowRectEx(&mut resized, style, false, WINDOW_EX_STYLE::default()) }
                .is_ok()
            {
                let rw = resized.right - resized.left;
                let rh = resized.bottom - resized.top;
                let (rx, ry) = centered_origin(rw, rh);
                unsafe {
                    let _ = SetWindowPos(hwnd, None, rx, ry, rw, rh, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
        }

        let status_hwnd = create_child(
            hwnd,
            instance,
            w!("STATIC"),
            &status_text(paused_launch, saving, error.as_deref()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SS_LEFT_STYLE | SS_NOPREFIX_STYLE),
            margin,
            status_y,
            content_width,
            status_h,
            0,
            use_body,
        )?;

        let link_w = scale(180, dpi);
        create_child(
            hwnd,
            instance,
            w!("BUTTON"),
            "Open &Security Policy",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            margin,
            link_y,
            link_w,
            link_h,
            ID_SECURITY_POLICY,
            use_body,
        )?;
        create_child(
            hwnd,
            instance,
            w!("BUTTON"),
            "Open &Privacy Policy",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            margin + link_w + scale(10, dpi),
            link_y,
            link_w,
            link_h,
            ID_PRIVACY_POLICY,
            use_body,
        )?;

        let enable_label = if paused_launch {
            "&Acknowledge (stay paused)"
        } else {
            "&Enable keyboard sounds"
        };
        let enable_w = scale(220, dpi);
        let cancel_w = scale(190, dpi);
        let cancel_x = width - margin - cancel_w;
        let enable_x = cancel_x - scale(10, dpi) - enable_w;
        let enable_hwnd = create_child(
            hwnd,
            instance,
            w!("BUTTON"),
            enable_label,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            enable_x,
            action_y,
            enable_w,
            action_h,
            ID_ENABLE,
            use_body,
        )?;
        let cancel_hwnd = create_child(
            hwnd,
            instance,
            w!("BUTTON"),
            "&Quit without enabling",
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            cancel_x,
            action_y,
            cancel_w,
            action_h,
            ID_CANCEL,
            use_body,
        )?;
        if saving {
            unsafe {
                let _ = EnableWindow(enable_hwnd, false);
            }
        }

        let state = Box::new(RefCell::new(DialogState {
            controller,
            status_hwnd,
            enable_hwnd,
            cancel_hwnd,
            paused_launch,
            saving,
            error,
            body_font,
            heading_font,
            closed: false,
        }));
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&*state as *const RefCell<DialogState>) as isize,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = UpdateWindow(hwnd);
            let _ = SetForegroundWindow(hwnd);
            // Safe default focus prevents accidental keypresses from enabling capture.
            let _ = SetFocus(Some(cancel_hwnd));
        }

        Ok(Self { hwnd, state })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_closed(&self) -> bool {
        self.state.borrow().closed
    }

    pub fn bring_to_front(&self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn update(&self, saving: bool, error: Option<String>) {
        let mut state = self.state.borrow_mut();
        if state.saving == saving && state.error == error {
            return;
        }
        state.saving = saving;
        state.error = error;
        let text = wide(&status_text(
            state.paused_launch,
            state.saving,
            state.error.as_deref(),
        ));
        unsafe {
            let _ = SetWindowTextW(state.status_hwnd, PCWSTR(text.as_ptr()));
            let _ = EnableWindow(state.enable_hwnd, !state.saving);
            if !state.saving && state.error.is_some() {
                let _ = SetFocus(Some(state.cancel_hwnd));
            }
        }
    }
}

impl Drop for NoticeDialog {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn status_text(paused_launch: bool, saving: bool, error: Option<&str>) -> String {
    if saving {
        return "Saving acknowledgement...".to_owned();
    }
    if let Some(error) = error {
        return format!("Could not proceed: {error}");
    }
    if paused_launch {
        return "Klicky was started paused. Acknowledging saves your consent and keeps playback paused until you choose Resume."
            .to_owned();
    }
    "Raw Input remains unregistered until you enable keyboard sounds.".to_owned()
}

fn open_policy(url: &str) -> Result<()> {
    let url = wide(url);
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(url.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut launch) }?;
    Ok(())
}

unsafe extern "system" fn notice_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if pointer == 0 {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state = &*(pointer as *const RefCell<DialogState>);
    match message {
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut _);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
            let brush: HBRUSH = GetSysColorBrush(COLOR_BTNFACE);
            return LRESULT(brush.0 as isize);
        }
        WM_CLOSE => {
            let mut guard = state.borrow_mut();
            guard.closed = true;
            guard.controller.request_stop();
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            let notify = ((wparam.0 >> 16) & 0xffff) as u32;
            if notify == BN_CLICKED {
                match id {
                    ID_SECURITY_POLICY => {
                        if let Err(error) = open_policy(SECURITY_POLICY_URL) {
                            set_local_status(
                                state,
                                &format!("Could not open Security Policy: {error}"),
                            );
                        }
                        return LRESULT(0);
                    }
                    ID_PRIVACY_POLICY => {
                        if let Err(error) = open_policy(PRIVACY_POLICY_URL) {
                            set_local_status(
                                state,
                                &format!("Could not open Privacy Policy: {error}"),
                            );
                        }
                        return LRESULT(0);
                    }
                    ID_ENABLE => {
                        let mut guard = state.borrow_mut();
                        if !guard.saving {
                            guard.saving = true;
                            guard.error = None;
                            let text = wide("Saving acknowledgement...");
                            let _ = SetWindowTextW(guard.status_hwnd, PCWSTR(text.as_ptr()));
                            let _ = EnableWindow(guard.enable_hwnd, false);
                            guard.controller.request_notice_acknowledge();
                        }
                        return LRESULT(0);
                    }
                    ID_CANCEL => {
                        let mut guard = state.borrow_mut();
                        guard.closed = true;
                        guard.controller.request_stop();
                        return LRESULT(0);
                    }
                    _ => (),
                }
            }
        }
        WM_DESTROY => {
            state.borrow_mut().closed = true;
            return LRESULT(0);
        }
        _ => (),
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

fn set_local_status(state: &RefCell<DialogState>, message: &str) {
    let guard = state.borrow();
    let text = wide(message);
    unsafe {
        let _ = SetWindowTextW(guard.status_hwnd, PCWSTR(text.as_ptr()));
    }
}

#[allow(clippy::too_many_arguments)]
fn create_child(
    parent: HWND,
    instance: HINSTANCE,
    class: PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: i32,
    font: HGDIOBJ,
) -> Result<HWND> {
    let text = wide(text);
    let child = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            PCWSTR(text.as_ptr()),
            style,
            x,
            y,
            width,
            height,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            Some(instance),
            None,
        )?
    };
    unsafe {
        SendMessageW(
            child,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
    }
    Ok(child)
}

fn primary_dpi() -> i32 {
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return 96;
        }
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY);
        let _ = ReleaseDC(None, dc);
        if dpi > 0 {
            dpi
        } else {
            96
        }
    }
}

fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

fn centered_origin(width: i32, height: i32) -> (i32, i32) {
    let mut work = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok {
        return (CW_USEDEFAULT, CW_USEDEFAULT);
    }
    let x = work.left + ((work.right - work.left - width) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - height) / 2).max(0);
    (x, y)
}

fn create_fonts(dpi: i32) -> (Option<HFONT>, Option<HFONT>) {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if !ok {
        return (None, None);
    }
    let mut body = metrics.lfMessageFont;
    // lfMessageFont from SPI_GETNONCLIENTMETRICS is sized for 96 DPI or system DPI;
    // keep its height at least 12px scaled to the current DC DPI.
    let min_height = -scale(12, dpi);
    if body.lfHeight > min_height && body.lfHeight < 0 {
        body.lfHeight = min_height;
    }
    let mut heading: LOGFONTW = body;
    heading.lfWeight = FW_SEMIBOLD.0 as i32;
    heading.lfHeight = if body.lfHeight < 0 {
        body.lfHeight * 5 / 4
    } else {
        scale(18, dpi)
    };
    unsafe {
        let heading_font = CreateFontIndirectW(&heading);
        let body_font = CreateFontIndirectW(&body);
        (
            (!heading_font.is_invalid()).then_some(heading_font),
            (!body_font.is_invalid()).then_some(body_font),
        )
    }
}

fn measure_wrapped_height(hwnd: HWND, font: HGDIOBJ, text: &str, width: i32, fallback: i32) -> i32 {
    use ::windows::Win32::Graphics::Gdi::{DrawTextW, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK};
    unsafe {
        let dc = GetDC(Some(hwnd));
        if dc.is_invalid() {
            return fallback;
        }
        let previous = SelectObject(dc, font);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: 0,
        };
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let height = DrawTextW(
            dc,
            &mut units,
            &mut rect,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
        let _ = ReleaseDC(Some(hwnd), dc);
        if height > 0 {
            (rect.bottom - rect.top).max(fallback)
        } else {
            fallback
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_wording_matches_security_model_and_has_no_false_claims() {
        let text = NOTICE_BODY.to_lowercase();
        assert!(text.contains("raw input"));
        assert!(
            text.contains("no os permission prompt")
                || text.contains("without showing an os permission prompt")
        );
        assert!(text.contains("passwords"));
        assert!(text.contains("no typed text"));
        assert!(text.contains("no key names"));
        assert!(text.contains("microphone"));
        assert!(text.contains("no network requests"));
        assert!(text.contains("unsigned"));
        assert!(text.contains("github"));
        assert!(SECURITY_POLICY_URL.starts_with("https://"));
        assert!(PRIVACY_POLICY_URL.starts_with("https://"));
    }

    #[test]
    fn status_text_explains_paused_launch_and_saving_and_errors() {
        assert!(
            status_text(true, false, None).contains("remains paused")
                || status_text(true, false, None).contains("keeps playback paused")
        );
        assert!(status_text(false, false, None).contains("unregistered"));
        assert!(status_text(true, true, None).contains("Saving"));
        assert!(status_text(false, false, Some("disk full")).contains("disk full"));
    }
}

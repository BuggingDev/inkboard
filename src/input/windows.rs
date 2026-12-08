// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows Ink (`WM_POINTER`) helpers.
//!
//! winit already turns pen reports into touch events with pressure. This
//! module adds what winit drops:
//!
//! * [`pen_info`]: tilt, barrel button, eraser and inverted flags of a pen
//!   pointer (`GetPointerPenInfo`);
//! * [`pointer_kind`]: whether a pointer id is a pen, touch, mouse or
//!   touchpad (`GetPointerType`), used for palm rejection;
//! * [`configure_window`]: turns off Windows' pen gestures and visual
//!   feedback for our window - press-and-hold right click (it delays and
//!   eats the start of short strokes), tap/double-tap/barrel visualization
//!   and flicks. Uses `SetWindowFeedbackSetting` for each pen feedback type
//!   and the `MicrosoftTabletPenServiceProperty` window property.
//!
//! XP-Pen note: pressure only reaches `WM_POINTER` when "Windows Ink" is
//! enabled in the XP-Pen driver (Pen settings). With Windows Ink off the
//! driver uses WinTab and the pen behaves like a mouse.

#![cfg(target_os = "windows")]

/// What kind of device a Windows pointer id belongs to.
use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    Pen,
    Touch,
    Mouse,
    Touchpad,
    Other,
}

/// Pen state from `GetPointerPenInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WinPenInfo {
    /// 0..1 (Windows reports 0..1024).
    pub pressure: Option<f32>,
    /// Degrees (x, y), -90..90.
    pub tilt: Option<(f32, f32)>,
    pub barrel: bool,
    pub eraser: bool,
    pub inverted: bool,
    pub in_contact: bool,
}

pub fn pointer_kind(pointer_id: u32) -> Option<PointerKind> {
    use windows_sys::Win32::UI::Input::Pointer::GetPointerType;
    let mut ty = 0i32;
    let ok = unsafe { GetPointerType(pointer_id, &mut ty) };
    if ok == 0 {
        return None;
    }
    Some(match ty {
        2 => PointerKind::Touch,
        3 => PointerKind::Pen,
        4 => PointerKind::Mouse,
        5 => PointerKind::Touchpad,
        _ => PointerKind::Other,
    })
}

pub fn pen_info(pointer_id: u32) -> Option<WinPenInfo> {
    use windows_sys::Win32::UI::Input::Pointer::{GetPointerPenInfo, POINTER_PEN_INFO};
    if pointer_kind(pointer_id) != Some(PointerKind::Pen) {
        return None;
    }
    // SAFETY: POINTER_PEN_INFO is plain old data; zero is a valid value.
    let mut info: POINTER_PEN_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid out pointer.
    if unsafe { GetPointerPenInfo(pointer_id, &mut info) } == 0 {
        return None;
    }
    Some(decode_pen_info(&info))
}

fn decode_pen_info(info: &windows_sys::Win32::UI::Input::Pointer::POINTER_PEN_INFO) -> WinPenInfo {
    decode_pen_fields(info.penMask, info.penFlags, info.pointerInfo.pointerFlags, info.pressure, info.tiltX, info.tiltY)
}

/// Decode the raw `POINTER_PEN_INFO` fields (pure, testable).
fn decode_pen_fields(mask: u32, flags: u32, pointer_flags: u32, pressure: u32, tilt_x: i32, tilt_y: i32) -> WinPenInfo {
    const PEN_FLAG_BARREL: u32 = 0x1;
    const PEN_FLAG_INVERTED: u32 = 0x2;
    const PEN_FLAG_ERASER: u32 = 0x4;
    const PEN_MASK_PRESSURE: u32 = 0x1;
    const PEN_MASK_TILT_X: u32 = 0x4;
    const PEN_MASK_TILT_Y: u32 = 0x8;
    const POINTER_FLAG_INCONTACT: u32 = 0x4;
    let mut out = WinPenInfo {
        barrel: flags & PEN_FLAG_BARREL != 0,
        inverted: flags & PEN_FLAG_INVERTED != 0,
        eraser: flags & PEN_FLAG_ERASER != 0,
        in_contact: pointer_flags & POINTER_FLAG_INCONTACT != 0,
        ..Default::default()
    };
    if mask & PEN_MASK_PRESSURE != 0 {
        out.pressure = Some((pressure as f32 / 1024.0).clamp(0.0, 1.0));
    }
    if mask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y) == (PEN_MASK_TILT_X | PEN_MASK_TILT_Y) {
        out.tilt = Some((tilt_x.clamp(-90, 90) as f32, tilt_y.clamp(-90, 90) as f32));
    }
    out
}

/// Disable press-and-hold, flicks and pen feedback visuals for `hwnd`.
///
/// Every step is attempted; failures are collected into the error string.
pub fn configure_window(hwnd: isize) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{HANDLE, HWND};
    use windows_sys::Win32::System::DataExchange::GlobalAddAtomW;
    use windows_sys::Win32::UI::Controls::{
        SetWindowFeedbackSetting, FEEDBACK_GESTURE_PRESSANDTAP, FEEDBACK_PEN_BARRELVISUALIZATION,
        FEEDBACK_PEN_DOUBLETAP, FEEDBACK_PEN_PRESSANDHOLD, FEEDBACK_PEN_RIGHTTAP, FEEDBACK_PEN_TAP,
        FEEDBACK_TOUCH_DOUBLETAP, FEEDBACK_TOUCH_PRESSANDHOLD, FEEDBACK_TOUCH_RIGHTTAP, FEEDBACK_TOUCH_TAP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SetPropW;

    if hwnd == 0 {
        return Err("geçersiz pencere".into());
    }
    let hwnd = hwnd as HWND;
    let mut errors = Vec::new();

    let disabled: i32 = 0; // BOOL FALSE
    for feedback in [
        FEEDBACK_PEN_BARRELVISUALIZATION,
        FEEDBACK_PEN_TAP,
        FEEDBACK_PEN_DOUBLETAP,
        FEEDBACK_PEN_PRESSANDHOLD,
        FEEDBACK_PEN_RIGHTTAP,
        FEEDBACK_TOUCH_TAP,
        FEEDBACK_TOUCH_DOUBLETAP,
        FEEDBACK_TOUCH_PRESSANDHOLD,
        FEEDBACK_TOUCH_RIGHTTAP,
        FEEDBACK_GESTURE_PRESSANDTAP,
    ] {
        // SAFETY: `hwnd` is our live top-level window; the configuration
        // pointer refers to a BOOL that outlives the call.
        let ok = unsafe {
            SetWindowFeedbackSetting(
                hwnd,
                feedback,
                0,
                std::mem::size_of::<i32>() as u32,
                (&disabled as *const i32).cast(),
            )
        };
        if ok == 0 {
            errors.push(format!("feedback {feedback}"));
        }
    }

    // Legacy Tablet PC property, still honoured by Windows Ink.
    const TABLET_DISABLE_PRESSANDHOLD: usize = 0x0000_0001;
    const TABLET_DISABLE_PENTAPFEEDBACK: usize = 0x0000_0008;
    const TABLET_DISABLE_PENBARRELFEEDBACK: usize = 0x0000_0010;
    const TABLET_DISABLE_FLICKS: usize = 0x0001_0000;
    const TABLET_DISABLE_FLICKFALLBACKKEYS: usize = 0x0010_0000;
    let flags = TABLET_DISABLE_PRESSANDHOLD
        | TABLET_DISABLE_PENTAPFEEDBACK
        | TABLET_DISABLE_PENBARRELFEEDBACK
        | TABLET_DISABLE_FLICKS
        | TABLET_DISABLE_FLICKFALLBACKKEYS;
    let name: Vec<u16> = "MicrosoftTabletPenServiceProperty".encode_utf16().chain(Some(0)).collect();
    // SAFETY: `name` is a NUL-terminated UTF-16 string alive for both calls.
    let atom = unsafe { GlobalAddAtomW(name.as_ptr()) };
    if atom == 0 {
        errors.push("GlobalAddAtomW".into());
    }
    // SAFETY: as above; the property value is an integer smuggled in a
    // HANDLE, as the Tablet PC API defines it.
    if unsafe { SetPropW(hwnd, name.as_ptr(), flags as HANDLE) } == 0 {
        errors.push("SetPropW".into());
    }

    if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
}

/// Coalesced pen reports of `pointer_id` that Windows still holds, oldest
/// first (at most `max`).
pub fn pen_history(pointer_id: u32, max: usize) -> Vec<WinPenInfo> {
    use windows_sys::Win32::UI::Input::Pointer::{GetPointerPenInfoHistory, POINTER_PEN_INFO};
    if max == 0 || pointer_kind(pointer_id) != Some(PointerKind::Pen) {
        return Vec::new();
    }
    let mut count = 0u32;
    // SAFETY: a null buffer asks for the entry count only.
    if unsafe { GetPointerPenInfoHistory(pointer_id, &mut count, std::ptr::null_mut()) } == 0 || count == 0 {
        return Vec::new();
    }
    let count = (count as usize).min(max.max(1)).min(256);
    // SAFETY: POINTER_PEN_INFO is plain old data; zero is a valid value.
    let mut buf: Vec<POINTER_PEN_INFO> = vec![unsafe { std::mem::zeroed() }; count];
    let mut n = count as u32;
    // SAFETY: `buf` has room for `n` entries.
    if unsafe { GetPointerPenInfoHistory(pointer_id, &mut n, buf.as_mut_ptr()) } == 0 {
        return Vec::new();
    }
    buf.truncate((n as usize).min(count));
    // The API returns the newest entry first.
    buf.iter().rev().map(decode_pen_info).collect()
}

/// Product names of the pen digitizers Windows knows (e.g. the XP-Pen
/// tablet when Windows Ink is enabled).
pub fn pen_devices() -> Vec<String> {
    use windows_sys::Win32::UI::Controls::{
        POINTER_DEVICE_INFO, POINTER_DEVICE_TYPE_EXTERNAL_PEN, POINTER_DEVICE_TYPE_INTEGRATED_PEN,
    };
    use windows_sys::Win32::UI::Input::Pointer::GetPointerDevices;
    let mut count = 0u32;
    // SAFETY: a null buffer asks for the device count only.
    if unsafe { GetPointerDevices(&mut count, std::ptr::null_mut()) } == 0 || count == 0 {
        return Vec::new();
    }
    let count = (count as usize).min(64);
    let mut buf: Vec<POINTER_DEVICE_INFO> = (0..count).map(|_| POINTER_DEVICE_INFO::default()).collect();
    let mut n = count as u32;
    // SAFETY: `buf` has room for `n` entries.
    if unsafe { GetPointerDevices(&mut n, buf.as_mut_ptr()) } == 0 {
        return Vec::new();
    }
    let mut names: Vec<String> = buf
        .iter()
        .take((n as usize).min(count))
        .filter(|d| {
            d.pointerDeviceType == POINTER_DEVICE_TYPE_EXTERNAL_PEN
                || d.pointerDeviceType == POINTER_DEVICE_TYPE_INTEGRATED_PEN
        })
        .map(|d| {
            let len = d.productString.iter().position(|&c| c == 0).unwrap_or(d.productString.len());
            String::from_utf16_lossy(&d.productString[..len]).trim().to_string()
        })
        .map(|s| if s.is_empty() { tr("Kalem tableti").to_string() } else { s })
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_pointer_ids() {
        assert_eq!(pointer_kind(0xFFFF_FFF0), None);
        assert_eq!(pen_info(0xFFFF_FFF0), None);
        assert!(pen_history(0xFFFF_FFF0, 8).is_empty());
    }

    #[test]
    fn pen_devices_does_not_panic() {
        let _ = pen_devices();
    }

    #[test]
    fn decode_flags() {
        let p = decode_pen_fields(0x1 | 0x4 | 0x8, 0x1 | 0x4, 0x4, 512, 30, -20);
        assert!(p.barrel && p.eraser && !p.inverted && p.in_contact);
        assert_eq!(p.pressure, Some(0.5));
        assert_eq!(p.tilt, Some((30.0, -20.0)));
        let q = decode_pen_fields(0, 0, 0, 900, 0, 0);
        assert_eq!(q.pressure, None);
        assert_eq!(q.tilt, None);
        assert!(!q.in_contact);
    }

    #[test]
    fn configure_rejects_null() {
        assert!(configure_window(0).is_err());
    }
}

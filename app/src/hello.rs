//! Windows Hello: fingerprint, face or PIN instead of typing the app
//! password. Windows asks the person and only says yes or no; the vault key
//! itself stays in a file Windows protects for this user.

#[cfg(windows)]
pub fn available() -> bool {
    use windows::Security::Credentials::UI::{UserConsentVerifier, UserConsentVerifierAvailability};
    UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|op| op.get())
        .map(|a| a == UserConsentVerifierAvailability::Available)
        .unwrap_or(false)
}

/// The main window of this program (a visible top-level window of this process).
#[cfg(windows)]
fn own_window() -> Option<isize> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 {
            *(found as *mut isize) = hwnd as isize;
            return 0; // stop
        }
        1
    }
    let mut found: isize = 0;
    unsafe {
        EnumWindows(Some(each), &mut found as *mut isize as LPARAM);
    }
    (found != 0).then_some(found)
}

/// Shows Windows' own prompt in front of Shellport's window and waits for the
/// answer (call it off the UI thread). Without a window handle Windows opens
/// the prompt behind other windows, so it is tied to ours and brought forward.
#[cfg(windows)]
pub fn verify(message: &str) -> bool {
    use windows::core::{factory, HSTRING};
    use windows::Foundation::IAsyncOperation;
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    let text = HSTRING::from(message);
    if let Some(h) = own_window() {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(h as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_RESTORE);
            windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(h as _);
        }
        let asked = (|| -> windows::core::Result<UserConsentVerificationResult> {
            let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            let op: IAsyncOperation<UserConsentVerificationResult> = unsafe { interop.RequestVerificationForWindowAsync(HWND(h as _), &text)? };
            op.get()
        })();
        if let Ok(r) = asked {
            return r == UserConsentVerificationResult::Verified;
        }
    }
    // no window found, or the window form is not there: the plain way
    UserConsentVerifier::RequestVerificationAsync(&text)
        .and_then(|op| op.get())
        .map(|r| r == UserConsentVerificationResult::Verified)
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub fn available() -> bool {
    false
}

#[cfg(not(windows))]
pub fn verify(_message: &str) -> bool {
    false
}

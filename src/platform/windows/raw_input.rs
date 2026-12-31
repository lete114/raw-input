use std::{ffi::c_void, mem::size_of};

use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError, HWND},
        UI::{
            Input::{
                GetRegisteredRawInputDevices, RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RIDEV_REMOVE,
                RegisterRawInputDevices,
            },
            WindowsAndMessaging::{GetClassNameW, IsWindow},
        },
    },
    core::Error as WindowsError,
};

use crate::keyboard_raw_input::{KeyboardRawInputConflict, RawInputError};

const USAGE_PAGE_GENERIC: u16 = 0x01;
const USAGE_KEYBOARD: u16 = 0x06;

pub(crate) fn query_keyboard_raw_input_conflict()
-> Result<Option<KeyboardRawInputConflict>, RawInputError> {
    let Some(device) = registered_devices()?.into_iter().find(is_keyboard_device) else {
        return Ok(None);
    };

    let hwnd = device.hwndTarget;
    Ok(Some(KeyboardRawInputConflict {
        hwnd: hwnd.0 as usize,
        class_name: class_name(hwnd),
    }))
}

pub(crate) struct Guard {
    registrations: Vec<SavedRegistration>,
}

impl Guard {
    pub(crate) fn release() -> Result<Self, RawInputError> {
        let registrations: Vec<_> = registered_devices()?
            .into_iter()
            .filter(is_keyboard_device)
            .map(SavedRegistration::from)
            .collect();

        if registrations.is_empty() {
            return Ok(Self {
                registrations: Vec::new(),
            });
        }

        let removal = RAWINPUTDEVICE {
            usUsagePage: USAGE_PAGE_GENERIC,
            usUsage: USAGE_KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        };
        register_devices(&[removal], "remove keyboard Raw Input")?;

        Ok(Self { registrations })
    }
}

impl Guard {
    pub(crate) fn restore(&mut self) -> Result<(), RawInputError> {
        let mut first_error = None;

        for registration in self.registrations.drain(..) {
            let hwnd = raw_hwnd(registration.hwnd);
            if registration.hwnd != 0 && !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                let error = RawInputError::RestoreFailed {
                    hwnd: registration.hwnd,
                    message: "the target window no longer exists".to_string(),
                };
                if first_error.is_none() {
                    first_error = Some(error);
                }
                continue;
            }

            let device = registration.to_device();
            if let Err(error) = register_devices(&[device], "restore keyboard Raw Input") {
                let error = RawInputError::RestoreFailed {
                    hwnd: registration.hwnd,
                    message: error.to_string(),
                };
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }

        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            log::error!("{error}");
        }
    }
}

struct SavedRegistration {
    usage_page: u16,
    usage: u16,
    flags: RAWINPUTDEVICE_FLAGS,
    hwnd: usize,
}

impl From<RAWINPUTDEVICE> for SavedRegistration {
    fn from(device: RAWINPUTDEVICE) -> Self {
        Self {
            usage_page: device.usUsagePage,
            usage: device.usUsage,
            flags: device.dwFlags,
            hwnd: device.hwndTarget.0 as usize,
        }
    }
}

impl SavedRegistration {
    fn to_device(&self) -> RAWINPUTDEVICE {
        RAWINPUTDEVICE {
            usUsagePage: self.usage_page,
            usUsage: self.usage,
            dwFlags: self.flags,
            hwndTarget: raw_hwnd(self.hwnd),
        }
    }
}

fn is_keyboard_device(device: &RAWINPUTDEVICE) -> bool {
    device.usUsagePage == USAGE_PAGE_GENERIC && device.usUsage == USAGE_KEYBOARD
}

fn raw_hwnd(value: usize) -> HWND {
    HWND(value as *mut c_void)
}

fn class_name(hwnd: HWND) -> Option<String> {
    if hwnd.0.is_null() {
        return None;
    }

    let mut buffer = [0u16; 256];
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return None;
    }

    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

fn registered_devices() -> Result<Vec<RAWINPUTDEVICE>, RawInputError> {
    let device_size = size_of::<RAWINPUTDEVICE>() as u32;

    for _ in 0..4 {
        let mut count = 0u32;
        let result = unsafe { GetRegisteredRawInputDevices(None, &mut count, device_size) };
        if result == u32::MAX {
            return Err(query_error("get registered Raw Input device count"));
        }
        if count == 0 {
            return Ok(Vec::new());
        }

        let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
        let mut actual = count;
        let result = unsafe {
            GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut actual, device_size)
        };

        if result != u32::MAX {
            devices.truncate(actual as usize);
            return Ok(devices);
        }

        let error = unsafe { GetLastError() };
        if error != ERROR_INSUFFICIENT_BUFFER {
            return Err(query_error("get registered Raw Input devices"));
        }

        // A registration changed between the two calls. Retry with the size
        // requested by Windows, guarding against a nonsensical zero size.
        if actual == 0 {
            return Err(RawInputError::QueryFailed(
                "Windows requested an empty device buffer".to_string(),
            ));
        }
    }

    Err(RawInputError::QueryFailed(
        "the Raw Input registration list kept changing while being read".to_string(),
    ))
}

fn query_error(context: &str) -> RawInputError {
    RawInputError::QueryFailed(format!("{context}: {}", WindowsError::from_thread()))
}

fn register_devices(devices: &[RAWINPUTDEVICE], context: &str) -> Result<(), RawInputError> {
    unsafe {
        RegisterRawInputDevices(devices, size_of::<RAWINPUTDEVICE>() as u32)
            .map_err(|error| RawInputError::RegisterFailed(format!("{context}: {error}")))
    }
}

pub(crate) fn warn_on_keyboard_raw_input_conflict(context: &str) {
    match query_keyboard_raw_input_conflict() {
        Ok(Some(conflict)) => {
            log::warn!(
                "{context}: {conflict}; WH_KEYBOARD_LL events can be suppressed while its target window is in the foreground. Use raw_input::KeyboardRawInputGuard::release() to opt in to temporarily removing keyboard Raw Input, or disable device-level keyboard events in the component that registered them when they are not needed."
            );
        }
        Ok(None) => {}
        Err(error) => {
            log::warn!("{context}: could not check keyboard Raw Input status: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{mem::size_of, ptr::null_mut, sync::Once};

    use serial_test::serial;
    use windows::{
        Win32::{
            Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM},
            System::LibraryLoader::GetModuleHandleW,
            UI::{
                Input::{
                    GetRegisteredRawInputDevices, RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS,
                    RIDEV_INPUTSINK, RIDEV_REMOVE, RegisterRawInputDevices,
                },
                WindowsAndMessaging::{
                    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassW,
                    WNDCLASSW,
                },
            },
        },
        core::w,
    };

    use super::*;
    use crate::keyboard_raw_input::{
        KeyboardRawInputGuard, RawInputError, keyboard_raw_input_conflict,
    };

    const TEST_CLASS_NAME: &str = "RawInputGuardTestWindow";
    const USAGE_MOUSE: u16 = 0x02;

    static REGISTER_TEST_CLASS: Once = Once::new();

    unsafe extern "system" fn test_window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    struct TestWindow(HWND);

    impl TestWindow {
        fn new() -> Self {
            unsafe {
                REGISTER_TEST_CLASS.call_once(|| {
                    let instance = GetModuleHandleW(None).expect("module handle");
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(test_window_proc),
                        hInstance: instance.into(),
                        lpszClassName: w!("RawInputGuardTestWindow"),
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                });

                let instance = GetModuleHandleW(None).expect("module handle");
                let hwnd = CreateWindowExW(
                    Default::default(),
                    w!("RawInputGuardTestWindow"),
                    w!("Raw Input Guard Test"),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    Some(instance.into()),
                    None,
                )
                .expect("create message-only test window");

                Self(hwnd)
            }
        }

        fn hwnd(&self) -> HWND {
            self.0
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    struct Cleanup;

    impl Cleanup {
        fn new() -> Self {
            remove_registrations();
            Self
        }
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            remove_registrations();
        }
    }

    fn remove_registrations() {
        let _ = register(USAGE_MOUSE, HWND::default(), RIDEV_REMOVE);
        let _ = register(USAGE_KEYBOARD, HWND::default(), RIDEV_REMOVE);
    }

    fn register(usage: u16, hwnd: HWND, flags: RAWINPUTDEVICE_FLAGS) -> windows::core::Result<()> {
        let devices = [RAWINPUTDEVICE {
            usUsagePage: USAGE_PAGE_GENERIC,
            usUsage: usage,
            dwFlags: flags,
            hwndTarget: hwnd,
        }];

        unsafe {
            RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32)?;
        }

        Ok(())
    }

    fn registered_devices() -> Vec<RAWINPUTDEVICE> {
        let mut count = 0u32;
        let size = size_of::<RAWINPUTDEVICE>() as u32;

        unsafe {
            let result = GetRegisteredRawInputDevices(None, &mut count, size);
            assert_ne!(result, u32::MAX, "query device count: {:?}", GetLastError());
            if count == 0 {
                return Vec::new();
            }

            let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
            let mut actual = count;
            let result =
                GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut actual, size);
            assert_ne!(result, u32::MAX, "query devices: {:?}", GetLastError());
            devices.truncate(actual as usize);
            devices
        }
    }

    fn keyboard_registrations() -> Vec<RAWINPUTDEVICE> {
        registered_devices()
            .into_iter()
            .filter(is_keyboard_device)
            .collect()
    }

    fn register_test_keyboard(window: &TestWindow) -> windows::core::Result<()> {
        register(USAGE_KEYBOARD, window.hwnd(), RIDEV_INPUTSINK)
    }

    #[test]
    #[serial]
    fn no_keyboard_registration_reports_no_conflict() {
        let _cleanup = Cleanup::new();

        assert_eq!(keyboard_raw_input_conflict().expect("query conflict"), None);
    }

    #[test]
    #[serial]
    fn detects_keyboard_registration_with_target_and_class_name() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let conflict = keyboard_raw_input_conflict()
            .expect("query conflict")
            .expect("keyboard conflict");

        assert_eq!(conflict.hwnd, window.hwnd().0 as usize);
        assert_eq!(conflict.class_name.as_deref(), Some(TEST_CLASS_NAME));
    }

    #[test]
    #[serial]
    fn release_removes_keyboard_registration_and_drop_restores_it() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let guard = KeyboardRawInputGuard::release().expect("release keyboard Raw Input");
        assert!(
            keyboard_registrations().is_empty(),
            "release must remove keyboard Raw Input"
        );

        drop(guard);

        let registrations = keyboard_registrations();
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].hwndTarget, window.hwnd());
        assert_eq!(registrations[0].dwFlags, RIDEV_INPUTSINK);
    }

    #[test]
    #[serial]
    fn explicit_restore_restores_keyboard_registration_immediately() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let guard = KeyboardRawInputGuard::release().expect("release keyboard Raw Input");
        assert!(keyboard_registrations().is_empty());

        guard.restore().expect("restore keyboard Raw Input");

        let registrations = keyboard_registrations();
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].hwndTarget, window.hwnd());
        assert_eq!(registrations[0].dwFlags, RIDEV_INPUTSINK);
    }

    #[test]
    #[serial]
    fn explicit_restore_reports_destroyed_target() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        let target = window.hwnd().0 as usize;
        register_test_keyboard(&window).expect("register keyboard");

        let guard = KeyboardRawInputGuard::release().expect("release keyboard Raw Input");
        drop(window);

        let error = guard.restore().expect_err("destroyed target must fail");
        assert!(
            matches!(error, RawInputError::RestoreFailed { hwnd, .. } if hwnd == target),
            "unexpected error: {error}"
        );
        assert!(keyboard_registrations().is_empty());
    }

    #[test]
    #[serial]
    fn release_is_idempotent_without_keyboard_registration() {
        let _cleanup = Cleanup::new();

        let first = KeyboardRawInputGuard::release().expect("first release");
        let second = KeyboardRawInputGuard::release().expect("second release");

        assert!(keyboard_registrations().is_empty());
        drop(second);
        drop(first);
        assert!(keyboard_registrations().is_empty());
    }

    #[test]
    #[serial]
    fn repeated_release_does_not_remove_later_registrations_twice() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let first = KeyboardRawInputGuard::release().expect("first release");
        let second = KeyboardRawInputGuard::release().expect("second release");

        drop(second);
        assert!(
            keyboard_registrations().is_empty(),
            "empty guard must not restore anything"
        );

        drop(first);
        assert_eq!(
            keyboard_registrations().len(),
            1,
            "first guard must restore the snapshot once"
        );
    }

    #[test]
    #[serial]
    fn guard_preserves_mouse_registration() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register(USAGE_MOUSE, window.hwnd(), RIDEV_INPUTSINK).expect("register mouse");
        register_test_keyboard(&window).expect("register keyboard");

        let guard = KeyboardRawInputGuard::release().expect("release keyboard Raw Input");

        let devices = registered_devices();
        assert!(devices.iter().any(|device| {
            device.usUsagePage == USAGE_PAGE_GENERIC && device.usUsage == USAGE_MOUSE
        }));
        assert!(keyboard_registrations().is_empty());

        drop(guard);
    }

    #[test]
    #[serial]
    fn drop_does_not_restore_to_destroyed_window() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let guard = KeyboardRawInputGuard::release().expect("release keyboard Raw Input");
        drop(window);

        drop(guard);

        assert!(
            keyboard_registrations().is_empty(),
            "a destroyed target must not linger in the Raw Input registry"
        );
    }

    #[test]
    #[serial]
    fn querying_twice_is_safe() {
        let _cleanup = Cleanup::new();
        let window = TestWindow::new();
        register_test_keyboard(&window).expect("register keyboard");

        let first = keyboard_raw_input_conflict().expect("first query");
        let second = keyboard_raw_input_conflict().expect("second query");

        assert_eq!(first, second);
        assert!(first.is_some());
    }

    #[test]
    #[serial]
    fn hwnd_zero_is_reported_as_raw_value() {
        let _cleanup = Cleanup::new();
        register(
            USAGE_KEYBOARD,
            HWND(null_mut()),
            RAWINPUTDEVICE_FLAGS::default(),
        )
        .expect("register keyboard without a target window");

        let conflict = keyboard_raw_input_conflict()
            .expect("query conflict")
            .expect("keyboard conflict");

        assert_eq!(conflict.hwnd, 0);
        assert_eq!(conflict.class_name, None);
    }
}

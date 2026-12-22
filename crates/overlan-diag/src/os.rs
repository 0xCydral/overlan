//! The name of the operating system, as reports show it.

/// `Windows 10.0.26300`, or the system's name elsewhere.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn os_version() -> String {
    #[repr(C)]
    struct VersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        text: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut VersionInfo) -> i32;
    }
    let mut info = VersionInfo {
        size: u32::try_from(std::mem::size_of::<VersionInfo>()).unwrap_or(0),
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        text: [0; 128],
    };
    // SAFETY: fills the structure it is given, whose size it is told.
    if unsafe { RtlGetVersion(&raw mut info) } == 0 {
        format!("Windows {}.{}.{}", info.major, info.minor, info.build)
    } else {
        "Windows".to_owned()
    }
}

#[cfg(not(windows))]
pub fn os_version() -> String {
    std::env::consts::OS.to_owned()
}

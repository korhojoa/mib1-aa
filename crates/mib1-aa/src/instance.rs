//! Atomic process registration for direct USB modes. No shared PID files.

#[must_use]
pub fn uses_usb(mode: &str) -> bool {
    matches!(
        mode,
        "--usb" | "--aoa" | "--project" | "--serve" | "--bridge"
    )
}

#[cfg(target_os = "nto")]
pub struct Registration(core::ptr::NonNull<qnx_msg::NameAttach>);

#[cfg(target_os = "nto")]
impl Registration {
    pub fn acquire() -> std::io::Result<Self> {
        // SAFETY: static NUL-terminated local name; null dispatch requests
        // allocation by QNX. Kernel registration is atomic across processes.
        let handle = unsafe {
            qnx_msg::name_attach(core::ptr::null_mut(), c"org.korho.mib1-aa-usb".as_ptr(), 0)
        };
        core::ptr::NonNull::new(handle)
            .map(Self)
            .ok_or_else(std::io::Error::last_os_error)
    }
}

#[cfg(target_os = "nto")]
impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: this process holds the successful attachment exactly once.
        unsafe { qnx_msg::name_detach(self.0.as_ptr(), 0) };
    }
}

/// Exercise the real QNX registration/duplicate/release contract without USB.
#[cfg(target_os = "nto")]
pub fn selftest() -> std::io::Result<()> {
    let first = Registration::acquire()?;
    if Registration::acquire().is_ok() {
        return Err(std::io::Error::other(
            "duplicate USB registration succeeded",
        ));
    }
    drop(first);
    drop(Registration::acquire()?);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_direct_usb_commands_require_process_registration() {
        for mode in ["--usb", "--aoa", "--project", "--serve", "--bridge"] {
            assert!(super::uses_usb(mode));
        }
        for mode in [
            "--selftest",
            "--hu-tcp",
            "--phone",
            "--dump-sdr",
            "--policy",
            "",
        ] {
            assert!(!super::uses_usb(mode));
        }
    }
}

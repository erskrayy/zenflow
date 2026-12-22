//! Narrow NVML boundary: device zero, core offset only, no voltage/memory controls.
use std::path::Path;

fn library_path() -> Result<std::path::PathBuf, String> {
    let path = [
        "/usr/lib/libnvidia-ml.so.1",
        "/usr/lib/x86_64-linux-gnu/libnvidia-ml.so.1",
        "/usr/lib/aarch64-linux-gnu/libnvidia-ml.so.1",
        "/usr/lib64/libnvidia-ml.so.1",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists())
    .ok_or("System NVML library unavailable")?;
    // Never load a caller-selected library into a privileged process.
    super::gpu::trusted_executable(Path::new(path))
}

// Static musl cannot dlopen the host driver. Use the fixed system interpreter
// and embedded code, not a script from the project or the caller's PATH.
#[cfg(target_env = "musl")]
mod backend {
    use super::super::gpu::{bounded_output, trusted_executable};
    use std::{path::Path, process::Command, time::Duration};

    fn request(offset: Option<i32>) -> Result<i32, String> {
        let library = super::library_path()?;
        let mut command = Command::new(trusted_executable(Path::new("/usr/bin/python3"))?);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .args(["-I", "-S", "-c", include_str!("nvml_bridge.py")])
            .arg(library);
        if let Some(value) = offset {
            command.arg(value.to_string());
        }
        let result = bounded_output(&mut command, Duration::from_secs(3))?;
        if !result.status.success() {
            return Err(format!(
                "NVML: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            ));
        }
        String::from_utf8_lossy(&result.stdout)
            .trim()
            .parse()
            .map_err(|_| "NVML: неверное значение частоты".into())
    }

    pub fn core_offset() -> Result<i32, String> {
        request(None)
    }

    pub fn set_core_offset(offset: i32) -> Result<(), String> {
        if !(0..=30).contains(&offset) {
            return Err("GPU core offset must be 0..30 MHz".into());
        }
        request(Some(offset)).map(|_| ())
    }
}

pub use backend::{core_offset, set_core_offset};

#[cfg(not(target_env = "musl"))]
mod backend {
    use std::ffi::{CStr, c_void};

    type Device = *mut c_void;
    type Shutdown = unsafe extern "C" fn() -> u32;
    type GetOffset = unsafe extern "C" fn(Device, *mut i32) -> u32;
    type SetOffset = unsafe extern "C" fn(Device, i32) -> u32;

    struct Nvml {
        library: *mut c_void,
        device: Device,
        shutdown: Shutdown,
        get: GetOffset,
        set: SetOffset,
    }

    fn check(code: u32) -> Result<(), String> {
        if code == 0 {
            Ok(())
        } else {
            Err(format!(
                "NVML returned error {code}; offset support/permissions required"
            ))
        }
    }

    impl Nvml {
        fn open() -> Result<Self, String> {
            let path = super::library_path()?;
            let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|e| e.to_string())?;
            // SAFETY: trusted absolute library path and RTLD_NOW; every ABI below is
            // NVIDIA's documented NVML C ABI, with the library kept alive until Drop.
            unsafe {
                let library = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if library.is_null() {
                    return Err("Cannot load system NVML library".into());
                }
                let load = |name: &CStr| -> Result<*mut c_void, String> {
                    let ptr = libc::dlsym(library, name.as_ptr());
                    if ptr.is_null() {
                        Err(format!("NVML API unavailable: {}", name.to_string_lossy()))
                    } else {
                        Ok(ptr)
                    }
                };
                let result = (|| {
                    let init: unsafe extern "C" fn() -> u32 =
                        std::mem::transmute(load(c"nvmlInit_v2")?);
                    let shutdown: Shutdown = std::mem::transmute(load(c"nvmlShutdown")?);
                    let get_device: unsafe extern "C" fn(u32, *mut Device) -> u32 =
                        std::mem::transmute(load(c"nvmlDeviceGetHandleByIndex_v2")?);
                    let get: GetOffset = std::mem::transmute(load(c"nvmlDeviceGetGpcClkVfOffset")?);
                    let set: SetOffset = std::mem::transmute(load(c"nvmlDeviceSetGpcClkVfOffset")?);
                    check(init())?;
                    let mut device = std::ptr::null_mut();
                    if let Err(error) = check(get_device(0, &mut device)) {
                        shutdown();
                        return Err(error);
                    }
                    Ok(Self {
                        library,
                        device,
                        shutdown,
                        get,
                        set,
                    })
                })();
                if result.is_err() {
                    libc::dlclose(library);
                }
                result
            }
        }

        fn offset(&self) -> Result<i32, String> {
            let mut value = 0;
            // SAFETY: live initialized NVML device and valid output pointer.
            check(unsafe { (self.get)(self.device, &mut value) })?;
            Ok(value)
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            // SAFETY: close in reverse order; no symbols escape this object.
            unsafe {
                (self.shutdown)();
                libc::dlclose(self.library);
            }
        }
    }

    pub fn core_offset() -> Result<i32, String> {
        Nvml::open()?.offset()
    }

    pub fn set_core_offset(offset: i32) -> Result<(), String> {
        if !(0..=30).contains(&offset) {
            return Err("GPU core offset must be 0..30 MHz".into());
        }
        let nvml = Nvml::open()?;
        // SAFETY: live NVML device; value bounded above and validated before writes.
        check(unsafe { (nvml.set)(nvml.device, offset) })?;
        let actual = nvml.offset();
        if actual.as_ref().ok() != Some(&offset) {
            // Best-effort stock reset if the driver accepted the write but failed verification.
            // SAFETY: same live device and setter, zero restores the factory offset.
            let reset = unsafe { (nvml.set)(nvml.device, 0) };
            return Err(format!(
                "GPU core offset verification failed: {actual:?}; stock reset status {reset}"
            ));
        }
        Ok(())
    }
}

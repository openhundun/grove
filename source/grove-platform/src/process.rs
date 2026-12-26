//! Read the executable name for a live macOS process without launching a helper.
use std::ffi::c_void;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::path::PathBuf;

#[link(name = "proc")]
unsafe extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    fn proc_name(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32;
}

pub fn process_name(pid: u32) -> io::Result<String> {
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid process ID"))?;
    let mut path = [0_u8; 4096];
    // SAFETY: libproc writes at most the supplied length into this owned byte buffer.
    let length = unsafe { proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if length > 0 {
        let end = path.iter().position(|byte| *byte == 0).unwrap_or(path.len());
        if let Ok(path) = std::str::from_utf8(&path[..end])
            && let Some(name) = Path::new(path).file_name().and_then(|name| name.to_str()).filter(|name| !name.is_empty())
        {
            return Ok(name.to_owned());
        }
    }
    let mut name = [0_u8; 256];
    // SAFETY: the process name is copied into this buffer within the provided bound.
    let length = unsafe { proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    if length <= 0 {
        return Err(io::Error::last_os_error());
    }
    let end = name.iter().position(|byte| *byte == 0).unwrap_or(name.len());
    let name = String::from_utf8_lossy(&name[..end]).into_owned();
    if name.is_empty() {
        Err(io::Error::new(io::ErrorKind::NotFound, "process has no executable name"))
    } else {
        Ok(name)
    }
}

/// Read a live macOS process's current working directory via `PROC_PIDVNODEPATHINFO`.
pub fn process_cwd(pid: u32) -> io::Result<PathBuf> {
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid process ID"))?;
    // PROC_PIDVNODEPATHINFO is 2352 bytes; pvi_cdir.vip_path sits at offset 152 with length 1024.
    let mut info = [0_u8; 2352];
    // SAFETY: libproc writes the fixed-size vnode path info into this owned byte buffer.
    let length = unsafe { proc_pidinfo(pid, 9, 0, info.as_mut_ptr().cast(), info.len() as i32) };
    if length <= 0 {
        return Err(io::Error::last_os_error());
    }
    let path = &info[152..152 + 1024];
    let end = path.iter().position(|byte| *byte == 0).unwrap_or(path.len());
    if end == 0 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "process has no working directory"));
    }
    Ok(PathBuf::from(<std::ffi::OsString as OsStringExt>::from_vec(path[..end].to_vec())))
}

#[cfg(test)]
mod tests {
    use super::process_cwd;

    #[test]
    fn process_cwd_matches_current_dir() {
        let expected = std::env::current_dir().expect("current dir").canonicalize().expect("canonical current dir");
        let actual = process_cwd(std::process::id()).expect("process cwd").canonicalize().expect("canonical process cwd");
        assert_eq!(actual, expected);
    }
}

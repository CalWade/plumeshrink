use std::{
    ffi::{CStr, CString, OsStr},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

extern "C" {
    fn plume_image(path: *const i8, kind: *mut i8, size: usize, values: *mut u64) -> i32;
    fn plume_metadata(src: *const i8, dst: *const i8) -> i32;
    fn plume_publish(src: *const i8, dst: *const i8, swap: i32) -> i32;
    fn plume_trash(path: *const i8, location: *mut i8, length: usize) -> i32;
    fn plume_preview(path: *const i8, output: *const i8, edge: usize) -> i32;
    fn plume_awake() -> u32;
    fn plume_release(id: u32);
    fn plume_physical_memory() -> u64;
    fn plume_open_image(path: *const i8) -> *mut libc::c_void;
    fn plume_close_image(source: *mut libc::c_void);
    fn plume_auxiliary(source: *mut libc::c_void) -> i32;
    fn plume_png_frame(
        source: *mut libc::c_void,
        index: usize,
        dst: *const i8,
        duration: *mut u32,
    ) -> i32;
}

fn path_arg(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

fn checked(errno: i32) -> io::Result<()> {
    if errno == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(errno))
    }
}

pub fn metadata(source: &Path, target: &Path) -> io::Result<()> {
    let (source, target) = (path_arg(source)?, path_arg(target)?);
    checked(unsafe { plume_metadata(source.as_ptr(), target.as_ptr()) })
}

pub fn publish(source: &Path, target: &Path, swap: bool) -> io::Result<()> {
    let (source, target) = (path_arg(source)?, path_arg(target)?);
    checked(unsafe { plume_publish(source.as_ptr(), target.as_ptr(), i32::from(swap)) })
}

pub fn trash(path: &Path) -> io::Result<Option<PathBuf>> {
    let mut location = [0; libc::PATH_MAX as usize];
    checked(unsafe {
        plume_trash(
            path_arg(path)?.as_ptr(),
            location.as_mut_ptr(),
            location.len(),
        )
    })?;
    let location = unsafe { CStr::from_ptr(location.as_ptr()) }.to_bytes();
    Ok((!location.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(location))))
}

pub fn preview(path: &Path, output: &Path, edge: usize) -> io::Result<()> {
    checked(unsafe { plume_preview(path_arg(path)?.as_ptr(), path_arg(output)?.as_ptr(), edge) })
}

#[derive(Debug)]
pub struct Image {
    pub kind: String,
    pub frames: u64,
    pub width: u64,
    pub height: u64,
    pub alpha: bool,
    pub depth: u64,
    pub repetitions: u64,
    pub orientation: u64,
    pub cmyk: bool,
    pub grayscale: bool,
}

impl Image {
    pub fn display_size(&self) -> (u64, u64) {
        if (5..=8).contains(&self.orientation) {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

pub fn image(path: &Path) -> Option<Image> {
    let path = path_arg(path).ok()?;
    let mut kind = [0i8; 160];
    let mut values = [0u64; 9];
    if unsafe {
        plume_image(
            path.as_ptr(),
            kind.as_mut_ptr(),
            kind.len(),
            values.as_mut_ptr(),
        )
    } == 0
    {
        return None;
    }
    Some(Image {
        kind: unsafe { CStr::from_ptr(kind.as_ptr()) }
            .to_str()
            .ok()?
            .to_owned(),
        frames: values[0],
        width: values[1],
        height: values[2],
        alpha: values[3] != 0,
        depth: values[4],
        repetitions: values[5],
        orientation: values[6],
        cmyk: values[7] != 0,
        grayscale: values[8] != 0,
    })
}

pub struct ImageSource(std::ptr::NonNull<libc::c_void>);
impl ImageSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        std::ptr::NonNull::new(unsafe { plume_open_image(path_arg(path)?.as_ptr()) })
            .map(Self)
            .ok_or_else(|| io::Error::other("imageDecode"))
    }
    pub fn auxiliary_protection(&self) -> Option<&'static str> {
        match unsafe { plume_auxiliary(self.0.as_ptr()) } {
            2 => Some("photoGainMap"),
            1 => Some("auxiliary"),
            _ => None,
        }
    }
    pub fn frame(&self, index: usize, dest: &Path) -> io::Result<u32> {
        let mut duration = 100;
        checked(unsafe {
            plume_png_frame(
                self.0.as_ptr(),
                index,
                path_arg(dest)?.as_ptr(),
                &mut duration,
            )
        })?;
        Ok(duration)
    }
}
impl Drop for ImageSource {
    fn drop(&mut self) {
        unsafe { plume_close_image(self.0.as_ptr()) }
    }
}

pub struct Awake(u32);
impl Awake {
    pub fn new() -> Self {
        Self(unsafe { plume_awake() })
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { plume_release(self.0) };
    }
}
pub fn physical_memory() -> u64 {
    unsafe { plume_physical_memory() }
}

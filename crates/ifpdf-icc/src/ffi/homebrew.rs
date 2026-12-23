//! LittleCMS 2.19.1 Homebrew via `dlopen` — the reference side in A4. It does not use the facade
//! shim: its own table of `lcms2.h` 2.19.1 values with line numbers (R8), otherwise the
//! rollbacks would spoil both sides.

use std::ffi::{CStr, c_char, c_int, c_void};

/// The path of the reference library.
pub(crate) const DYLIB: &CStr = c"/opt/homebrew/opt/little-cms2/lib/liblcms2.2.dylib";

// lcms2.h: COLORSPACE_SH(s) = s << 16 (p. 714), CHANNELS_SH(c) = c << 3 (p. 721), BYTES_SH(b) = b
// (p. 722).
/// `TYPE_GRAY_16` (p. 778), `PT_GRAY` = 3 (p. 742).
pub(crate) const TYPE_GRAY_16: u32 = (3 << 16) | (1 << 3) | 2;
/// `TYPE_RGB_16` (p. 793), `PT_RGB` = 4 (p. 743).
pub(crate) const TYPE_RGB_16: u32 = (4 << 16) | (3 << 3) | 2;
/// `TYPE_CMYK_16` (p. 840), `PT_CMYK` = 6 (p. 745).
pub(crate) const TYPE_CMYK_16: u32 = (6 << 16) | (4 << 3) | 2;
/// `TYPE_Lab_16` (p. 911), `PT_Lab` = 10 (p. 749).
pub(crate) const TYPE_LAB_16: u32 = (10 << 16) | (3 << 3) | 2;
/// `cmsFLAGS_HIGHRESPRECALC` (p. 1756).
pub(crate) const FLAGS_HIGHRESPRECALC: u32 = 0x0400;
/// `cmsFLAGS_BLACKPOINTCOMPENSATION` (p. 1754).
pub(crate) const FLAGS_BLACKPOINTCOMPENSATION: u32 = 0x2000;

// <dlfcn.h> macOS SDK: RTLD_NOW 0x2, RTLD_LOCAL 0x4.
const RTLD_NOW: c_int = 0x2;
const RTLD_LOCAL: c_int = 0x4;

#[repr(C)]
struct DlInfo {
    dli_fname: *const c_char,
    dli_fbase: *mut c_void,
    dli_sname: *const c_char,
    dli_saddr: *mut c_void,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
}

type OpenProfileFromMem = unsafe extern "C" fn(*const c_void, u32) -> *mut c_void;
type CreateLab4Profile = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type CreateTransform =
    unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32, u32, u32) -> *mut c_void;
type DoTransform = unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, u32);
type DeleteTransform = unsafe extern "C" fn(*mut c_void);
type CloseProfile = unsafe extern "C" fn(*mut c_void) -> c_int;
type EncodedVersion = unsafe extern "C" fn() -> c_int;

/// A profile on the reference side.
#[derive(Clone, Copy)]
pub(crate) enum Profile<'a> {
    Bytes(&'a [u8]),
    LabD50,
}

/// LittleCMS functions from the Homebrew dylib.
pub(crate) struct Lcms {
    open_profile_from_mem: OpenProfileFromMem,
    create_lab4_profile: CreateLab4Profile,
    create_transform: CreateTransform,
    do_transform: DoTransform,
    delete_transform: DeleteTransform,
    close_profile: CloseProfile,
}

fn last_dl_error() -> String {
    // SAFETY: `dlerror` returns NULL or a C string alive until the next dl* call.
    let text = unsafe { dlerror() };
    if text.is_null() {
        String::new()
    } else {
        // SAFETY: see above; the string is NUL-terminated.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The address of the function `name` in the library `handle`; checks that it is from the Homebrew
/// dylib.
fn symbol(handle: *mut c_void, name: &CStr) -> *mut c_void {
    // SAFETY: `handle` was obtained from `dlopen`, `name` is a C string.
    let ptr = unsafe { dlsym(handle, name.as_ptr()) };
    assert!(!ptr.is_null(), "dlsym {name:?}: {}", last_dl_error());
    let mut info = DlInfo {
        dli_fname: std::ptr::null(),
        dli_fbase: std::ptr::null_mut(),
        dli_sname: std::ptr::null(),
        dli_saddr: std::ptr::null_mut(),
    };
    // SAFETY: `ptr` is an address from `dlsym`, `info` is its own struct of the `Dl_info` layout.
    let found = unsafe { dladdr(ptr, &mut info) };
    assert!(found != 0 && !info.dli_fname.is_null(), "dladdr {name:?}");
    // SAFETY: `dli_fname` is a C string, alive while the library is loaded.
    let file = unsafe { CStr::from_ptr(info.dli_fname) }
        .to_string_lossy()
        .into_owned();
    assert!(
        file.contains("liblcms2"),
        "{name:?} was taken not from the Homebrew dylib, but from {file}"
    );
    ptr
}

impl Lcms {
    /// Loads the Homebrew dylib; on macOS without Homebrew — the test fails (A3).
    pub(crate) fn open() -> Lcms {
        // SAFETY: the path is a C string; the library is loaded and not unloaded.
        let handle = unsafe { dlopen(DYLIB.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        assert!(!handle.is_null(), "dlopen {DYLIB:?}: {}", last_dl_error());
        // SAFETY: each symbol has the signature from `lcms2.h` 2.19.1; a function pointer has the
        // same size as `*mut c_void`.
        unsafe {
            let version: EncodedVersion =
                std::mem::transmute(symbol(handle, c"cmsGetEncodedCMMversion"));
            assert_eq!(version(), 2190, "the LittleCMS version in {DYLIB:?}");
            Lcms {
                open_profile_from_mem: std::mem::transmute::<*mut c_void, OpenProfileFromMem>(
                    symbol(handle, c"cmsOpenProfileFromMem"),
                ),
                create_lab4_profile: std::mem::transmute::<*mut c_void, CreateLab4Profile>(symbol(
                    handle,
                    c"cmsCreateLab4Profile",
                )),
                create_transform: std::mem::transmute::<*mut c_void, CreateTransform>(symbol(
                    handle,
                    c"cmsCreateTransform",
                )),
                do_transform: std::mem::transmute::<*mut c_void, DoTransform>(symbol(
                    handle,
                    c"cmsDoTransform",
                )),
                delete_transform: std::mem::transmute::<*mut c_void, DeleteTransform>(symbol(
                    handle,
                    c"cmsDeleteTransform",
                )),
                close_profile: std::mem::transmute::<*mut c_void, CloseProfile>(symbol(
                    handle,
                    c"cmsCloseProfile",
                )),
            }
        }
    }

    fn open_profile(&self, profile: Profile<'_>) -> *mut c_void {
        let ptr = match profile {
            Profile::Bytes(bytes) => {
                let len = u32::try_from(bytes.len()).expect("a profile shorter than 4 GiB");
                // SAFETY: the bytes are alive for the duration of the call; lcms2 copies them.
                unsafe { (self.open_profile_from_mem)(bytes.as_ptr().cast(), len) }
            }
            // SAFETY: NULL — the default D50 white point.
            Profile::LabD50 => unsafe { (self.create_lab4_profile)(std::ptr::null()) },
        };
        assert!(!ptr.is_null(), "the reference did not open the profile");
        ptr
    }

    /// A transform by the reference: `cmsCreateTransform` + `cmsDoTransform`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transform(
        &self,
        src: Profile<'_>,
        src_format: u32,
        dst: Profile<'_>,
        dst_format: u32,
        intent: u32,
        flags: u32,
        input: &[u16],
        in_channels: usize,
        out_channels: usize,
    ) -> Vec<u16> {
        assert_eq!(input.len() % in_channels, 0);
        let pixels = input.len() / in_channels;
        let mut output = vec![0u16; pixels * out_channels];
        let src_profile = self.open_profile(src);
        let dst_profile = self.open_profile(dst);
        // SAFETY: the profiles were opened by this library; the formats are from the table above.
        let xform = unsafe {
            (self.create_transform)(
                src_profile,
                src_format,
                dst_profile,
                dst_format,
                intent,
                flags,
            )
        };
        assert!(
            !xform.is_null(),
            "the reference did not build the transform"
        );
        // SAFETY: the buffers are exactly `pixels` pixels of their formats.
        unsafe {
            (self.do_transform)(
                xform,
                input.as_ptr().cast(),
                output.as_mut_ptr().cast(),
                u32::try_from(pixels).expect("fewer than 2³² pixels"),
            );
            (self.delete_transform)(xform);
            (self.close_profile)(src_profile);
            (self.close_profile)(dst_profile);
        }
        output
    }
}

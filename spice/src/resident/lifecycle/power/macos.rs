use std::ffi::{CStr, c_char, c_void};
use std::io::Write;

const ASSERTION_ON: u32 = 255;
const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        bytes: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

struct StringRef(std::ptr::NonNull<c_void>);

impl StringRef {
    fn new(text: &CStr) -> Result<Self, Failure> {
        // SAFETY: NULL selects the default allocator and text is a NUL-terminated UTF-8 string.
        let string = unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) };
        std::ptr::NonNull::new(string.cast_mut())
            .map(Self)
            .ok_or(Failure::String)
    }
}

impl Drop for StringRef {
    fn drop(&mut self) {
        // SAFETY: Each successful Create returned one owned Core Foundation string.
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    String,
    Acquire(i32),
    Release(i32),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::String => {
                f.write_str("could not allocate the assertion's Core Foundation strings")
            }
            Self::Acquire(code) => write!(f, "IOPMAssertionCreateWithName returned {code:#x}"),
            Self::Release(code) => write!(f, "IOPMAssertionRelease returned {code:#x}"),
        }
    }
}

#[derive(Default)]
pub(super) struct Assertion {
    id: Option<u32>,
    last_failure: Option<Failure>,
}

impl Assertion {
    pub(super) fn held(&self) -> bool {
        self.id.is_some()
    }

    pub(super) fn reconcile(&mut self, needed: bool, diagnostic: &mut dyn Write) {
        let result = match (needed, self.id) {
            (true, None) => acquire().map(|id| self.id = Some(id)),
            (false, Some(id)) => release(id).map(|()| self.id = None),
            _ => Ok(()),
        };
        let failure = result.err();
        if let Some(error) = failure.filter(|_| failure != self.last_failure) {
            let _ = writeln!(diagnostic, "lifecycle macOS idle-system assertion: {error}");
        }
        self.last_failure = failure;
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let _ = release(id);
        }
    }
}

fn acquire() -> Result<u32, Failure> {
    let kind = StringRef::new(c"PreventUserIdleSystemSleep")?;
    let name = StringRef::new(c"Spice resident work")?;
    let mut id = 0;
    // SAFETY: Both strings remain live through the call and the id points to writable storage.
    let status = unsafe {
        IOPMAssertionCreateWithName(kind.0.as_ptr(), ASSERTION_ON, name.0.as_ptr(), &mut id)
    };
    if status == 0 {
        Ok(id)
    } else {
        Err(Failure::Acquire(status))
    }
}

fn release(id: u32) -> Result<(), Failure> {
    // SAFETY: The id is returned by a successful create and still owned by this process.
    let status = unsafe { IOPMAssertionRelease(id) };
    if status == 0 {
        Ok(())
    } else {
        Err(Failure::Release(status))
    }
}

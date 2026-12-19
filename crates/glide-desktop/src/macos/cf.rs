//! Owned CoreFoundation references and string conversion.

use super::ffi::*;
use std::ptr;

/// An owned CF object (released on drop). Never null.
pub struct Cf(CFTypeRef);

// CF objects Glide holds (strings, AX elements) are immutable or thread-safe to message.
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}

impl Cf {
    /// Take ownership of a +1 reference (from a Create/Copy call).
    pub fn owned(r: CFTypeRef) -> Option<Self> {
        (!r.is_null()).then_some(Self(r))
    }

    /// Retain a borrowed reference (from a Get call).
    pub fn retained(r: CFTypeRef) -> Option<Self> {
        // SAFETY: r is a live CF object borrowed from a container we hold.
        (!r.is_null()).then(|| Self(unsafe { CFRetain(r) }))
    }

    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }

    fn type_id(&self) -> CFTypeID {
        // SAFETY: self.0 is a live CF object.
        unsafe { CFGetTypeID(self.0) }
    }

    pub fn to_string(&self) -> Option<String> {
        // SAFETY: type checked before use as a CFString.
        (self.type_id() == unsafe { CFStringGetTypeID() }).then(|| unsafe { cfstring_to_string(self.0) })
    }

    /// A hash of the value: equal values (two copies of one URL) hash the same.
    pub fn hash_code(&self) -> usize {
        // SAFETY: self.0 is a live CF object.
        unsafe { CFHash(self.0) }
    }

    pub fn to_bool(&self) -> Option<bool> {
        // SAFETY: type checked before use as a CFBoolean.
        (self.type_id() == unsafe { CFBooleanGetTypeID() }).then(|| unsafe { CFBooleanGetValue(self.0) } != 0)
    }

    pub fn to_f64(&self) -> Option<f64> {
        // SAFETY: type checked before use as a CFNumber; kCFNumberDoubleType = 13.
        if self.type_id() != unsafe { CFNumberGetTypeID() } {
            return None;
        }
        let mut v = 0f64;
        (unsafe { CFNumberGetValue(self.0, 13, (&mut v as *mut f64).cast()) } != 0).then_some(v)
    }

    /// Elements of a CFArray, retained.
    pub fn to_vec(&self) -> Option<Vec<Cf>> {
        // SAFETY: type checked before use as a CFArray; elements are retained before return.
        if self.type_id() != unsafe { CFArrayGetTypeID() } {
            return None;
        }
        let n = unsafe { CFArrayGetCount(self.0) };
        Some((0..n).filter_map(|i| Cf::retained(unsafe { CFArrayGetValueAtIndex(self.0, i) })).collect())
    }

    pub fn is_ax_element(&self) -> bool {
        // SAFETY: plain type query.
        self.type_id() == unsafe { AXUIElementGetTypeID() }
    }

    /// An AXValue holding a point or size; `None` for errors and other types.
    pub fn ax_value<T: Default>(&self, kind: u32) -> Option<T> {
        // SAFETY: type and AXValue kind are checked before reading into T.
        unsafe {
            if self.type_id() != AXValueGetTypeID() || AXValueGetType(self.0) != kind {
                return None;
            }
            let mut out = T::default();
            (AXValueGetValue(self.0, kind, (&mut out as *mut T).cast()) != 0).then_some(out)
        }
    }

    /// True when this is the placeholder AX puts in place of a missing attribute.
    pub fn is_ax_error(&self) -> bool {
        // SAFETY: plain type queries.
        unsafe { self.type_id() == AXValueGetTypeID() && AXValueGetType(self.0) == kAXValueAXErrorType }
    }
}

impl Clone for Cf {
    fn clone(&self) -> Self {
        // SAFETY: self.0 is live; retain gives the clone its own reference.
        Self(unsafe { CFRetain(self.0) })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: we own exactly one reference.
        unsafe { CFRelease(self.0) }
    }
}

pub fn string(s: &str) -> Cf {
    // SAFETY: bytes are valid UTF-8 of the given length.
    let r = unsafe { CFStringCreateWithBytes(ptr::null(), s.as_ptr(), s.len() as CFIndex, kCFStringEncodingUTF8, 0) };
    Cf::owned(r).expect("CFStringCreateWithBytes failed")
}

pub fn array(items: &[&Cf]) -> Cf {
    let ptrs: Vec<CFTypeRef> = items.iter().map(|c| c.as_ptr()).collect();
    // SAFETY: ptrs are live CF objects; the array retains them.
    let r = unsafe { CFArrayCreate(ptr::null(), ptrs.as_ptr(), ptrs.len() as CFIndex, &kCFTypeArrayCallBacks) };
    Cf::owned(r).expect("CFArrayCreate failed")
}

/// # Safety
/// `s` must be a live CFString.
unsafe fn cfstring_to_string(s: CFStringRef) -> String {
    // SAFETY: caller guarantees `s` is a live CFString; the buffer is sized for its UTF-8 form.
    unsafe {
        let len = CFStringGetLength(s);
        let cap = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
        let mut buf = vec![0u8; cap.max(1) as usize];
        if CFStringGetCString(s, buf.as_mut_ptr(), cap, kCFStringEncodingUTF8) == 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }
}

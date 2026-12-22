//! Safe wrapper over `AXUIElement`.

use super::cf::{self, Cf};
use super::ffi::*;
use glide_core::Rect;
use std::ptr;

/// How long one accessibility request may take before we give up on an unresponsive app.
const MESSAGING_TIMEOUT_S: f32 = 0.6;

#[derive(Clone)]
pub struct Ax(Cf);

impl Ax {
    pub fn system_wide() -> Self {
        // SAFETY: returns a +1 reference.
        Self(Cf::owned(unsafe { AXUIElementCreateSystemWide() }).expect("system-wide element"))
    }

    pub fn application(pid: i32) -> Self {
        // SAFETY: returns a +1 reference; the timeout applies to this app's requests.
        let app = Self(Cf::owned(unsafe { AXUIElementCreateApplication(pid) }).expect("app element"));
        unsafe { AXUIElementSetMessagingTimeout(app.0.as_ptr(), MESSAGING_TIMEOUT_S) };
        app
    }

    /// How long this element's own requests may take: the app's limit doesn't carry over to them.
    pub fn answers_within(&self, seconds: f32) {
        // SAFETY: a valid element.
        unsafe { AXUIElementSetMessagingTimeout(self.0.as_ptr(), seconds) };
    }

    pub fn from_cf(c: Cf) -> Option<Self> {
        c.is_ax_element().then_some(Self(c))
    }

    pub fn attr(&self, name: &str) -> Option<Cf> {
        let key = cf::string(name);
        let mut out: CFTypeRef = ptr::null();
        // SAFETY: valid element and key; on success `out` is a +1 reference.
        let err = unsafe { AXUIElementCopyAttributeValue(self.0.as_ptr(), key.as_ptr(), &mut out) };
        (err == kAXErrorSuccess).then(|| Cf::owned(out)).flatten()
    }

    /// Several attributes in one round trip to the app. Missing ones are `None`.
    pub fn attrs(&self, names: &Cf, count: usize) -> Vec<Option<Cf>> {
        let mut out: CFArrayRef = ptr::null();
        // SAFETY: `names` is a CFArray of CFStrings; on success `out` is a +1 CFArray.
        let err = unsafe { AXUIElementCopyMultipleAttributeValues(self.0.as_ptr(), names.as_ptr(), 0, &mut out) };
        let values = (err == kAXErrorSuccess).then(|| Cf::owned(out)).flatten().and_then(|a| a.to_vec()).unwrap_or_default();
        let mut v: Vec<Option<Cf>> = values.into_iter().map(|c| (!c.is_ax_error()).then_some(c)).collect();
        v.resize_with(count, || None);
        v
    }

    /// How many values an array attribute holds, without copying them.
    pub fn count(&self, name: &str) -> Option<isize> {
        let key = cf::string(name);
        let mut n: CFIndex = 0;
        // SAFETY: valid element and key, out-pointer to a local.
        (unsafe { AXUIElementGetAttributeValueCount(self.0.as_ptr(), key.as_ptr(), &mut n) } == kAXErrorSuccess).then_some(n as isize)
    }

    pub fn string(&self, name: &str) -> Option<String> {
        self.attr(name)?.to_string().filter(|s| !s.is_empty())
    }

    pub fn element(&self, name: &str) -> Option<Ax> {
        Ax::from_cf(self.attr(name)?)
    }

    pub fn elements(&self, name: &str) -> Vec<Ax> {
        self.attr(name).and_then(|a| a.to_vec()).unwrap_or_default().into_iter().filter_map(Ax::from_cf).collect()
    }

    pub fn frame(&self) -> Option<Rect> {
        frame_of(self.attr("AXPosition").as_ref(), self.attr("AXSize").as_ref())
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        // SAFETY: valid element, out-pointer to a local.
        (unsafe { AXUIElementGetPid(self.0.as_ptr(), &mut pid) } == kAXErrorSuccess).then_some(pid)
    }

    pub fn perform(&self, action: &str) -> Result<(), String> {
        let a = cf::string(action);
        // SAFETY: valid element and action name.
        let err = unsafe { AXUIElementPerformAction(self.0.as_ptr(), a.as_ptr()) };
        ax_result(err, || format!("{action} failed"))
    }

    pub fn set(&self, attr: &str, value: &Cf) -> Result<(), String> {
        let a = cf::string(attr);
        // SAFETY: valid element, attribute and value.
        let err = unsafe { AXUIElementSetAttributeValue(self.0.as_ptr(), a.as_ptr(), value.as_ptr()) };
        ax_result(err, || format!("setting {attr} failed"))
    }

    pub fn set_true(&self, attr: &str) -> Result<(), String> {
        // SAFETY: kCFBooleanTrue is a static CF object; retaining it is always valid.
        let yes = Cf::retained(unsafe { kCFBooleanTrue }).expect("kCFBooleanTrue");
        self.set(attr, &yes)
    }
}

fn ax_result(err: AXError, what: impl FnOnce() -> String) -> Result<(), String> {
    if err == kAXErrorSuccess {
        Ok(())
    } else {
        Err(format!("{} (AX error {err})", what()))
    }
}

pub fn frame_of(position: Option<&Cf>, size: Option<&Cf>) -> Option<Rect> {
    let p: CGPoint = position?.ax_value(kAXValueCGPointType)?;
    let s: CGSize = size?.ax_value(kAXValueCGSizeType)?;
    Some(Rect::new(p.x, p.y, s.width, s.height))
}

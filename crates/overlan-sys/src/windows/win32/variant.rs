//! Owned `VARIANT` values and the string arrays the firewall API exchanges.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::System::Com::{IDispatch, SAFEARRAYBOUND};
use windows::Win32::System::Ole::{
    SafeArrayCreate, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayPutElement,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_ARRAY, VT_BSTR, VT_DISPATCH, VT_EMPTY, VT_VARIANT, VariantClear,
};
use windows::core::BSTR;

use super::from_error;
use crate::SysError;

/// A `VARIANT` that is cleared (releasing its BSTR, array or interface) when
/// dropped.
pub(super) struct Variant(pub(super) VARIANT);

impl std::fmt::Debug for Variant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Variant(vt={})", self.vt().0)
    }
}

impl Variant {
    /// A `VT_EMPTY` variant, ready to receive a value from COM.
    pub(super) fn empty() -> Self {
        // An all-zero VARIANT is VT_EMPTY.
        Self(VARIANT::default())
    }

    /// A `VT_BSTR` variant holding `text`.
    fn bstr(text: &str) -> Self {
        let mut variant = Self::empty();
        // SAFETY: `variant` is a valid, empty VARIANT that we own; writing
        // the type tag and a BSTR we own into it is how a VT_BSTR is built.
        // The BSTR is released by VariantClear in Drop.
        unsafe {
            let inner = &mut *variant.0.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(text));
        }
        variant
    }

    /// The type tag.
    pub(super) fn vt(&self) -> VARENUM {
        // SAFETY: every VARIANT has the `vt` header at the same place, so
        // reading it is valid whatever the value.
        unsafe { self.0.Anonymous.Anonymous.vt }
    }

    /// The dispatch interface stored in a `VT_DISPATCH` variant, if any.
    pub(super) fn dispatch(&self) -> Option<IDispatch> {
        if self.vt() != VT_DISPATCH {
            return None;
        }
        // SAFETY: the tag says pdispVal is the active member; cloning the
        // interface adds a reference and leaves the variant untouched.
        unsafe { (*self.0.Anonymous.Anonymous.Anonymous.pdispVal).clone() }
    }

    /// Builds a `VT_ARRAY | VT_VARIANT` holding one `VT_BSTR` per name: the
    /// shape `INetFwRule::Interfaces` expects.
    pub(super) fn string_array(names: &[String]) -> Result<Self, SysError> {
        let len = u32::try_from(names.len()).map_err(|_| too_many())?;
        let bounds = [SAFEARRAYBOUND {
            cElements: len,
            lLbound: 0,
        }];
        // SAFETY: `bounds` has exactly the one dimension requested and
        // outlives the call.
        let array = unsafe { SafeArrayCreate(VT_VARIANT, 1, bounds.as_ptr()) };
        if array.is_null() {
            return Err(SysError::System {
                context: "allocating a SAFEARRAY",
                code: 8, // ERROR_NOT_ENOUGH_MEMORY
                message: "out of memory".to_owned(),
            });
        }
        // Hand ownership of the array to the variant straight away so that
        // an error below cannot leak it (VariantClear destroys it).
        let mut variant = Self::empty();
        // SAFETY: `variant` is empty and owned; the array was just created.
        unsafe {
            let inner = &mut *variant.0.Anonymous.Anonymous;
            inner.vt = VARENUM(VT_ARRAY.0 | VT_VARIANT.0);
            inner.Anonymous.parray = array;
        }
        for (index, name) in names.iter().enumerate() {
            let index = i32::try_from(index).map_err(|_| too_many())?;
            let element = Self::bstr(name);
            // SAFETY: `array` is a live 1-D VT_VARIANT array, `index` is in
            // bounds, and `element.0` is a valid VARIANT. For VT_VARIANT
            // arrays SafeArrayPutElement copies the VARIANT (deep-copying
            // the BSTR), so `element` is still ours to clear afterwards.
            unsafe { SafeArrayPutElement(array, &raw const index, (&raw const element.0).cast::<c_void>()) }
                .map_err(|e| from_error("filling a SAFEARRAY", &e))?;
        }
        Ok(variant)
    }

    /// Reads a firewall string list: empty, a single BSTR, or an array of
    /// BSTRs / of VARIANTs holding BSTRs. Anything else yields `None`.
    pub(super) fn to_strings(&self) -> Option<Vec<String>> {
        let vt = self.vt();
        if vt == VT_EMPTY {
            return Some(Vec::new());
        }
        if vt == VT_BSTR {
            // SAFETY: the tag says bstrVal is the active member.
            let text = unsafe { &*self.0.Anonymous.Anonymous.Anonymous.bstrVal };
            return Some(vec![text.to_string()]);
        }
        let element_type = VARENUM(vt.0 & !VT_ARRAY.0);
        if vt.0 & VT_ARRAY.0 == 0 || (element_type != VT_VARIANT && element_type != VT_BSTR) {
            return None;
        }
        // SAFETY: the tag says parray is the active member.
        let array = unsafe { self.0.Anonymous.Anonymous.Anonymous.parray };
        if array.is_null() {
            return Some(Vec::new());
        }
        // SAFETY: `array` is a live SAFEARRAY owned by this variant.
        let (lower, upper) = unsafe {
            (
                SafeArrayGetLBound(array, 1).ok()?,
                SafeArrayGetUBound(array, 1).ok()?,
            )
        };
        let mut strings = Vec::new();
        for index in lower..=upper {
            if element_type == VT_VARIANT {
                let mut element = Self::empty();
                // SAFETY: `index` is within the array bounds and `element.0`
                // is a VARIANT-sized destination; the copy is cleared on drop.
                unsafe {
                    SafeArrayGetElement(array, &raw const index, (&raw mut element.0).cast::<c_void>())
                }
                .ok()?;
                let mut inner = element.to_strings()?;
                if inner.len() != 1 {
                    return None;
                }
                strings.append(&mut inner);
            } else {
                let mut text = BSTR::new();
                // SAFETY: `index` is within bounds; for BSTR arrays the
                // destination is a BSTR slot, which receives a fresh copy that
                // the BSTR wrapper frees.
                unsafe { SafeArrayGetElement(array, &raw const index, (&raw mut text).cast::<c_void>()) }
                    .ok()?;
                strings.push(text.to_string());
            }
        }
        Some(strings)
    }
}

impl Drop for Variant {
    fn drop(&mut self) {
        // SAFETY: the variant is always initialised (empty, filled by the
        // constructors above, or filled by COM), which is what VariantClear
        // needs. A failure to clear leaves nothing actionable.
        let _ = unsafe { VariantClear(&raw mut self.0) };
    }
}

fn too_many() -> SysError {
    SysError::System {
        context: "building a SAFEARRAY",
        code: 87, // ERROR_INVALID_PARAMETER
        message: "too many elements".to_owned(),
    }
}

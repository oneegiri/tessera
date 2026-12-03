//! Switching on COM, Windows' object system, for the current thread.
//!
//! Many shell features (window properties, app identities, icons, Start menu
//! data) are COM objects. Each thread that uses them must first join a COM
//! "apartment". The UI thread joins a single-threaded apartment (STA), as
//! shell objects expect; worker threads will use the multithreaded one.

use std::marker::PhantomData;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx,
    CoUninitialize,
};

/// Errors from initializing COM.
#[derive(Debug, thiserror::Error)]
pub enum ComError {
    /// The thread already joined a different apartment type, or COM failed.
    #[error("cannot initialize COM on this thread")]
    Init(#[source] windows::core::Error),
}

/// Proof that COM is initialized on this thread. Uninitializes on drop, so
/// keep it alive as long as the thread uses COM objects.
///
/// Tied to the thread that created it (it is neither `Send` nor `Sync`).
#[derive(Debug)]
pub struct ComApartment {
    /// Makes the type `!Send` and `!Sync`: COM init is per thread.
    _thread_bound: PhantomData<*const ()>,
}

impl ComApartment {
    /// Joins a single-threaded apartment (for the UI thread).
    ///
    /// # Errors
    ///
    /// Returns [`ComError::Init`] if the thread already uses a different
    /// apartment type or COM can't start.
    pub fn single_threaded() -> Result<Self, ComError> {
        // SAFETY: no reserved pointer; every successful call (S_OK, or S_FALSE
        // when already initialized the same way) is balanced by the
        // CoUninitialize in Drop.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(ComError::Init)?;
        Ok(Self {
            _thread_bound: PhantomData,
        })
    }
}

impl ComApartment {
    /// Joins the multithreaded apartment (for worker threads).
    ///
    /// # Errors
    ///
    /// Returns [`ComError::Init`] if the thread already uses a different
    /// apartment type or COM can't start.
    pub fn multi_threaded() -> Result<Self, ComError> {
        // SAFETY: as in `single_threaded`; balanced by Drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(ComError::Init)?;
        Ok(Self {
            _thread_bound: PhantomData,
        })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful CoInitializeEx in `single_threaded`,
        // on the same thread (the type can't leave it).
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_can_be_initialized_twice_on_one_thread() {
        // Each test runs on its own thread, so this starts clean.
        let first = ComApartment::single_threaded().unwrap();
        let second = ComApartment::single_threaded().unwrap();
        drop(second);
        drop(first);
    }
}

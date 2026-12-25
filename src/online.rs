//! Whether Windows says this computer is on the internet, so that what failed without a connection
//! is tried again as soon as it's back ([`crate::sync`]). It only reads what Windows already knows.

#![allow(unsafe_code)]

use std::ptr::null_mut;
use std::sync::LazyLock;

use windows_sys::Win32::Networking::WinSock::{NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintInternetAccess, NetworkConnectivityLevelHintUnknown};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

type GetHint = unsafe extern "system" fn(*mut NL_NETWORK_CONNECTIVITY_HINT) -> u32;

/// `GetNetworkConnectivityHint`, looked up because keypulse wouldn't start on a Windows without it
/// (before Windows 10 2004) if it were linked.
static GET_HINT: LazyLock<Option<GetHint>> = LazyLock::new(|| {
    // SAFETY: both names are null-terminated, the library is only looked for in System32 and is
    // never unloaded, and `GetHint` is the function's documented signature.
    unsafe {
        let library = LoadLibraryExW(windows_sys::w!("iphlpapi.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if library.is_null() {
            return None;
        }
        GetProcAddress(library, c"GetNetworkConnectivityHint".as_ptr().cast()).map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, GetHint>(f))
    }
});

/// `None` when Windows can't tell. A network with no way out, or a sign-in page in front of it,
/// isn't the internet. Takes about a microsecond.
pub fn online() -> Option<bool> {
    let get = (*GET_HINT)?;
    let mut hint = NL_NETWORK_CONNECTIVITY_HINT::default();
    // SAFETY: `hint` is a valid out pointer for the call.
    let known = unsafe { get(&mut hint) } == 0 && hint.ConnectivityLevel != NetworkConnectivityLevelHintUnknown;
    known.then_some(hint.ConnectivityLevel == NetworkConnectivityLevelHintInternetAccess)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_asked() {
        assert!(GET_HINT.is_some(), "this Windows has it");
        online(); // Whatever the answer is here.
    }
}

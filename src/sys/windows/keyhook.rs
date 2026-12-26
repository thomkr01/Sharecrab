//! The keyboard hook: Windows shows it each key before the program in front gets that. Every key press on the
//! computer waits for it meanwhile, so it has a thread of its own, which gets the processor before others do.
//! Windows takes a hook away without a word when it was too slow a few times. Then it is put back: raw input
//! (see `native::listen_keys`) goes on telling of the keys that the hook no longer sees.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// To the hook's thread: put the hook back.
const PUT_BACK: u32 = WM_APP + 1;
/// To it in a test: the hook is gone, as when Windows took it.
#[cfg(test)]
const LOSE: u32 = WM_APP + 2;

/// The hook's thread, 0: there is none.
static THREAD: AtomicU32 = AtomicU32::new(0);
/// The time of the last key that the hook saw, in Windows' milliseconds.
static SEEN: AtomicU32 = AtomicU32::new(0);

/// Starts the hook. (The helper's own thread is sometimes busy, with a capture.)
pub fn start() {
    std::thread::Builder::new().name("sharecrab-keys".into()).spawn(|| unsafe { watch() }).ok();
}

unsafe fn watch() {
    if SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) == 0 {
        crate::applog::line("The keyboard hook has no higher priority");
    }
    let mut hook = put();
    let mut msg: MSG = std::mem::zeroed();
    // (Makes the thread's list of messages: before that, none can be sent to it.)
    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
    THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        match msg.message {
            PUT_BACK if msg.hwnd.is_null() => {
                // (No key comes in between: Windows calls the hook only while this thread waits for messages.)
                UnhookWindowsHookEx(hook);
                // (Written while there is no hook: no key waits for the file.)
                crate::applog::line("The keyboard hook was gone, and is put back");
                super::native::modifiers_unknown();
                hook = put();
            }
            #[cfg(test)]
            LOSE => _ = UnhookWindowsHookEx(hook),
            _ => _ = DispatchMessageW(&msg),
        }
    }
    THREAD.store(0, Ordering::SeqCst);
    UnhookWindowsHookEx(hook);
}

unsafe fn put() -> HHOOK {
    SEEN.store(GetTickCount(), Ordering::SeqCst);
    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), GetModuleHandleW(null()), 0);
    if hook.is_null() {
        crate::applog::line("Windows gives no keyboard hook");
    }
    hook
}

unsafe extern "system" fn key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp as *const KBDLLHOOKSTRUCT);
        SEEN.store(k.time, Ordering::SeqCst);
        crate::sys::asked(|| super::native::key_seen(k.vkCode, matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN)));
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

/// Raw input told of a key, up or down, at this time. Only the helper's thread calls this.
pub fn told_of_key(at: u32) {
    thread_local! {
        static UNSEEN: std::cell::Cell<Unseen> = const { std::cell::Cell::new(Unseen { before: None, in_a_row: 0, put_back: None }) };
    }
    let mut unseen = UNSEEN.get();
    if unseen.key(at, SEEN.load(Ordering::SeqCst)) {
        unsafe { PostThreadMessageW(THREAD.load(Ordering::SeqCst), PUT_BACK, 0, 0) };
    }
    UNSEEN.set(unseen);
}

/// The keys that raw input told of and the hook didn't see. All times are Windows' milliseconds, which begin
/// again at 0 after 49 days.
#[derive(Clone, Copy)]
struct Unseen {
    before: Option<u32>,
    in_a_row: u32,
    put_back: Option<u32>,
}

impl Unseen {
    /// So many keys in a row, and the hook is gone. (Another program's hook can keep a few to itself.)
    const GONE: u32 = 6;
    /// The two times of one key can differ this much.
    const APART: i32 = 100;
    /// Not more often than this: Windows can take the hook away each time.
    const AGAIN: u32 = 60_000;

    /// A key at `at`, and the last one that the hook saw. Whether to put the hook back.
    fn key(&mut self, at: u32, seen: u32) -> bool {
        // The key before this one is looked at: the hook can still be about to see this one.
        let Some(before) = self.before.replace(at) else { return false };
        let unseen = before.wrapping_sub(seen) as i32 > Self::APART;
        self.in_a_row = if unseen { self.in_a_row + 1 } else { 0 };
        if self.in_a_row < Self::GONE || self.put_back.is_some_and(|t| at.wrapping_sub(t) < Self::AGAIN) {
            return false;
        }
        (self.in_a_row, self.put_back) = (0, Some(at));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: Unseen = Unseen { before: None, in_a_row: 0, put_back: None };

    /// Which of these keys, one each 200 ms, has the hook put back. `sees`: what the hook saw last by then.
    fn put_back(from: u32, keys: u32, sees: impl Fn(u32) -> u32) -> Vec<u32> {
        let mut unseen = NEW;
        (0..keys).filter(|n| unseen.key(from.wrapping_add(n * 200), sees(*n))).collect()
    }

    #[test]
    fn a_lost_hook_is_noticed() {
        for from in [1_000_000, 0, u32::MAX - 700] {
            let time = |n: u32| from.wrapping_add(n * 200);
            assert!(put_back(from, 1000, time).is_empty(), "it sees each key");
            assert!(put_back(from, 1000, |n| time(n).wrapping_sub(200)).is_empty(), "it sees each key after raw input told of it");
            assert!(put_back(from, 1000, |n| time(n / 5 * 5)).is_empty(), "it sees each fifth key");
            assert_eq!(put_back(from, 300, |n| time(n.min(9))), [16], "it is gone after the tenth key, and once a minute is enough");
            assert_eq!(put_back(from, 330, |n| time(n.min(9))), [16, 316], "it can't be put back");
        }
    }

    /// Keys that waited for the helper's thread are told of late, all at once, with their own times.
    #[test]
    fn keys_told_late_are_not_lost_ones() {
        assert!(put_back(1_000_000, 100, |_| 1_000_000 + 99 * 200).is_empty());
    }

    /// The hook sees keys again after it was lost. Sends real key presses, so it's run by hand.
    #[test]
    #[ignore]
    fn the_hook_is_put_back() {
        use super::super::native::raw_input_tests::press_f24;
        use crate::replay::tests::until;
        // Whether the hook sees a key.
        let press = || {
            SEEN.store(0, Ordering::SeqCst);
            press_f24();
            SEEN.load(Ordering::SeqCst) != 0
        };
        start();
        until("the hook sees a key", press);
        let thread = THREAD.load(Ordering::SeqCst);
        unsafe { PostThreadMessageW(thread, LOSE, 0, 0) };
        until("the hook is gone", || !press());
        SEEN.store(1, Ordering::SeqCst);
        (0..=Unseen::GONE).for_each(|n| told_of_key(1000 + n * 200));
        // (Twice: to put it back writes a time too.)
        until("the hook sees keys again", || press() && press());
        unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
        until("the hook's thread ends", || THREAD.load(Ordering::SeqCst) == 0);
    }
}

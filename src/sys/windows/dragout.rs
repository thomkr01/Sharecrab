//! Dragging captures out of Sharecrab: a real Windows drag with the files themselves, the way
//! Explorer does it, so dropping on a folder or the desktop copies them there, and chat apps,
//! browsers and editors take them as files. Only copying is offered, so the original always stays
//! in Sharecrab's folder. Windows draws the picture under the pointer and does the rest.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Foundation::*;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::Ole::{OleInitialize, DROPEFFECT_COPY, DROPEFFECT_LINK};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, WindowFromPoint, GA_ROOT};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop};

/// IDataObject's interface id.
/// The shell's "data object" handler of an item list (what Explorer drags).
const BHID_DATAOBJECT: GUID = GUID::from_u128(0xb8c0bd9f_ed24_455c_83e6_d5390c4fe8c4);
const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);

/// The start of every COM object: its table of functions, IUnknown's three first.
#[repr(C)]
struct Unknown {
    vtbl: *const UnknownVtbl,
}

#[repr(C)]
struct UnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// What happened to a drag.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Copied,
    /// The target made a shortcut (Alt while dropping, where the file manager offers it).
    Linked,
    /// Dropped back on Sharecrab's own window: nothing happens.
    OnItself,
    Cancelled,
}

/// While a drag of ours runs: the files Windows hands our own window then are ours coming back,
/// and are ignored.
static DRAGGING: AtomicBool = AtomicBool::new(false);

/// The longest side of the picture under the pointer.
pub const SIDE: f32 = 96.0;

/// Windows' own drag starts when the pointer has moved with the button down (`files`) and makes its
/// own picture, so nothing is set up on what is dragged.
pub fn source(face: gpui::Stateful<gpui::Div>, _: std::rc::Rc<Vec<PathBuf>>, _: Option<std::sync::Arc<gpui::RenderImage>>) -> gpui::Stateful<gpui::Div> {
    face
}

/// True when files just dropped on Sharecrab are its own drag coming back.
pub fn take_own_drop() -> bool {
    DRAGGING.load(Ordering::SeqCst)
}

/// The files as one shell data object (what Explorer hands over when dragging files).
unsafe fn data_object(paths: &[PathBuf]) -> Result<*mut c_void, String> {
    let wide = |p: &PathBuf| p.as_os_str().encode_wide_z();
    // (Of several, one can be gone since they were looked for.)
    let pidls: Vec<*mut ITEMIDLIST> = paths.iter().map(|p| ILCreateFromPathW(wide(p).as_ptr())).filter(|p| !p.is_null()).collect();
    if pidls.is_empty() {
        return Err("a file isn't there any more".into());
    }
    // The items as Explorer has them (they may be in different folders), then their data object.
    let mut items: *mut c_void = null_mut();
    let hr = SHCreateShellItemArrayFromIDLists(pidls.len() as u32, pidls.as_ptr() as *const *const ITEMIDLIST, &mut items as *mut *mut c_void as _);
    pidls.iter().for_each(|p| ILFree(*p));
    if hr < 0 || items.is_null() {
        return Err(format!("Windows couldn't prepare the drag (0x{hr:08X})"));
    }
    // IShellItemArray::BindToHandler, its first function after IUnknown's three.
    type BindToHandler = unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
    let vtbl = *(items as *const *const usize);
    let bind: BindToHandler = std::mem::transmute(*vtbl.add(3));
    let mut obj: *mut c_void = null_mut();
    let hr = bind(items, null_mut(), &BHID_DATAOBJECT, &IID_IDATAOBJECT, &mut obj);
    release(items);
    if hr < 0 || obj.is_null() {
        return Err(format!("Windows couldn't prepare the drag (0x{hr:08X})"));
    }
    Ok(obj)
}

unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        ((*(*(obj as *mut Unknown)).vtbl).release)(obj);
    }
}

/// Drag these files from window `hwnd` until they're dropped somewhere (copied there) or the drag
/// is called off. Runs Windows' own drag loop, so it returns once the drag is over.
pub async fn files(hwnd: isize, paths: &[PathBuf]) -> Result<Outcome, String> {
    if paths.is_empty() {
        return Err("nothing to drag".into());
    }
    unsafe {
        // The window's thread normally has this already (for files dropped on Sharecrab).
        let _ = OleInitialize(null_mut());
        let obj = data_object(paths)?;
        let mut effect = 0u32;
        // No drop source of ours: Windows supplies the standard one, with its drag picture. Copy,
        // or a shortcut where the target offers one (never a move: the original stays here).
        DRAGGING.store(true, Ordering::SeqCst);
        let hr = SHDoDragDrop(hwnd as HWND, obj as _, null_mut(), DROPEFFECT_COPY | DROPEFFECT_LINK, &mut effect);
        DRAGGING.store(false, Ordering::SeqCst);
        release(obj);
        // Where it was let go: on our own window it means nothing.
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let under = GetAncestor(WindowFromPoint(p), GA_ROOT);
        if hr == DRAGDROP_S_DROP && !under.is_null() && under == GetAncestor(hwnd as HWND, GA_ROOT) {
            return Ok(Outcome::OnItself);
        }
        match hr {
            DRAGDROP_S_DROP if effect & DROPEFFECT_COPY != 0 => Ok(Outcome::Copied),
            DRAGDROP_S_DROP if effect & DROPEFFECT_LINK != 0 => Ok(Outcome::Linked),
            DRAGDROP_S_DROP | DRAGDROP_S_CANCEL => Ok(Outcome::Cancelled),
            e => Err(format!("the drag didn't work (0x{e:08X})")),
        }
    }
}

trait WideZ {
    fn encode_wide_z(&self) -> Vec<u16>;
}

impl WideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(Some(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data object for two files in different folders holds both of them as files (the
    /// standard "file drop" format that folders, chat apps and browsers read). No drag is started.
    #[test]
    fn data_object_holds_the_files() {
        use windows_sys::Win32::System::Com::{FORMATETC, TYMED_HGLOBAL, DVASPECT_CONTENT};
        // STGMEDIUM, as Windows lays it out (tymed, the handle, who frees it).
        #[repr(C)]
        struct Medium {
            tymed: u32,
            handle: *mut c_void,
            owner: *mut c_void,
        }
        use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
        let dir = std::env::temp_dir().join(format!("sharecrab-drag-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let files = vec![dir.join("a").join("one.png"), dir.join("b").join("two.txt")];
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        unsafe {
            let _ = OleInitialize(null_mut());
            let obj = data_object(&files).unwrap();
            // IDataObject::GetData is the fourth function after IUnknown's three.
            type GetData = unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut Medium) -> HRESULT;
            let vtbl = *(obj as *const *const usize);
            let get_data: GetData = std::mem::transmute(*vtbl.add(3));
            let fmt = FORMATETC { cfFormat: 15, ptd: null_mut(), dwAspect: DVASPECT_CONTENT as u32, lindex: -1, tymed: TYMED_HGLOBAL as u32 };
            let mut med = Medium { tymed: 0, handle: null_mut(), owner: null_mut() };
            assert_eq!(get_data(obj, &fmt, &mut med), 0, "file drop format offered");
            let drop = med.handle as HDROP;
            let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
            let mut got = Vec::new();
            for i in 0..n {
                let mut b = [0u16; 520];
                let len = DragQueryFileW(drop, i, b.as_mut_ptr(), b.len() as u32) as usize;
                got.push(PathBuf::from(String::from_utf16_lossy(&b[..len])));
            }
            if med.owner.is_null() {
                windows_sys::Win32::Foundation::GlobalFree(med.handle);
            } else {
                release(med.owner);
            }
            release(obj);
            assert_eq!(got, files);
        }
        assert!(unsafe { data_object(&[dir.join("gone.png")]) }.is_err(), "a missing file is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

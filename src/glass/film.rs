//! What lies behind a window: a film of its screen, made by Windows, that leaves the window itself
//! out. The window stays in every screenshot and recording.

use super::live::News;
use windows::core::{factory, Interface, Ref, Result, GUID, HRESULT};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::{Direct3D11::IDirect3DDxgiInterfaceAccess, Graphics::Capture::IGraphicsCaptureItemInterop};
use windows::UI::WindowId;

/// Windows' IDisplayGraphicsCaptureSession (Windows 11, version 24H2), which `windows` doesn't have.
#[windows_core::interface("bb91f61b-218a-587d-8580-2701a74c0525")]
unsafe trait LeavesOut: windows_core::IUnknown {
    fn iids(&self, count: *mut u32, ids: *mut *mut GUID) -> HRESULT;
    fn class(&self, name: *mut *mut std::ffi::c_void) -> HRESULT;
    fn trust(&self, level: *mut i32) -> HRESULT;
    fn leave_out(&self, windows: *mut std::ffi::c_void, turn: *mut u64) -> HRESULT;
}

/// Windows' IDirect3D11CaptureFrame3: after which list of windows to leave out a picture was made.
#[windows_core::interface("71616dc8-fea5-5741-a3d8-591acc39a9ee")]
unsafe trait Turn: windows_core::IUnknown {
    fn iids(&self, count: *mut u32, ids: *mut *mut GUID) -> HRESULT;
    fn class(&self, name: *mut *mut std::ffi::c_void) -> HRESULT;
    fn trust(&self, level: *mut i32) -> HRESULT;
    fn turn(&self, turn: *mut u64) -> HRESULT;
}

pub struct Film {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    turn: u64,
    pace: i64,
    /// No picture was given yet.
    first: bool,
}

impl Film {
    /// `news` is set at each new picture.
    pub fn start(device: &ID3D11Device, screen: HMONITOR, without: HWND, news: News, pace: i64) -> Result<Film> {
        let item: GraphicsCaptureItem = unsafe { factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForMonitor(screen)? };
        let mut turn = 0;
        let (_, pool, session, _) = crate::rec_native::film(device, &item, |pool, session| {
            // Never with Windows' coloured frame around the screen, or with the window in it.
            session.SetIsBorderRequired(false)?;
            if session.IsBorderRequired()? {
                return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
            }
            let list: windows_collections::IIterable<WindowId> = vec![WindowId { Value: without.0 as u64 }].into();
            unsafe { session.cast::<LeavesOut>()?.leave_out(list.as_raw(), &mut turn).ok()? };
            let _ = session.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly);
            session.SetMinUpdateInterval(TimeSpan { Duration: pace * 10_000 })?;
            pool.FrameArrived(&TypedEventHandler::new(move |_: Ref<Direct3D11CaptureFramePool>, _| {
                news.set();
                Ok(())
            }))?;
            Ok(())
        })?;
        Ok(Film { pool, session, turn, pace, first: true })
    }

    /// At most one picture every `ms`.
    pub fn pace(&mut self, ms: i64) {
        if self.pace != ms && self.session.SetMinUpdateInterval(TimeSpan { Duration: ms * 10_000 }).is_ok() {
            self.pace = ms;
        }
    }

    /// Give the newest picture to `show`, with the parts that changed since the last one (none: maybe all, as for the first).
    pub fn newest(&mut self, show: impl FnOnce(&ID3D11Texture2D, Option<Vec<RECT>>)) -> Result<()> {
        let (mut last, mut parts) = (None, Some(Vec::new()));
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            let mut turn = 0;
            unsafe { frame.cast::<Turn>()?.turn(&mut turn).ok()? };
            // Made before the window was left out.
            if turn < self.turn {
                let _ = frame.Close();
                continue;
            }
            let new = frame.DirtyRegions().ok().map(|l| l.into_iter().map(|r| RECT { left: r.X, top: r.Y, right: r.X + r.Width, bottom: r.Y + r.Height }).collect::<Vec<_>>());
            parts = parts.zip(new).map(|(mut a, b)| {
                a.extend(b);
                a
            });
            if let Some(old) = last.replace(frame) {
                let _ = windows::Graphics::Capture::Direct3D11CaptureFrame::Close(&old);
            }
        }
        if let Some(frame) = last {
            let picture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            show(&picture, parts.filter(|_| !self.first));
            self.first = false;
            frame.Close()?;
        }
        Ok(())
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

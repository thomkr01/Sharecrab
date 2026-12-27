//! Pictures that Windows brings by itself: of one window, or of a whole screen.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use windows::core::{factory, Interface, Result};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::{RectInt32, SizeInt32};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::{Direct3D11::IDirect3DDxgiInterfaceAccess, Graphics::Capture::IGraphicsCaptureItemInterop};

/// For tests of a screen's reader: no screen is filmed.
#[cfg(test)]
pub static NONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Film {
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// Has something when a picture came.
    news: Receiver<()>,
    /// No longer the newest one once Windows' screens are others than at the start (their mode, place or colours).
    screens: Option<IDXGIFactory1>,
    /// Windows tells which parts changed.
    parts: bool,
    /// No picture was taken yet.
    first: bool,
    ended: bool,
}

fn interval(ms: u32) -> TimeSpan {
    TimeSpan { Duration: ms as i64 * 10_000 }
}

pub struct Shown {
    /// While it is here, Windows doesn't draw the next picture into this one.
    _kept: Direct3D11CaptureFrame,
    pub picture: ID3D11Texture2D,
    pub size: (i32, i32),
    /// The changed parts since the last picture. None: not known.
    pub changed: Option<Vec<RectInt32>>,
}

/// Keep Windows' COM (its MTA) until Sharecrab ends. It would end with the last thread that asked
/// for it, and the libraries behind a window's pictures would be unloaded: a crash, also when that
/// is just after the last picture, as they still work on their own threads then.
pub fn keep_com() {
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| {
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

impl Film {
    pub fn of_window(device: &ID3D11Device, window: isize) -> Result<Film> {
        keep_com();
        let item = unsafe { factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(HWND(window as _))? };
        Film::start(device, item, |session| {
            // No coloured frame on the screen (Windows 10 always shows it).
            let _ = session.SetIsBorderRequired(false);
            Ok(())
        })
    }

    /// None where Windows shows a coloured frame around the screen meanwhile, or gives too few pictures (before
    /// Windows 11 24H2). `parts`: which parts changed is wanted too.
    pub fn of_screen(device: &ID3D11Device, screen: HMONITOR, ms: u32, parts: bool) -> Option<Film> {
        #[cfg(test)]
        if NONE.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        if super::pc::windows_build() < 26100 {
            return None;
        }
        keep_com();
        let screens = unsafe { CreateDXGIFactory1() }.ok()?;
        let item = unsafe { factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?.CreateForMonitor(screen).ok()? };
        let mut film = Film::start(device, item, |session| {
            session.SetIsBorderRequired(false)?;
            if session.IsBorderRequired()? {
                return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
            }
            if parts {
                session.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly)?;
            }
            session.SetMinUpdateInterval(interval(ms))
        })
        .ok()?;
        (film.screens, film.parts) = (Some(screens), parts);
        Some(film)
    }

    /// `set` has the last word before the first picture.
    fn start(device: &ID3D11Device, item: GraphicsCaptureItem, set: impl FnOnce(&GraphicsCaptureSession) -> Result<()>) -> Result<Film> {
        // Windows brings the pictures from its own threads.
        let _ = unsafe { device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        let (came, news) = std::sync::mpsc::sync_channel(1);
        let (device, pool, session, size) = super::card::film(device, &item, |pool, session| {
            set(session)?;
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = came.try_send(());
                Ok(())
            }))
            .map(drop)
        })?;
        Ok(Film { device, pool, session, size, news, screens: None, parts: false, first: true, ended: false })
    }

    /// Let Windows give the next picture `ms` after the last one. (Else it leaves out all that come within about 16 ms:
    /// on a screen of 165 Hz, 55 a second are left. Before Windows 11 24H2 it has no such setting.)
    pub fn pace(&self, ms: u32) {
        let _ = self.session.SetMinUpdateInterval(interval(ms));
    }

    /// This film of a screen shows it no longer as it is, or has ended.
    pub fn outdated(&self) -> bool {
        self.ended || self.screens.as_ref().is_some_and(|s| !unsafe { s.IsCurrent() }.as_bool())
    }

    /// The newest picture since the last call. When there is none, the next one is waited for.
    pub fn newest(&mut self, wait: Duration) -> Option<Shown> {
        let until = Instant::now() + wait;
        let mut newest = None;
        let mut changed = (self.parts && !self.first).then(Vec::new);
        loop {
            loop {
                match self.pool.TryGetNextFrame() {
                    Ok(f) => {
                        let parts = f.DirtyRegions().ok().filter(|_| self.parts);
                        changed = changed.zip(parts).map(|(mut all, more)| {
                            all.extend(more);
                            all
                        });
                        newest = Some(f);
                    }
                    // (No error in it: there is no picture.)
                    Err(e) => {
                        self.ended |= e.code().is_err();
                        break;
                    }
                }
            }
            // (`news` can be of a picture that was taken already: then once more.)
            if newest.is_some() || self.news.recv_timeout(until.saturating_duration_since(Instant::now())).is_err() {
                break;
            }
        }
        let f = newest?;
        self.first = false;
        let size = f.ContentSize().unwrap_or(self.size);
        let picture = f.Surface().and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>()).and_then(|a| unsafe { a.GetInterface::<ID3D11Texture2D>() });
        if size != self.size {
            (self.size, self.ended) = (size, self.screens.is_some());
            let _ = self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size);
        }
        Some(Shown { _kept: f, picture: picture.ok()?, size: (size.Width, size.Height), changed })
    }

    pub fn stop(&self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.stop();
    }
}

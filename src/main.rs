//! Prints what Direct3D and Media Foundation can do on a Windows PC without a graphics card.
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

type Made = windows::core::Result<(ID3D11Device, ID3D11DeviceContext)>;

fn make(adapter: Option<&IDXGIAdapter>, kind: D3D_DRIVER_TYPE, video: bool) -> Made {
    let flags = if video { D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT } else { D3D11_CREATE_DEVICE_BGRA_SUPPORT };
    let (mut d, mut c) = (None, None);
    unsafe { D3D11CreateDevice(adapter, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))? };
    Ok((d.unwrap(), c.unwrap()))
}

fn texture(d: &ID3D11Device, w: u32, h: u32, format: DXGI_FORMAT, bind: i32, misc: i32) -> windows::core::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: bind as u32, CPUAccessFlags: 0, MiscFlags: misc as u32 };
    let mut t = None;
    unsafe { d.CreateTexture2D(&desc, None, Some(&mut t))? };
    Ok(t.unwrap())
}

fn plane(d: &ID3D11Device, t: &ID3D11Texture2D, format: DXGI_FORMAT) -> windows::core::Result<ID3D11RenderTargetView> {
    let desc = D3D11_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } } };
    let mut v = None;
    unsafe { d.CreateRenderTargetView(t, Some(&desc), Some(&mut v))? };
    Ok(v.unwrap())
}

/// Writes a short H.264 file. `manager`: with textures of its device, else from memory.
fn write(name: &str, on: Option<(&ID3D11Device, &ID3D11DeviceContext)>, hardware: bool) -> windows::core::Result<String> {
    const W: u32 = 1280;
    const H: u32 = 720;
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 4)?;
        let attrs = attrs.unwrap();
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
        if let Some((d, _)) = on {
            let _ = d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.unwrap();
            manager.ResetDevice(d, token)?;
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
        }
        let path = windows::core::HSTRING::from(std::env::temp_dir().join(name).as_os_str());
        let writer = MFCreateSinkWriterFromURL(&path, None, &attrs)?;
        let kind = |sub| -> windows::core::Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(W) << 32 | u64::from(H))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, 30 << 32 | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            Ok(t)
        };
        let out = kind(MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, 8_000_000)?;
        let s = writer.AddStream(&out)?;
        writer.SetInputMediaType(s, &kind(MFVideoFormat_NV12)?, None)?;
        writer.BeginWriting()?;
        let begun = Instant::now();
        for i in 0..30i64 {
            let buffer = match on {
                Some((d, c)) => {
                    let t = texture(d, W, H, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0, 0)?;
                    c.ClearRenderTargetView(&plane(d, &t, DXGI_FORMAT_R8_UNORM)?, &[0.1 + i as f32 / 60., 0., 0., 0.]);
                    c.ClearRenderTargetView(&plane(d, &t, DXGI_FORMAT_R8G8_UNORM)?, &[0.3, 0.6, 0., 0.]);
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &t, 0, false)?;
                    b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    b
                }
                None => {
                    let b = MFCreateMemoryBuffer(W * H * 3 / 2)?;
                    let mut p = std::ptr::null_mut();
                    b.Lock(&mut p, None, None)?;
                    std::ptr::write_bytes(p, 90 + i as u8, (W * H * 3 / 2) as usize);
                    b.Unlock()?;
                    b.SetCurrentLength(W * H * 3 / 2)?;
                    b
                }
            };
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(i * 333_333)?;
            sample.SetSampleDuration(333_333)?;
            writer.WriteSample(s, &sample)?;
        }
        writer.Finalize()?;
        let size = std::fs::metadata(std::env::temp_dir().join(name)).map(|m| m.len()).unwrap_or(0);
        Ok(format!("30 pictures, {size} bytes, {} ms", begun.elapsed().as_millis()))
    }
}

/// How many pictures of the screen Windows brings in a second.
fn film(d: &ID3D11Device) -> windows::core::Result<usize> {
    unsafe {
        let device = CreateDirect3D11DeviceFromDXGIDevice(&d.cast::<IDXGIDevice>()?)?.cast::<windows::Graphics::DirectX::Direct3D11::IDirect3DDevice>()?;
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = interop.CreateForMonitor(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size()?)?;
        let session = pool.CreateCaptureSession(&item)?;
        session.StartCapture()?;
        let (begun, mut n) = (Instant::now(), 0);
        while begun.elapsed() < Duration::from_secs(2) {
            n += usize::from(pool.TryGetNextFrame().is_ok());
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(n)
    }
}

fn look(name: &str, made: Made) {
    let (d, c) = match made {
        Ok(it) => it,
        Err(e) => return println!("{name}: no device: {e}"),
    };
    unsafe {
        let on = d.cast::<IDXGIDevice>().and_then(|x| x.GetAdapter()).and_then(|a| a.GetDesc()).map(|x| String::from_utf16_lossy(&x.Description).trim_end_matches('\0').to_string());
        println!("{name}: device on {on:?}, level {:#x}", d.GetFeatureLevel().0);
        println!("  NV12 support {:#x?}, video device {}", d.CheckFormatSupport(DXGI_FORMAT_NV12), d.cast::<ID3D11VideoDevice>().is_ok());
        let t = texture(&d, 1280, 720, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0, 0);
        println!("  NV12 picture to draw on: {:?}", t.as_ref().map(|t| (plane(&d, t, DXGI_FORMAT_R8_UNORM).is_ok(), plane(&d, t, DXGI_FORMAT_R8G8_UNORM).is_ok())));
        println!("  picture for GDI: {}", texture(&d, 256, 256, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0, D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0).is_ok());
        println!("  film of the screen: {:?}", film(&d));
        for hardware in [true, false] {
            println!("  H.264 of its pictures (hardware encoders {hardware}): {:?}", write("a.mp4", Some((&d, &c)), hardware));
        }
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        println!("films of the screen: {:?}", GraphicsCaptureSession::IsSupported());
        println!("H.264 from memory: {:?}", write("m.mp4", None, false));
        for (name, kind) in [("hardware", D3D_DRIVER_TYPE_HARDWARE), ("WARP", D3D_DRIVER_TYPE_WARP)] {
            for video in [false, true] {
                look(&format!("{name}, video {video}"), make(None, kind, video));
            }
        }
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for adapter in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            let desc = adapter.GetDesc1()?;
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
            println!("adapter {name}, vendor {:#x}, device {:#x}, flags {:#x}", desc.VendorId, desc.DeviceId, desc.Flags);
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let desc = output.GetDesc()?;
                println!("  screen {:?}, {:?}", desc.DesktopCoordinates, desc.Rotation);
                for video in [false, true] {
                    let read = make(Some(&adapter.cast()?), D3D_DRIVER_TYPE_UNKNOWN, video).and_then(|(d, _)| {
                        let read = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&d)?;
                        let (mut info, mut picture) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                        read.AcquireNextFrame(1000, &mut info, &mut picture)?;
                        Ok(info.LastPresentTime)
                    });
                    println!("  reader of the screen, video {video}: {read:?}");
                }
            }
        }
    }
    Ok(())
}

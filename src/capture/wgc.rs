use super::display::DisplayInfo;
use super::tone::{self, Tone};
use super::{texture, Image, Take};
use crate::error::{Error, Result};
use std::sync::Arc;
use windows::core::Interface;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// How many images wait at a time. One is the least there can be, and each takes a whole screen of video memory.
pub const POOL: i32 = 1;
/// Through the compositor the images come unevenly, and one alone would often be on its way when the next one comes.
pub const POOL_THROUGH: i32 = 3;

/// Set by Windows whenever an image has come.
struct Bell(HANDLE);

// A handle may be used from any thread.
unsafe impl Send for Bell {}
unsafe impl Sync for Bell {}

impl Drop for Bell {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Windows Graphics Capture. Desktop Duplication always holds three images, this only as many as asked for.
pub struct Wgc {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    bell: Arc<Bell>,
    pointer: bool,
    /// Only on an HDR screen: the image in ordinary colours.
    tone: Option<(Tone, ID3D11Texture2D)>,
    /// Whether images are fetched one by one as they come.
    pub single: bool,
    pub w: u32,
    pub h: u32,
}

impl Wgc {
    pub fn open(info: &DisplayInfo, device: &ID3D11Device, context: &ID3D11DeviceContext, pointer: bool, fps: u32, images: i32) -> Result<Self> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            let dxgi: IDXGIDevice = device.cast()?;
            let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(info.monitor())?;
            let size = item.Size()?;
            let (w, h) = (size.Width.max(1) as u32, size.Height.max(1) as u32);
            let tone = if tone::hdr_screen(info) {
                let plain = texture(device, w, h, 0)?;
                Some((Tone::new(device, context, &plain, tone::white(&info.device_name))?, plain))
            } else {
                None
            };
            let format = if tone.is_some() { DirectXPixelFormat::R16G16B16A16Float } else { DirectXPixelFormat::B8G8R8A8UIntNormalized };
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &rt,
                format,
                images,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(pointer);
            // Older systems draw a yellow frame around the screen and know no way to leave it out.
            session.SetIsBorderRequired(false)?;
            // Newer ones hold back to 60 images a second unless told otherwise. A little more than half the time
            // between two frames of the video leaves none of them without an image of its own, and a fast
            // screen is not copied for nothing.
            // Less than a millisecond is not understood.
            let _ = session.SetMinUpdateInterval(TimeSpan { Duration: (5_500_000 / fps.max(1) as i64).max(10_000) });
            let bell = Arc::new(Bell(CreateEventW(None, false, false, None)?));
            let ring = bell.clone();
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = SetEvent(ring.0);
                Ok(())
            }))?;
            session.StartCapture()?;
            Ok(Self { pool, session, bell, pointer, tone, single: images == 1, w, h })
        }
    }

    /// Images want to be fetched at once: while the only one is not given back, no other can come.
    pub fn arrived(&self) -> HANDLE {
        self.bell.0
    }

    pub fn grab(&mut self, pointer: bool, take: Take) -> Result<bool> {
        if pointer != self.pointer {
            self.pointer = pointer;
            let _ = self.session.SetIsCursorCaptureEnabled(pointer);
        }
        // Older frames are only taken off the queue.
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = last.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(f) = last else { return Ok(false) };
        let s = f.ContentSize()?;
        if s.Width as u32 != self.w || s.Height as u32 != self.h {
            return Err(Error::Lost);
        }
        // The pool reuses its textures: the frame goes back only after the image is taken.
        let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
        let texture = unsafe { access.GetInterface::<ID3D11Texture2D>()? };
        let image = match &mut self.tone {
            Some((tone, plain)) => {
                tone.draw(&texture)?;
                &*plain
            }
            None => &texture,
        };
        let r = take(&Image { texture: image, pointer: None, w: self.w, h: self.h, turn: 1 });
        let _ = f.Close();
        r.map(|()| true)
    }
}

impl Drop for Wgc {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

use super::display::DisplayInfo;
use super::dxgi::texture;
use crate::error::{Error, Result};
use windows::core::Interface;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// Windows Graphics Capture, for screens that Desktop Duplication cannot open.
pub struct Wgc {
    context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    own: ID3D11Texture2D,
    pub w: u32,
    pub h: u32,
}

impl Wgc {
    pub fn open(info: &DisplayInfo, device: &ID3D11Device, context: &ID3D11DeviceContext, pointer: bool) -> Result<Self> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            let dxgi: IDXGIDevice = device.cast()?;
            let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(info.monitor())?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &rt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(pointer);
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture()?;
            let (w, h) = (size.Width.max(1) as u32, size.Height.max(1) as u32);
            Ok(Self { context: context.clone(), pool, session, own: texture(device, w, h, 0)?, w, h })
        }
    }

    pub fn grab(&mut self) -> Result<Option<ID3D11Texture2D>> {
        // Older frames are only taken off the queue.
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = last.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(f) = last else { return Ok(None) };
        let s = f.ContentSize()?;
        if s.Width as u32 != self.w || s.Height as u32 != self.h {
            return Err(Error::Lost);
        }
        // The pool reuses its textures, so the image is copied before the frame goes back.
        unsafe {
            let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
            self.context.CopyResource(&self.own, &access.GetInterface::<ID3D11Texture2D>()?);
        }
        let _ = f.Close();
        Ok(Some(self.own.clone()))
    }
}

impl Drop for Wgc {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

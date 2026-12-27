use crate::error::{Error, Result};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, HMONITOR,
};

#[derive(Debug, Clone)]
pub struct DisplayInfo {
    /// Device name such as `\\.\DISPLAY1`
    pub device_name: String,
    pub adapter_luid: LUID,
    pub output_index: u32,
    pub width: u32,
    pub height: u32,
    /// Refreshes a second.
    pub hz: u32,
    pub is_primary: bool,
    /// Top left corner on the desktop, in pixels.
    pub x: i32,
    pub y: i32,
    pub hmonitor: isize,
}

impl DisplayInfo {
    pub fn monitor(&self) -> HMONITOR {
        HMONITOR(self.hmonitor as *mut core::ffi::c_void)
    }
}

/// Enumerates all active Windows displays paired with their owning DXGI adapter.
/// Handles NVIDIA Optimus / hybrid laptops where the iGPU owns the display output.
pub fn enumerate_displays() -> Result<Vec<DisplayInfo>> {
    let mut displays = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let desc = adapter.GetDesc1()?;
            let luid = desc.AdapterLuid;

            let mut output_index = 0u32;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                if let Ok(info) = build_display_info(
                    &output,
                    output_index,
                    luid,
                ) {
                    displays.push(info);
                }
                output_index += 1;
            }
            adapter_index += 1;
        }
    }

    // Sort primary display first, then by device name.
    displays.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    Ok(displays)
}

unsafe fn build_display_info(
    output: &IDXGIOutput,
    output_index: u32,
    luid: LUID,
) -> Result<DisplayInfo> {
    let odesc = output.GetDesc()?;
    let device_name = wide_nul_to_string(&odesc.DeviceName);
    let coords = odesc.DesktopCoordinates;
    let is_primary = coords.left == 0 && coords.top == 0;
    let mut width = (coords.right - coords.left).unsigned_abs();
    let mut height = (coords.bottom - coords.top).unsigned_abs();

    let mut hz = 0;
    // Query physical mode resolution and refresh rate (not DPI-scaled bounds).
    let wide_name: Vec<u16> = device_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if EnumDisplaySettingsW(
        windows::core::PCWSTR(wide_name.as_ptr()),
        ENUM_CURRENT_SETTINGS,
        &mut dm,
    )
    .as_bool()
    {
        if dm.dmPelsWidth > 0 && dm.dmPelsHeight > 0 {
            width = dm.dmPelsWidth;
            height = dm.dmPelsHeight;
        }
        hz = dm.dmDisplayFrequency;
    }

    Ok(DisplayInfo {
        device_name,
        adapter_luid: luid,
        output_index,
        width,
        height,
        hz,
        is_primary,
        x: coords.left,
        y: coords.top,
        hmonitor: odesc.Monitor.0 as isize,
    })
}

pub fn find_adapter_by_luid(luid: LUID) -> Result<IDXGIAdapter1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(idx) {
            let desc = adapter.GetDesc1()?;
            if desc.AdapterLuid.LowPart == luid.LowPart
                && desc.AdapterLuid.HighPart == luid.HighPart
            {
                return Ok(adapter);
            }
            idx += 1;
        }
    }
    Err(Error::Capture("no adapter for the display".into()))
}

pub fn find_display(preferred_name: &str) -> Result<DisplayInfo> {
    let displays = enumerate_displays()?;
    if displays.is_empty() {
        return Err(Error::Capture("no active displays".into()));
    }
    if !preferred_name.trim().is_empty() {
        if let Some(found) = displays
            .iter()
            .find(|d| d.device_name.eq_ignore_ascii_case(preferred_name))
        {
            return Ok(found.clone());
        }
    }
    Ok(displays[0].clone())
}

pub fn luid_eq(a: LUID, b: LUID) -> bool {
    a.LowPart == b.LowPart && a.HighPart == b.HighPart
}

pub fn wide_nul_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

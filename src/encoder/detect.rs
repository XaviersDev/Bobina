use crate::capture::display::{luid_eq, wide_nul_to_string};
use crate::encoder::nvenc_sys::*;
use crate::error::{Error, Result};
use libloading::Library;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};

pub const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;

/// The graphics card that encodes.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub luid: LUID,
    pub vendor: u32,
}

#[derive(Clone)]
pub struct Card {
    pub adapter: IDXGIAdapter1,
    pub name: String,
    pub vendor: u32,
    pub luid: LUID,
    pub memory: u64,
}

/// The cards that can encode, as Windows orders them. One card may be listed twice by a virtual screen.
pub fn cards() -> Vec<Card> {
    let mut v: Vec<Card> = Vec::new();
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return v };
        for n in 0.. {
            let Ok(adapter) = f.EnumAdapters1(n) else { break };
            let Ok(d) = adapter.GetDesc1() else { continue };
            let name = wide_nul_to_string(&d.Description);
            if !matches!(d.VendorId, NVIDIA | AMD | INTEL) || v.iter().any(|c| c.name == name) {
                continue;
            }
            v.push(Card { adapter, name, vendor: d.VendorId, luid: d.AdapterLuid, memory: d.DedicatedVideoMemory as u64 });
        }
    }
    v
}

/// The chosen card, otherwise NVIDIA's, otherwise the one the screen hangs on.
pub fn open_gpu(name: &str, screen: LUID) -> Result<Gpu> {
    let list = cards();
    let c = list
        .iter()
        .find(|c| !name.is_empty() && c.name == name)
        .or_else(|| list.iter().find(|c| c.vendor == NVIDIA))
        .or_else(|| list.iter().find(|c| luid_eq(c.luid, screen)))
        .or(list.first())
        .ok_or(Error::NoGpu)?;
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            &c.adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| Error::Driver(format!("D3D11CreateDevice failed: {e}")))?;
    }
    let (device, context) = device.zip(context).ok_or_else(|| Error::Driver("no device".into()))?;
    tracing::info!("{}, {} MB", c.name, c.memory >> 20);
    Ok(Gpu { device, context, luid: c.luid, vendor: c.vendor })
}

/// Loads `nvEncodeAPI64.dll` and initializes the NVENC function dispatch table
/// using the best matching `NvencApiProfile` for the installed NVIDIA driver.
pub fn load_nvenc_api() -> Result<(Library, Box<NV_ENCODE_API_FUNCTION_LIST>, NvencApiProfile)> {
    unsafe {
        let lib = Library::new("nvEncodeAPI64.dll").map_err(|e| {
            Error::Driver(format!(
                "Could not load nvEncodeAPI64.dll ({e}). Install or update NVIDIA drivers."
            ))
        })?;

        let get_max_ver: libloading::Symbol<FnNvEncodeAPIGetMaxSupportedVersion> = lib
            .get(b"NvEncodeAPIGetMaxSupportedVersion\0")
            .map_err(|e| {
                Error::Driver(format!(
                    "Missing NvEncodeAPIGetMaxSupportedVersion: {e}"
                ))
            })?;

        let mut max_ver = 0u32;
        let status = get_max_ver(&mut max_ver);
        if status != NV_ENC_SUCCESS {
            return Err(Error::Nvenc {
                code: status,
                message: format!(
                    "NvEncodeAPIGetMaxSupportedVersion failed ({})",
                    status_name(status)
                ),
            });
        }
        let profile = NvencApiProfile::for_max_driver_version(max_ver).ok_or_else(|| {
            Error::Driver(format!(
                "NVIDIA driver reports NVENC API v{}.{}, but this program needs v12.0 or newer (driver 522.25+).",
                max_ver >> 4,
                max_ver & 0xF
            ))
        })?;
        tracing::info!(
            max_major = max_ver >> 4,
            max_minor = max_ver & 0xF,
            selected_major = profile.major,
            selected_minor = profile.minor,
            "nvEncodeAPI64.dll negotiated API profile"
        );

        let create_instance: libloading::Symbol<FnNvEncodeAPICreateInstance> =
            lib.get(b"NvEncodeAPICreateInstance\0").map_err(|e| {
                Error::Driver(format!("Missing NvEncodeAPICreateInstance: {e}"))
            })?;

        let mut fn_list = Box::new(NV_ENCODE_API_FUNCTION_LIST::default());
        fn_list.version = profile.fn_list_ver;
        let status = create_instance(&mut *fn_list);
        if status != NV_ENC_SUCCESS {
            return Err(Error::Nvenc {
                code: status,
                message: format!(
                    "NvEncodeAPICreateInstance failed ({}) — driver max API v{}.{}",
                    status_name(status),
                    max_ver >> 4,
                    max_ver & 0xF
                ),
            });
        }

        Ok((lib, fn_list, profile))
    }
}


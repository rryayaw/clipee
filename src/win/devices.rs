//! Enumerate monitors (DXGI outputs) and microphones (WASAPI capture endpoints).

use anyhow::Result;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};

pub struct Monitor {
    pub adapter: IDXGIAdapter1,
    pub output: IDXGIOutput,
    pub width: u32,
    pub height: u32,
    pub origin: POINT,
    pub vendor_id: u32,
}

impl Monitor {
    pub fn label(&self, index: usize) -> String {
        let primary = if self.origin.x == 0 && self.origin.y == 0 {
            " · Main"
        } else {
            ""
        };
        format!(
            "{} · {}\u{d7}{}{}",
            index + 1,
            self.width,
            self.height,
            primary
        )
    }
}

/// All monitors attached to the desktop, in adapter/output order.
pub fn monitors() -> Result<Vec<Monitor>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut list = Vec::new();
    let mut a = 0;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(a) } {
            Ok(adapter) => adapter,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        let vendor_id = unsafe { adapter.GetDesc1() }
            .map(|d| d.VendorId)
            .unwrap_or(0);
        let mut o = 0;
        loop {
            let output = match unsafe { adapter.EnumOutputs(o) } {
                Ok(output) => output,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.into()),
            };
            let desc = unsafe { output.GetDesc()? };
            if desc.AttachedToDesktop.as_bool() {
                let r = desc.DesktopCoordinates;
                list.push(Monitor {
                    adapter: adapter.clone(),
                    output,
                    width: (r.right - r.left).unsigned_abs(),
                    height: (r.bottom - r.top).unsigned_abs(),
                    origin: POINT {
                        x: r.left,
                        y: r.top,
                    },
                    vendor_id,
                });
            }
            o += 1;
        }
        a += 1;
    }
    Ok(list)
}

pub struct Mic {
    pub id: String,
    pub name: String,
}

/// Active microphones / capture devices.
pub fn mics() -> Result<Vec<Mic>> {
    let mut list = Vec::new();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            let id_ptr = device.GetId()?;
            let id = id_ptr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id_ptr.0 as *const _));
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "Microphone".to_string());
            list.push(Mic { id, name });
        }
    }
    Ok(list)
}

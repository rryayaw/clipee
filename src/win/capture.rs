//! Screen capture with DXGI Desktop Duplication, and BGRA → NV12 conversion on the GPU's
//! video processor. Frames never leave video memory.

use crate::log;
use crate::win::devices::Monitor;
use anyhow::{Context, Result, anyhow, bail};
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{BOOL, Interface};

/// NV12 textures handed to the encoder. The encoder may hold a few frames while it works,
/// so they are recycled round-robin.
const POOL_SIZE: usize = 8;

pub enum Poll {
    /// A new desktop image was captured.
    NewFrame,
    /// Nothing changed on screen before the timeout.
    Timeout,
}

pub struct Capture {
    pub device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutput1,
    dupl: Option<IDXGIOutputDuplication>,
    /// Desktop size.
    src_w: u32,
    src_h: u32,
    /// Encoded size (even, as H.264 4:2:0 requires).
    pub width: u32,
    pub height: u32,
    pub vendor_id: u32,
    frame: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    vctx: ID3D11VideoContext,
    vdev: ID3D11VideoDevice,
    venum: ID3D11VideoProcessorEnumerator,
    vproc: ID3D11VideoProcessor,
    pool: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

fn create_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .context("creating Direct3D 11 device")?;
    }
    let device = device.ok_or_else(|| anyhow!("no D3D11 device"))?;
    let context = context.ok_or_else(|| anyhow!("no D3D11 context"))?;
    // The encoder uses the same device from its own threads.
    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
    // Ask the scheduler to favour our (tiny) GPU work so a busy game does not starve it.
    if let Ok(dxgi) = device.cast::<IDXGIDevice>() {
        unsafe {
            let _ = dxgi.SetGPUThreadPriority(7);
        }
    }
    Ok((device, context))
}

fn duplicate(output: &IDXGIOutput1, device: &ID3D11Device) -> Result<IDXGIOutputDuplication> {
    // DuplicateOutput1 lets Windows tone-map HDR desktops to 8-bit BGRA for us.
    if let Ok(out5) = output.cast::<IDXGIOutput5>() {
        let formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
        if let Ok(d) = unsafe { out5.DuplicateOutput1(device, 0, &formats) } {
            return Ok(d);
        }
    }
    unsafe { output.DuplicateOutput(device) }.context("starting desktop duplication")
}

impl Capture {
    pub fn open(monitor: &Monitor, fps: u32) -> Result<Capture> {
        let (device, context) = create_device(&monitor.adapter)?;
        let output: IDXGIOutput1 = monitor.output.cast()?;
        let dupl = duplicate(&output, &device)?;
        let desc = unsafe { dupl.GetDesc() };
        let (src_w, src_h) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
        if src_w < 64 || src_h < 64 {
            bail!("monitor reports an invalid size {src_w}x{src_h}");
        }
        let (width, height) = (src_w & !1, src_h & !1);

        let vdev: ID3D11VideoDevice = device.cast().context("GPU has no video processor")?;
        let vctx: ID3D11VideoContext = context.cast()?;
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            InputWidth: src_w,
            InputHeight: src_h,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            },
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let venum = unsafe { vdev.CreateVideoProcessorEnumerator(&content)? };
        let vproc = unsafe { vdev.CreateVideoProcessor(&venum, 0)? };
        unsafe {
            // Input: full-range RGB. Output: BT.709 limited-range YCbCr (what players expect).
            let input_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
            let output_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: (1 << 2) | (1 << 4),
            };
            vctx.VideoProcessorSetStreamColorSpace(&vproc, 0, &input_cs);
            vctx.VideoProcessorSetOutputColorSpace(&vproc, &output_cs);
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vproc, 0, false);
            vctx.VideoProcessorSetStreamFrameFormat(
                &vproc,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            let source = rect(src_w, src_h);
            vctx.VideoProcessorSetStreamSourceRect(&vproc, 0, true, Some(&source));
            // The default destination is empty, which draws nothing.
            let dest = rect(width, height);
            vctx.VideoProcessorSetStreamDestRect(&vproc, 0, true, Some(&dest));
        }

        let mut pool = Vec::with_capacity(POOL_SIZE);
        for _ in 0..POOL_SIZE {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let tex = create_texture(&device, &desc).or_else(|_| {
                // Some drivers refuse VIDEO_ENCODER bind on NV12 render targets.
                let desc = D3D11_TEXTURE2D_DESC {
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..desc
                };
                create_texture(&device, &desc)
            })?;
            let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut view = None;
            unsafe {
                vdev.CreateVideoProcessorOutputView(&tex, &venum, &view_desc, Some(&mut view))?
            };
            pool.push((tex, view.ok_or_else(|| anyhow!("no output view"))?));
        }

        log::info(&format!(
            "capture: {src_w}x{src_h} desktop, encoding {width}x{height}@{fps}"
        ));
        Ok(Capture {
            device,
            context,
            output,
            dupl: Some(dupl),
            src_w,
            src_h,
            width,
            height,
            vendor_id: monitor.vendor_id,
            frame: None,
            vctx,
            vdev,
            venum,
            vproc,
            pool,
            next: 0,
        })
    }

    /// Wait up to `timeout_ms` for the desktop to change and keep a copy of it.
    pub fn poll(&mut self, timeout_ms: u32) -> Result<Poll> {
        if self.dupl.is_none() {
            // Access was lost (UAC prompt, lock screen, mode change): try to get it back.
            match duplicate(&self.output, &self.device) {
                Ok(d) => {
                    let desc = unsafe { d.GetDesc() };
                    if desc.ModeDesc.Width != self.src_w || desc.ModeDesc.Height != self.src_h {
                        bail!("monitor resolution changed");
                    }
                    self.dupl = Some(d);
                }
                Err(_) => {
                    std::thread::sleep(std::time::Duration::from_millis(timeout_ms.max(1) as u64));
                    return Ok(Poll::Timeout);
                }
            }
        }
        let dupl = self.dupl.clone().unwrap();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match unsafe { dupl.AcquireNextFrame(timeout_ms, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Poll::Timeout),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == DXGI_ERROR_INVALID_CALL => {
                log::warn(&format!("desktop duplication lost: {e}"));
                self.dupl = None;
                return Ok(Poll::Timeout);
            }
            Err(e) => return Err(e).context("capturing the screen"),
        }
        let result = self.copy_frame(&info, resource);
        unsafe {
            let _ = dupl.ReleaseFrame();
        }
        result
    }

    fn copy_frame(
        &mut self,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
    ) -> Result<Poll> {
        // Only the mouse moved: the image is unchanged.
        if info.LastPresentTime == 0 && self.frame.is_some() {
            return Ok(Poll::Timeout);
        }
        let Some(resource) = resource else {
            return Ok(Poll::Timeout);
        };
        let src: ID3D11Texture2D = resource.cast()?;
        if self.frame.is_none() {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut desc) };
            let desc = D3D11_TEXTURE2D_DESC {
                MipLevels: 1,
                ArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            let tex = create_texture(&self.device, &desc)?;
            let view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view = None;
            unsafe {
                self.vdev.CreateVideoProcessorInputView(
                    &tex,
                    &self.venum,
                    &view_desc,
                    Some(&mut view),
                )?
            };
            self.frame = Some((tex, view.ok_or_else(|| anyhow!("no input view"))?));
        }
        let (dst, _) = self.frame.as_ref().unwrap();
        unsafe { self.context.CopyResource(dst, &src) };
        Ok(Poll::NewFrame)
    }

    /// Convert the latest desktop image to NV12. `None` until the first frame arrives.
    pub fn convert(&mut self) -> Result<Option<ID3D11Texture2D>> {
        let Some((_, in_view)) = self.frame.as_ref() else {
            return Ok(None);
        };
        let (out_tex, out_view) = &self.pool[self.next];
        self.next = (self.next + 1) % self.pool.len();
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL::from(true),
            pInputSurface: ManuallyDrop::new(Some(in_view.clone())),
            ..Default::default()
        };
        let mut streams = [stream];
        let result = unsafe {
            self.vctx
                .VideoProcessorBlt(&self.vproc, out_view, 0, &streams)
        };
        unsafe { ManuallyDrop::drop(&mut streams[0].pInputSurface) };
        result.context("converting frame to NV12")?;
        Ok(Some(out_tex.clone()))
    }
}

fn rect(width: u32, height: u32) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    }
}

fn create_texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut tex = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut tex))? };
    tex.ok_or_else(|| anyhow!("CreateTexture2D returned nothing"))
}

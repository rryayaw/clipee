//! H.264 encoding on the GPU through Media Foundation's hardware encoder MFTs. The same
//! code drives NVIDIA NVENC, AMD AMF/VCE and Intel Quick Sync.

use crate::core::annexb;
use crate::log;
use anyhow::{Context, Result, anyhow, bail};
use std::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

pub struct EncodedFrame {
    pub pts: i64,
    pub duration: i64,
    pub keyframe: bool,
    /// Annex B.
    pub data: Vec<u8>,
}

pub struct H264Encoder {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    _manager: IMFDXGIDeviceManager,
    need_input: u32,
    provides_samples: bool,
    output_size: u32,
    /// SPS/PPS from the output media type, for encoders that leave them out of keyframes.
    sequence_header: Option<Vec<u8>>,
    pub name: String,
}

fn vendor_tag(vendor_id: u32) -> String {
    format!("VEN_{vendor_id:04X}")
}

fn activate_string(a: &IMFActivate, key: &GUID) -> Option<String> {
    unsafe {
        let mut ptr = windows::core::PWSTR::null();
        let mut len = 0u32;
        a.GetAllocatedString(key, &mut ptr, &mut len).ok()?;
        let s = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0 as *const _));
        s
    }
}

/// Hardware H.264 encoders, the one on `vendor_id`'s GPU first.
fn find_encoders(vendor_id: u32) -> Result<Vec<(String, IMFActivate)>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut list = Vec::new();
    unsafe {
        let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut ptr,
            &mut count,
        )
        .context("listing hardware video encoders")?;
        if !ptr.is_null() {
            let items = std::slice::from_raw_parts_mut(ptr, count as usize);
            for item in items.iter_mut() {
                if let Some(a) = item.take() {
                    let name = activate_string(&a, &MFT_FRIENDLY_NAME_Attribute)
                        .unwrap_or_else(|| "hardware encoder".into());
                    let vendor = activate_string(&a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute)
                        .unwrap_or_default();
                    list.push((vendor, name, a));
                }
            }
            CoTaskMemFree(Some(ptr as *const _));
        }
    }
    let tag = vendor_tag(vendor_id);
    list.sort_by_key(|(vendor, _, _)| !vendor.eq_ignore_ascii_case(&tag));
    Ok(list.into_iter().map(|(_, name, a)| (name, a)).collect())
}

fn set_codec_value(api: &ICodecAPI, key: &GUID, value: VARIANT, name: &str) {
    if let Err(e) = unsafe { api.SetValue(key, &value) } {
        log::info(&format!("encoder ignores {name}: {e}"));
    }
}

fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

impl H264Encoder {
    pub fn new(
        device: &ID3D11Device,
        vendor_id: u32,
        width: u32,
        height: u32,
        fps: u32,
        kbps: u32,
    ) -> Result<H264Encoder> {
        let candidates = find_encoders(vendor_id)?;
        if candidates.is_empty() {
            bail!("no hardware H.264 encoder found (is the graphics driver installed?)");
        }
        let mut last_err = anyhow!("no encoder tried");
        for (name, activate) in candidates {
            match Self::open(&activate, device, width, height, fps, kbps) {
                Ok(mut enc) => {
                    enc.name = name;
                    log::info(&format!(
                        "encoder: {} {width}x{height}@{fps} {kbps} kbps",
                        enc.name
                    ));
                    return Ok(enc);
                }
                Err(e) => {
                    log::warn(&format!("encoder {name} failed: {e:#}"));
                    unsafe {
                        let _ = activate.ShutdownObject();
                    }
                    last_err = e;
                }
            }
        }
        Err(last_err)
    }

    fn open(
        activate: &IMFActivate,
        device: &ID3D11Device,
        width: u32,
        height: u32,
        fps: u32,
        kbps: u32,
    ) -> Result<H264Encoder> {
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let attrs = transform.GetAttributes()?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
                bail!("encoder is not asynchronous");
            }
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);

            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or_else(|| anyhow!("no DXGI device manager"))?;
            manager.ResetDevice(device, token)?;
            transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .context("giving the encoder our GPU device")?;

            if let Ok(api) = transform.cast::<ICodecAPI>() {
                set_codec_value(
                    &api,
                    &CODECAPI_AVEncCommonRateControlMode,
                    VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                    "CBR",
                );
                set_codec_value(
                    &api,
                    &CODECAPI_AVEncCommonMeanBitRate,
                    VARIANT::from(kbps * 1000),
                    "bitrate",
                );
                set_codec_value(
                    &api,
                    &CODECAPI_AVEncMPVGOPSize,
                    VARIANT::from(fps * 2),
                    "GOP size",
                );
                set_codec_value(
                    &api,
                    &CODECAPI_AVEncMPVDefaultBPictureCount,
                    VARIANT::from(0u32),
                    "no B-frames",
                );
                set_codec_value(
                    &api,
                    &CODECAPI_AVLowLatencyMode,
                    VARIANT::from(true),
                    "low latency",
                );
            }

            let out_type = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, kbps * 1000)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            out_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            transform
                .SetOutputType(0, &out_type, 0)
                .context("setting H.264 output type")?;

            let in_type = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            transform
                .SetInputType(0, &in_type, 0)
                .context("setting NV12 input type")?;

            let info = transform.GetOutputStreamInfo(0)?;
            let provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32
                != 0;
            let events: IMFMediaEventGenerator = transform.cast()?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(H264Encoder {
                transform,
                events,
                _manager: manager,
                need_input: 0,
                provides_samples,
                output_size: info.cbSize.max(width * height * 3 / 2),
                sequence_header: None,
                name: String::new(),
            })
        }
    }

    /// Handle every pending encoder event; finished frames are appended to `out`.
    pub fn pump(&mut self, out: &mut Vec<EncodedFrame>) -> Result<()> {
        loop {
            let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e).context("reading encoder events"),
            };
            let kind = unsafe { event.GetType()? };
            match kind {
                k if k == METransformNeedInput.0 as u32 => self.need_input += 1,
                k if k == METransformHaveOutput.0 as u32 => {
                    if let Some(frame) = self.take_output()? {
                        out.push(frame);
                    }
                }
                k if k == MEError.0 as u32 => {
                    let status = unsafe { event.GetStatus() }.unwrap_or_default();
                    bail!("encoder error {status:?}");
                }
                _ => {}
            }
        }
    }

    /// Ask for the next frame to be a keyframe (if the encoder ignored our GOP size).
    pub fn request_keyframe(&self) {
        if let Ok(api) = self.transform.cast::<ICodecAPI>() {
            set_codec_value(
                &api,
                &CODECAPI_AVEncVideoForceKeyFrame,
                VARIANT::from(1u32),
                "force keyframe",
            );
        }
    }

    fn sequence_header(&mut self) -> Option<Vec<u8>> {
        if self.sequence_header.is_none() {
            unsafe {
                let t = self.transform.GetOutputCurrentType(0).ok()?;
                let size = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize;
                let mut buf = vec![0u8; size];
                t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None)
                    .ok()?;
                if annexb::find_params(&buf).is_some() {
                    self.sequence_header = Some(buf);
                }
            }
        }
        self.sequence_header.clone()
    }

    pub fn wants_input(&self) -> bool {
        self.need_input > 0
    }

    pub fn encode(&mut self, texture: &ID3D11Texture2D, pts: i64, duration: i64) -> Result<()> {
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            if let Ok(b2) = buffer.cast::<IMF2DBuffer>()
                && let Ok(len) = b2.GetContiguousLength()
            {
                let _ = buffer.SetCurrentLength(len);
            }
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            self.transform
                .ProcessInput(0, &sample, 0)
                .context("sending frame to encoder")?;
        }
        self.need_input -= 1;
        Ok(())
    }

    fn take_output(&mut self) -> Result<Option<EncodedFrame>> {
        unsafe {
            let own_sample = if self.provides_samples {
                None
            } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(self.output_size)?)?;
                Some(s)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(own_sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let sample = ManuallyDrop::take(&mut buffers[0].pSample);
            drop(ManuallyDrop::take(&mut buffers[0].pEvents));
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // The encoder wants its output type confirmed again.
                    let t = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &t, 0)?;
                    return Ok(None);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) => return Err(e).context("reading encoded frame"),
            }
            let Some(sample) = sample else {
                return Ok(None);
            };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            buffer.Unlock()?;
            let pts = sample.GetSampleTime().unwrap_or(0);
            let duration = sample.GetSampleDuration().unwrap_or(0);
            let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0
                || annexb::contains_idr(&data);
            let mut data = data;
            if keyframe
                && annexb::find_params(&data).is_none()
                && let Some(mut header) = self.sequence_header()
            {
                header.extend_from_slice(&data);
                data = header;
            }
            Ok(Some(EncodedFrame {
                pts,
                duration,
                keyframe,
                data,
            }))
        }
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

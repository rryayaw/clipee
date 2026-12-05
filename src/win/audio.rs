//! Audio thread: WASAPI loopback (everything you hear) + optional microphone, mixed and
//! encoded to AAC with the Media Foundation AAC encoder.

use crate::core::export::{AAC_FRAME_TICKS, AUDIO_KBPS};
use crate::core::mixer::{BLOCK_FRAMES, Block, CHANNELS, Mixer, RATE};
use crate::core::segment::{Sample, Track};
use crate::log;
use crate::win::app::{RecMsg, Status};
use crate::win::util::{now_ticks, wide};
use anyhow::{Context, Result, anyhow};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{
    SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::PCWSTR;

/// Live microphone settings, changed from the tray menu without restarting the thread.
pub struct MicSettings {
    pub enabled: AtomicBool,
    pub volume: AtomicU32,
    pub device: Mutex<Option<String>>,
    /// Bumped whenever the device or on/off changes, so the thread reopens the mic.
    pub generation: AtomicU64,
}

impl MicSettings {
    pub fn new(enabled: bool, volume: u32, device: Option<String>) -> Self {
        MicSettings {
            enabled: AtomicBool::new(enabled),
            volume: AtomicU32::new(volume),
            device: Mutex::new(device),
            generation: AtomicU64::new(0),
        }
    }

    pub fn update(&self, enabled: bool, volume: u32, device: Option<String>) {
        let changed = self.enabled.load(Ordering::Relaxed) != enabled
            || *self.device.lock().unwrap() != device;
        self.enabled.store(enabled, Ordering::Relaxed);
        self.volume.store(volume, Ordering::Relaxed);
        *self.device.lock().unwrap() = device;
        if changed {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
    }
}

const POLL: Duration = Duration::from_millis(10);
const RETRY: Duration = Duration::from_secs(2);

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

fn device_id(device: &IMMDevice) -> String {
    unsafe {
        match device.GetId() {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

fn float_stereo_format() -> WAVEFORMATEXTENSIBLE {
    let block_align = (CHANNELS * 4) as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * block_align as u32,
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

fn open_stream(device: &IMMDevice, loopback: bool) -> Result<Stream> {
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = float_stereo_format();
        let mut flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if loopback {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // 200 ms device buffer: plenty of slack for our 10 ms polling.
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                2_000_000,
                0,
                &format.Format,
                None,
            )
            .context("initialising audio stream")?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok(Stream {
            client,
            capture,
            id: device_id(device),
        })
    }
}

/// Read every waiting packet. `Err` means the device is gone.
fn drain(stream: &Stream, mut push: impl FnMut(Option<&[f32]>, usize)) -> Result<()> {
    unsafe {
        loop {
            let frames = stream.capture.GetNextPacketSize()?;
            if frames == 0 {
                return Ok(());
            }
            let mut data = std::ptr::null_mut();
            let mut n = 0u32;
            let mut flags = 0u32;
            stream
                .capture
                .GetBuffer(&mut data, &mut n, &mut flags, None, None)?;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                push(None, n as usize);
            } else {
                let samples = std::slice::from_raw_parts(data as *const f32, n as usize * CHANNELS);
                push(Some(samples), n as usize);
            }
            stream.capture.ReleaseBuffer(n)?;
        }
    }
}

struct AacEncoder {
    transform: IMFTransform,
    output_size: u32,
}

impl AacEncoder {
    fn new() -> Result<AacEncoder> {
        unsafe {
            let input = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Audio,
                guidSubtype: MFAudioFormat_PCM,
            };
            let output = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Audio,
                guidSubtype: MFAudioFormat_AAC,
            };
            let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                MFT_CATEGORY_AUDIO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&input),
                Some(&output),
                &mut ptr,
                &mut count,
            )?;
            if ptr.is_null() || count == 0 {
                return Err(anyhow!("no AAC encoder installed"));
            }
            let items = std::slice::from_raw_parts_mut(ptr, count as usize);
            let activate = items[0].take();
            for item in items.iter_mut() {
                drop(item.take());
            }
            CoTaskMemFree(Some(ptr as *const _));
            let transform: IMFTransform = activate
                .ok_or_else(|| anyhow!("no AAC encoder"))?
                .ActivateObject()?;

            let in_type = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, (CHANNELS * 2) as u32)?;
            in_type.SetUINT32(
                &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                RATE * (CHANNELS * 2) as u32,
            )?;
            transform
                .SetInputType(0, &in_type, 0)
                .context("AAC input type")?;

            let out_type = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_KBPS * 1000 / 8)?;
            out_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?; // raw AAC frames
            transform
                .SetOutputType(0, &out_type, 0)
                .context("AAC output type")?;

            let info = transform.GetOutputStreamInfo(0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(AacEncoder {
                transform,
                output_size: info.cbSize.max(8192),
            })
        }
    }

    fn encode(&mut self, block: &Block, out: &mut Vec<Sample>) -> Result<()> {
        unsafe {
            let bytes = block.pcm.len() * 2;
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(block.pcm.as_ptr() as *const u8, ptr, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(block.pts)?;
            sample.SetSampleDuration(BLOCK_FRAMES as i64 * 10_000_000 / RATE as i64)?;
            self.transform.ProcessInput(0, &sample, 0)?;

            loop {
                let out_sample = MFCreateSample()?;
                out_sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size)?)?;
                let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(Some(out_sample)),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
                let sample = ManuallyDrop::take(&mut buffers[0].pSample);
                drop(ManuallyDrop::take(&mut buffers[0].pEvents));
                match result {
                    Ok(()) => {}
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e).context("AAC encode"),
                }
                let Some(sample) = sample else { return Ok(()) };
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut p = std::ptr::null_mut();
                let mut len = 0u32;
                buffer.Lock(&mut p, None, Some(&mut len))?;
                let data = std::slice::from_raw_parts(p, len as usize).to_vec();
                buffer.Unlock()?;
                if data.is_empty() {
                    continue;
                }
                let pts = sample.GetSampleTime().unwrap_or(block.pts);
                out.push(Sample {
                    track: Track::Audio,
                    pts,
                    duration: AAC_FRAME_TICKS,
                    keyframe: true,
                    data,
                });
            }
        }
    }
}

pub fn run(mic: Arc<MicSettings>, stop: Arc<AtomicBool>, tx: Sender<RecMsg>, status: Arc<Status>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    if let Err(e) = run_inner(&mic, &stop, &tx, &status) {
        log::error(&format!("audio: {e:#}"));
        status.set_audio_error(Some(format!("{e:#}")));
    }
    unsafe { CoUninitialize() };
}

fn run_inner(
    mic: &MicSettings,
    stop: &AtomicBool,
    tx: &Sender<RecMsg>,
    status: &Status,
) -> Result<()> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut aac = AacEncoder::new().context("starting AAC encoder")?;
    let mut mixer = Mixer::new(now_ticks());
    let mut system: Option<Stream> = None;
    let mut mic_stream: Option<Stream> = None;
    let mut mic_gen = u64::MAX;
    let mut last_system_try = Instant::now() - RETRY;
    let mut last_mic_try = Instant::now() - RETRY;
    let mut last_default_check = Instant::now();
    let mut encoded = Vec::new();

    while !stop.load(Ordering::Relaxed) {
        // System audio: follow the default output device.
        if system.is_none() && last_system_try.elapsed() >= RETRY {
            last_system_try = Instant::now();
            match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                .map_err(anyhow::Error::from)
                .and_then(|d| open_stream(&d, true))
            {
                Ok(s) => {
                    log::info("audio: system sound capture started");
                    mixer.reset_system();
                    status.set_audio_error(None);
                    system = Some(s);
                }
                Err(e) => status.set_audio_error(Some(format!("system sound: {e:#}"))),
            }
        }
        if last_default_check.elapsed() >= RETRY {
            last_default_check = Instant::now();
            if let (Some(s), Ok(d)) = (&system, unsafe {
                enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
            }) && device_id(&d) != s.id
            {
                log::info("audio: default output changed, following it");
                system = None;
                last_system_try = Instant::now() - RETRY;
            }
        }

        // Microphone: reopen when settings change, retry while unplugged.
        let generation = mic.generation.load(Ordering::Relaxed);
        if generation != mic_gen {
            mic_gen = generation;
            mic_stream = None;
            mixer.reset_mic();
            last_mic_try = Instant::now() - RETRY;
        }
        if mic.enabled.load(Ordering::Relaxed)
            && mic_stream.is_none()
            && last_mic_try.elapsed() >= RETRY
        {
            last_mic_try = Instant::now();
            let wanted = mic.device.lock().unwrap().clone();
            let device = unsafe {
                match &wanted {
                    Some(id) => {
                        let w = wide(id);
                        enumerator.GetDevice(PCWSTR(w.as_ptr()))
                    }
                    None => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole),
                }
            };
            match device
                .map_err(anyhow::Error::from)
                .and_then(|d| open_stream(&d, false))
            {
                Ok(s) => {
                    log::info("audio: microphone capture started");
                    mixer.reset_mic();
                    mic_stream = Some(s);
                }
                Err(e) => log::warn(&format!("audio: microphone unavailable: {e:#}")),
            }
        }
        mixer.set_mic_volume(mic.volume.load(Ordering::Relaxed));

        if let Some(s) = &system
            && let Err(e) = drain(s, |data, n| match data {
                Some(d) => mixer.push_system(d),
                None => mixer.push_system_silence(n),
            })
        {
            log::warn(&format!("audio: system sound device lost: {e:#}"));
            system = None;
        }
        if let Some(s) = &mic_stream
            && let Err(e) = drain(s, |data, n| match data {
                Some(d) => mixer.push_mic(d),
                None => mixer.push_mic_silence(n),
            })
        {
            log::warn(&format!("audio: microphone lost: {e:#}"));
            mic_stream = None;
        }

        for block in mixer.pull(now_ticks()) {
            aac.encode(&block, &mut encoded)?;
        }
        for sample in encoded.drain(..) {
            if tx.send(RecMsg::Sample(sample)).is_err() {
                return Ok(());
            }
        }
        std::thread::sleep(POLL);
    }
    if mixer.dropped_frames() > 0 {
        log::info(&format!(
            "audio: trimmed {} frames from devices running fast",
            mixer.dropped_frames()
        ));
    }
    for s in [system, mic_stream].into_iter().flatten() {
        unsafe {
            let _ = s.client.Stop();
        }
    }
    Ok(())
}

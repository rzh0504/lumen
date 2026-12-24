use std::path::Path;

use anyhow::{Result, bail};

use super::decode::RasterImage;

pub struct WebmChunk {
    pub frames: Vec<(RasterImage, u32)>,
    pub reached_end: bool,
}

/// WebM is decoded through Windows Media Foundation (requires the Web Media Extensions).
pub fn decode_frames(path: &Path, max_frames: usize) -> Result<Vec<(RasterImage, u32)>> {
    decode_chunk(path, max_frames).map(|chunk| chunk.frames)
}

/// Decodes up to `max_frames`; `reached_end` tells whether more frames exist.
pub fn decode_chunk(path: &Path, max_frames: usize) -> Result<WebmChunk> {
    decode_chunk_with_head(path, 0, max_frames, |_| {})
}

/// Decodes up to `max_frames`, reporting the leading `head_frames` (or whatever
/// was decoded before EOF) exactly once before continuing with the rest.
pub fn decode_chunk_with_head(
    path: &Path,
    head_frames: usize,
    max_frames: usize,
    on_head: impl FnOnce(WebmChunk) + Send,
) -> Result<WebmChunk> {
    #[cfg(windows)]
    {
        imp::decode_chunk(path, head_frames, max_frames, on_head)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, head_frames, max_frames, on_head);
        bail!("WebM 解码仅支持 Windows")
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::Path;

    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFMediaType, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
        MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION,
        MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Video,
        MFSTARTUP_LITE, MFStartup, MFVideoFormat_RGB32,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::{HSTRING, PCWSTR};

    const MAX_WEBM_FRAMES: usize = 1200;
    const MAX_WEBM_BYTES: usize = 256 * 1024 * 1024;

    pub fn decode_chunk(
        path: &Path,
        head_frames: usize,
        max_frames: usize,
        on_head: impl FnOnce(WebmChunk) + Send,
    ) -> Result<WebmChunk> {
        ensure_media_foundation()?;
        let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let result = decode_inner(path, head_frames, max_frames, on_head);
        if com_initialized {
            unsafe { CoUninitialize() };
        }
        result
    }

    fn ensure_media_foundation() -> Result<()> {
        use std::sync::OnceLock;

        static START: OnceLock<std::result::Result<(), String>> = OnceLock::new();
        let outcome = START.get_or_init(|| unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(|err| err.to_string())
        });
        match outcome {
            Ok(()) => Ok(()),
            Err(err) => Err(anyhow::anyhow!("Media Foundation 初始化失败：{err}")),
        }
    }

    fn decode_inner(
        path: &Path,
        head_frames: usize,
        max_frames: usize,
        on_head: impl FnOnce(WebmChunk) + Send,
    ) -> Result<WebmChunk> {
        let max_frames = max_frames.clamp(1, MAX_WEBM_FRAMES);
        let head_frames = head_frames.min(max_frames);
        let mut on_head = (head_frames > 0).then_some(on_head);
        unsafe {
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes =
                attributes.ok_or_else(|| anyhow::anyhow!("无法创建 Media Foundation 属性"))?;
            let _ = attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);

            let url = HSTRING::from(path.to_string_lossy().into_owned());
            let reader: IMFSourceReader =
                MFCreateSourceReaderFromURL(PCWSTR::from_raw(url.as_ptr()), &attributes).map_err(
                    |err| anyhow::anyhow!("无法打开 WebM（可能缺少 Web 媒体扩展）：{err}"),
                )?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, false);

            let media_type: IMFMediaType = MFCreateMediaType()?;
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader
                .SetCurrentMediaType(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    None,
                    &media_type,
                )
                .map_err(|err| anyhow::anyhow!("WebM 解码初始化失败：{err}"))?;

            let output_type =
                reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
            let frame_size = output_type.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = (frame_size >> 32) as u32;
            let height = (frame_size & 0xFFFF_FFFF) as u32;
            if width == 0 || height == 0 {
                bail!("WebM 视频尺寸无效");
            }
            let frame_bytes = (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| anyhow::anyhow!("WebM 单帧尺寸溢出（{width}×{height}）"))?;
            if frame_bytes > MAX_WEBM_BYTES {
                bail!("WebM 单帧过大（{width}×{height}）");
            }
            let delay_ms = output_type
                .GetUINT64(&MF_MT_FRAME_RATE)
                .ok()
                .and_then(|rate| {
                    let numer = (rate >> 32) as u32;
                    let denom = rate as u32;
                    (numer > 0 && denom > 0)
                        .then(|| ((1000u64 * denom as u64) / numer as u64).clamp(20, 1000) as u32)
                })
                .unwrap_or(33);
            let row_bytes = (width as usize)
                .checked_mul(4)
                .ok_or_else(|| anyhow::anyhow!("WebM 行宽溢出"))?;
            let stride = output_type
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|value| value as i32)
                .unwrap_or_else(|_| i32::try_from(row_bytes).unwrap_or(i32::MAX));
            let row_pitch = stride.unsigned_abs() as usize;
            if row_pitch < row_bytes {
                bail!("WebM 输出步长无效");
            }
            let required_len = row_pitch
                .checked_mul(height as usize - 1)
                .and_then(|bytes| bytes.checked_add(row_bytes))
                .ok_or_else(|| anyhow::anyhow!("WebM 输出缓冲区大小溢出"))?;

            let mut frames: Vec<(RasterImage, u32)> = Vec::new();
            let mut total_bytes = 0usize;
            let mut reached_end = false;
            let mut last_timestamp: Option<i64> = None;
            let mut last_delay_explicit = false;
            while frames.len() < max_frames {
                let mut actual_stream = 0u32;
                let mut flags = 0u32;
                let mut timestamp = 0i64;
                let mut sample = None;
                reader
                    .ReadSample(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        0,
                        Some(&mut actual_stream),
                        Some(&mut flags),
                        Some(&mut timestamp),
                        Some(&mut sample),
                    )
                    .map_err(|err| anyhow::anyhow!("读取 WebM 帧失败：{err}"))?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    reached_end = true;
                    break;
                }
                let Some(sample) = sample else {
                    continue;
                };
                let mut frame_delay = delay_ms;
                let explicit_duration = sample
                    .GetSampleDuration()
                    .ok()
                    .filter(|duration| *duration > 0);
                if let Some(duration) = explicit_duration {
                    frame_delay = ((duration as u64 + 5_000) / 10_000).clamp(20, 1000) as u32;
                } else if let Some(previous) = last_timestamp
                    && timestamp > previous
                {
                    // The timestamp gap is the previous frame's duration, not this one's.
                    let inferred =
                        (((timestamp - previous) as u64) / 10_000).clamp(20, 1000) as u32;
                    if !last_delay_explicit && let Some((_, previous_delay)) = frames.last_mut() {
                        *previous_delay = inferred;
                    }
                }
                if timestamp >= 0 {
                    last_timestamp = Some(timestamp);
                }
                last_delay_explicit = explicit_duration.is_some();
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut current_len = 0u32;
                buffer.Lock(&mut data_ptr, None, Some(&mut current_len))?;
                let frame = (|| -> Result<RasterImage> {
                    if data_ptr.is_null() || (current_len as usize) < required_len {
                        bail!("WebM 帧缓冲区过小");
                    }
                    let data = std::slice::from_raw_parts(data_ptr, required_len);
                    // Positive stride is top-down; negative stride is bottom-up.
                    let bottom_up = stride < 0;
                    let mut bgra = vec![0u8; frame_bytes];
                    for y in 0..height as usize {
                        let src_row = if bottom_up {
                            height as usize - 1 - y
                        } else {
                            y
                        };
                        let src = src_row * row_pitch;
                        let dst = y * row_bytes;
                        bgra[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
                        for pixel in bgra[dst..dst + row_bytes].as_chunks_mut::<4>().0 {
                            pixel[3] = 255;
                        }
                    }
                    Ok(RasterImage {
                        width,
                        height,
                        bgra,
                        downsampled_from: None,
                    })
                })();
                let _ = buffer.Unlock();
                let image = frame?;
                if !frames.is_empty() && total_bytes + frame_bytes > MAX_WEBM_BYTES {
                    reached_end = true;
                    break;
                }
                total_bytes += frame_bytes;
                frames.push((image, frame_delay));
                if frames.len() == head_frames
                    && let Some(callback) = on_head.take()
                {
                    callback(WebmChunk {
                        frames: frames.clone(),
                        reached_end: false,
                    });
                }
            }
            if let Some(callback) = on_head.take() {
                callback(WebmChunk {
                    frames: frames.clone(),
                    reached_end: true,
                });
            }
            Ok(WebmChunk {
                frames,
                reached_end,
            })
        }
    }
}

//! macOS camera capture: AVFoundation delivers NV12 frames that VideoToolbox encodes to the
//! same H.264 Annex B stream the Windows Media Foundation path produces (no B-frames, one
//! keyframe per second, SPS/PPS in front of every keyframe).

use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
    AllocAnyThread, DefinedClass,
};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceFormat,
    AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    kCMTimeInvalid, kCMVideoCodecType_H264, CMSampleBuffer, CMTime,
    CMVideoFormatDescriptionGetDimensions, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
};
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use objc2_video_toolbox::{
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTProfileLevel_H264_Baseline_AutoLevel,
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
};

use super::{promised_capabilities, CameraCaptureProfile, CameraCaptureRequest};
use crate::{
    error::{AppError, AppResult},
    protocol::{CameraCapabilities, CameraEntry},
};

/// VideoToolbox's H.264 encoder limits.
const MAX_ENCODED_WIDTH: u32 = 4096;
const MAX_ENCODED_HEIGHT: u32 = 2304;
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(120);
const FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(10);
const COMMON_FRAME_RATES: [u32; 5] = [15, 24, 25, 30, 60];

pub(super) fn list_devices() -> AppResult<Vec<CameraEntry>> {
    Ok(video_devices()
        .into_iter()
        .map(|device| CameraEntry {
            camera_id: unsafe { device.uniqueID() }.to_string(),
            label: unsafe { device.localizedName() }.to_string(),
            position: None,
            capabilities: None,
        })
        .collect())
}

pub(super) fn list_devices_v2(
    cached: &HashMap<String, CameraCapabilities>,
) -> AppResult<Vec<CameraEntry>> {
    let mut cameras = Vec::new();
    for device in video_devices() {
        let camera_id = unsafe { device.uniqueID() }.to_string();
        let label = unsafe { device.localizedName() }.to_string();
        let capabilities = match cached.get(&camera_id) {
            Some(capabilities) => Some(capabilities.clone()),
            None => promised_capabilities(device_modes(&device)),
        };
        if capabilities.is_none() {
            tracing::warn!(%camera_id, camera_label = %label, "camera omitted because it has no encodable mode");
            continue;
        }
        cameras.push(CameraEntry {
            camera_id,
            label,
            position: None,
            capabilities,
        });
    }
    Ok(cameras)
}

pub(super) fn negotiate(
    camera_id: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> AppResult<CameraCaptureProfile> {
    let device = find_device(camera_id)?;
    let requested = CameraCaptureProfile { width, height, fps };
    device_modes(&device)
        .into_iter()
        .min_by_key(|mode| camera_mode_score(mode, requested))
        .ok_or_else(|| AppError::message("camera has no encodable capture mode"))
}

pub(super) fn negotiate_exact(
    camera_id: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> AppResult<CameraCaptureProfile> {
    let device = find_device(camera_id)?;
    let profile = CameraCaptureProfile { width, height, fps };
    if device_modes(&device).contains(&profile) {
        Ok(profile)
    } else {
        Err(AppError::message("requested camera mode was not promised"))
    }
}

pub(super) fn capture(
    request: CameraCaptureRequest,
    cancelled: Arc<AtomicBool>,
    mut emit_frame: impl FnMut(bool, Vec<u8>),
) -> AppResult<()> {
    ensure_camera_access(&cancelled)?;
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    let device = find_device(&request.camera_id)?;
    let profile = CameraCaptureProfile {
        width: request.width,
        height: request.height,
        fps: request.fps,
    };
    let (format, frame_duration) = find_format(&device, profile)
        .ok_or_else(|| AppError::message("requested camera mode was not promised"))?;

    let (event_tx, event_rx) = mpsc::channel();
    let encoder = Arc::new(H264Encoder::new(profile, event_tx)?);
    let capture =
        CaptureSession::start(&device, &format, frame_duration, profile, encoder.clone())?;

    let mut last_frame_at = Instant::now();
    let result = loop {
        if cancelled.load(Ordering::Acquire) {
            break Ok(());
        }
        match event_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(EncoderEvent::Frame { keyframe, payload }) => {
                last_frame_at = Instant::now();
                emit_frame(keyframe, payload);
            }
            Ok(EncoderEvent::Failed(message)) => break Err(AppError::message(message)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_frame_at.elapsed() > FRAME_STALL_TIMEOUT {
                    break Err(AppError::message("camera stopped delivering frames"));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(AppError::message("H.264 encoder stopped unexpectedly"));
            }
        }
    };
    capture.stop();
    encoder.finish();
    result
}

fn video_devices() -> Vec<Retained<AVCaptureDevice>> {
    let Some(media_type) = (unsafe { AVMediaTypeVideo }) else {
        return Vec::new();
    };
    // The discovery-session device types differ between macOS 13 and 14; this API covers both.
    #[allow(deprecated)]
    let devices = unsafe { AVCaptureDevice::devicesWithMediaType(media_type) };
    devices.iter().collect()
}

fn find_device(camera_id: &str) -> AppResult<Retained<AVCaptureDevice>> {
    unsafe { AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(camera_id)) }
        .ok_or_else(|| AppError::message("camera device was not found"))
}

fn format_dimensions(format: &AVCaptureDeviceFormat) -> Option<(u32, u32)> {
    let description = unsafe { format.formatDescription() };
    let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
    let width = u32::try_from(dimensions.width).ok()?;
    let height = u32::try_from(dimensions.height).ok()?;
    let encodable = width > 0
        && height > 0
        && width % 2 == 0
        && height % 2 == 0
        && width <= MAX_ENCODED_WIDTH
        && height <= MAX_ENCODED_HEIGHT;
    encodable.then_some((width, height))
}

fn format_frame_rate_ranges(format: &AVCaptureDeviceFormat) -> Vec<(f64, f64)> {
    unsafe { format.videoSupportedFrameRateRanges() }
        .iter()
        .map(|range| unsafe { (range.minFrameRate(), range.maxFrameRate()) })
        .collect()
}

fn device_modes(device: &AVCaptureDevice) -> Vec<CameraCaptureProfile> {
    let mut modes = HashSet::new();
    for format in unsafe { device.formats() }.iter() {
        let Some((width, height)) = format_dimensions(&format) else {
            continue;
        };
        for (min, max) in format_frame_rate_ranges(&format) {
            for fps in frame_rates_in_range(min, max) {
                modes.insert(CameraCaptureProfile { width, height, fps });
            }
        }
    }
    let mut modes = modes.into_iter().collect::<Vec<_>>();
    modes.sort_by_key(|mode| (mode.width, mode.height, mode.fps));
    modes
}

fn frame_rates_in_range(min: f64, max: f64) -> Vec<u32> {
    if !min.is_finite() || !max.is_finite() || max < 1.0 {
        return Vec::new();
    }
    let mut rates = COMMON_FRAME_RATES
        .into_iter()
        .filter(|fps| fps_in_range(*fps, min, max))
        .collect::<Vec<_>>();
    for edge in [min.round(), max.round()] {
        if (1.0..=240.0).contains(&edge) && fps_in_range(edge as u32, min, max) {
            rates.push(edge as u32);
        }
    }
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// Cameras report NTSC-style rates such as 29.97; those are advertised as the nearest integer.
const FPS_TOLERANCE: f64 = 0.1;

fn fps_in_range(fps: u32, min: f64, max: f64) -> bool {
    let fps = f64::from(fps);
    fps >= min - FPS_TOLERANCE && fps <= max + FPS_TOLERANCE
}

/// Returns the format and the frame duration to lock. The duration comes from the range itself
/// at its edges, because AVFoundation raises an exception for a duration outside every range.
fn find_format(
    device: &AVCaptureDevice,
    profile: CameraCaptureProfile,
) -> Option<(Retained<AVCaptureDeviceFormat>, CMTime)> {
    unsafe { device.formats() }.iter().find_map(|format| {
        if format_dimensions(&format) != Some((profile.width, profile.height)) {
            return None;
        }
        let duration = unsafe { format.videoSupportedFrameRateRanges() }
            .iter()
            .find_map(|range| unsafe {
                let (min, max) = (range.minFrameRate(), range.maxFrameRate());
                let fps = f64::from(profile.fps);
                if !fps_in_range(profile.fps, min, max) {
                    None
                } else if fps >= max - FPS_TOLERANCE {
                    Some(range.minFrameDuration())
                } else if fps <= min + FPS_TOLERANCE {
                    Some(range.maxFrameDuration())
                } else {
                    Some(CMTime::new(1, profile.fps as i32))
                }
            })?;
        Some((format, duration))
    })
}

fn camera_mode_score(
    mode: &CameraCaptureProfile,
    requested: CameraCaptureProfile,
) -> (u8, u64, u64, u32) {
    let meets_request = mode.width >= requested.width
        && mode.height >= requested.height
        && mode.fps >= requested.fps;
    let aspect_delta = (u64::from(mode.width) * u64::from(requested.height))
        .abs_diff(u64::from(mode.height) * u64::from(requested.width));
    let area_delta = (u64::from(mode.width) * u64::from(mode.height))
        .abs_diff(u64::from(requested.width) * u64::from(requested.height));
    (
        u8::from(!meets_request),
        aspect_delta,
        area_delta,
        mode.fps.abs_diff(requested.fps),
    )
}

/// Asks for camera access the first time. The system prompt shows `NSCameraUsageDescription`.
fn ensure_camera_access(cancelled: &AtomicBool) -> AppResult<()> {
    let media_type = unsafe { AVMediaTypeVideo }
        .ok_or_else(|| AppError::message("AVFoundation video media type is unavailable"))?;
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
    if status == AVAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status != AVAuthorizationStatus::NotDetermined {
        return Err(AppError::message(
            "camera access is denied in System Settings",
        ));
    }
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let handler = RcBlock::new(move |granted: Bool| {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(granted.as_bool());
        }
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &handler) };
    let deadline = Instant::now() + PERMISSION_TIMEOUT;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(true) => return Ok(()),
            Ok(false) => return Err(AppError::message("camera access was denied")),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(_) => return Err(AppError::message("camera access request timed out")),
        }
    }
}

enum EncoderEvent {
    Frame { keyframe: bool, payload: Vec<u8> },
    Failed(String),
}

struct EncoderOutput {
    events: Mutex<mpsc::Sender<EncoderEvent>>,
}

impl EncoderOutput {
    fn send(&self, event: EncoderEvent) {
        if let Ok(events) = self.events.lock() {
            let _ = events.send(event);
        }
    }
}

struct H264Encoder {
    session: CFRetained<VTCompressionSession>,
    /// Owns the callback context; VideoToolbox holds a raw pointer to it until `invalidate`.
    output: *mut EncoderOutput,
    finished: AtomicBool,
}

// VTCompressionSession is thread-safe for encoding; the output context is only read through
// `&EncoderOutput`, whose sender is behind a mutex.
unsafe impl Send for H264Encoder {}
unsafe impl Sync for H264Encoder {}

impl H264Encoder {
    fn new(profile: CameraCaptureProfile, events: mpsc::Sender<EncoderEvent>) -> AppResult<Self> {
        let width = i32::try_from(profile.width)
            .map_err(|_| AppError::message("camera width is too large"))?;
        let height = i32::try_from(profile.height)
            .map_err(|_| AppError::message("camera height is too large"))?;
        let output = Box::into_raw(Box::new(EncoderOutput {
            events: Mutex::new(events),
        }));
        let mut session: *mut VTCompressionSession = ptr::null_mut();
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width,
                height,
                kCMVideoCodecType_H264,
                None,
                None,
                None,
                Some(compression_output),
                output.cast(),
                NonNull::from(&mut session),
            )
        };
        let Some(session) = NonNull::new(session).filter(|_| status == 0) else {
            drop(unsafe { Box::from_raw(output) });
            return Err(AppError::message(format!(
                "failed to create the H.264 encoder ({status})"
            )));
        };
        let encoder = Self {
            session: unsafe { CFRetained::from_raw(session) },
            output,
            finished: AtomicBool::new(false),
        };
        encoder.configure(profile)?;
        Ok(encoder)
    }

    fn configure(&self, profile: CameraCaptureProfile) -> AppResult<()> {
        let pixels_per_second = u64::from(profile.width)
            .saturating_mul(u64::from(profile.height))
            .saturating_mul(u64::from(profile.fps));
        let bitrate = (pixels_per_second / 7).clamp(400_000, 4_000_000) as i32;
        let fps = profile.fps as i32;
        unsafe {
            self.set(kVTCompressionPropertyKey_RealTime, CFBoolean::new(true))?;
            self.set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                CFBoolean::new(false),
            )?;
            self.set(
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_Baseline_AutoLevel,
            )?;
            self.set(
                kVTCompressionPropertyKey_AverageBitRate,
                &CFNumber::new_i32(bitrate),
            )?;
            self.set(
                kVTCompressionPropertyKey_ExpectedFrameRate,
                &CFNumber::new_i32(fps),
            )?;
            self.set(
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                &CFNumber::new_i32(fps),
            )?;
            self.set(
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
                &CFNumber::new_f64(1.0),
            )?;
            let status = self.session.prepare_to_encode_frames();
            if status != 0 {
                return Err(AppError::message(format!(
                    "failed to prepare the H.264 encoder ({status})"
                )));
            }
        }
        Ok(())
    }

    unsafe fn set(&self, key: &CFString, value: &CFType) -> AppResult<()> {
        let status = unsafe { VTSessionSetProperty(&self.session, key, Some(value)) };
        if status == 0 {
            Ok(())
        } else {
            Err(AppError::message(format!(
                "failed to configure the H.264 encoder ({status})"
            )))
        }
    }

    fn encode(&self, sample_buffer: &CMSampleBuffer) {
        if self.finished.load(Ordering::Acquire) {
            return;
        }
        let Some(image_buffer) = (unsafe { sample_buffer.image_buffer() }) else {
            return;
        };
        let timestamp = unsafe { sample_buffer.presentation_time_stamp() };
        let status = unsafe {
            self.session.encode_frame(
                &image_buffer,
                timestamp,
                kCMTimeInvalid,
                None,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            self.output().send(EncoderEvent::Failed(format!(
                "H.264 encoding failed ({status})"
            )));
        }
    }

    fn output(&self) -> &EncoderOutput {
        unsafe { &*self.output }
    }

    fn finish(&self) {
        if self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let _ = self.session.complete_frames(kCMTimeInvalid);
            self.session.invalidate();
        }
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        self.finish();
        drop(unsafe { Box::from_raw(self.output) });
    }
}

unsafe extern "C-unwind" fn compression_output(
    output: *mut c_void,
    _source_frame: *mut c_void,
    status: i32,
    _flags: VTEncodeInfoFlags,
    sample_buffer: *mut CMSampleBuffer,
) {
    let output = unsafe { &*(output as *const EncoderOutput) };
    if status != 0 {
        output.send(EncoderEvent::Failed(format!(
            "H.264 encoding failed ({status})"
        )));
        return;
    }
    let Some(sample_buffer) = (unsafe { sample_buffer.as_ref() }) else {
        return;
    };
    if let Some((keyframe, payload)) = unsafe { encoded_sample(sample_buffer) } {
        output.send(EncoderEvent::Frame { keyframe, payload });
    }
}

unsafe fn encoded_sample(sample_buffer: &CMSampleBuffer) -> Option<(bool, Vec<u8>)> {
    let block = unsafe { sample_buffer.data_buffer() }?;
    let length = unsafe { block.data_length() };
    if length == 0 {
        return None;
    }
    let mut avcc = vec![0_u8; length];
    let status =
        unsafe { block.copy_data_bytes(0, length, NonNull::new(avcc.as_mut_ptr().cast())?) };
    if status != 0 {
        return None;
    }
    let mut annex_b = avcc_to_annex_b(&avcc)?;
    let keyframe = contains_idr(&annex_b);
    if keyframe {
        let description = unsafe { sample_buffer.format_description() }?;
        let mut parameter_sets = unsafe { h264_parameter_sets(&description) };
        if parameter_sets.is_empty() {
            return None;
        }
        parameter_sets.append(&mut annex_b);
        annex_b = parameter_sets;
    }
    Some((keyframe, annex_b))
}

unsafe fn h264_parameter_sets(description: &objc2_core_media::CMFormatDescription) -> Vec<u8> {
    let mut count = 0_usize;
    let status = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            description,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut count,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    let mut annex_b = Vec::new();
    for index in 0..count {
        let mut pointer: *const u8 = ptr::null();
        let mut size = 0_usize;
        let status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                description,
                index,
                &mut pointer,
                &mut size,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 || pointer.is_null() || size == 0 {
            return Vec::new();
        }
        annex_b.extend_from_slice(&[0, 0, 0, 1]);
        annex_b.extend_from_slice(unsafe { std::slice::from_raw_parts(pointer, size) });
    }
    annex_b
}

/// VideoToolbox emits AVCC samples with 4-byte big-endian NAL unit lengths.
fn avcc_to_annex_b(avcc: &[u8]) -> Option<Vec<u8>> {
    let mut annex_b = Vec::with_capacity(avcc.len() + 16);
    let mut offset = 0;
    while offset < avcc.len() {
        let header = avcc.get(offset..offset + 4)?;
        let length = u32::from_be_bytes(header.try_into().ok()?) as usize;
        offset += 4;
        let unit = avcc.get(offset..offset.checked_add(length)?)?;
        annex_b.extend_from_slice(&[0, 0, 0, 1]);
        annex_b.extend_from_slice(unit);
        offset += length;
    }
    (!annex_b.is_empty()).then_some(annex_b)
}

fn contains_idr(annex_b: &[u8]) -> bool {
    annex_b
        .windows(5)
        .any(|window| window[..4] == [0, 0, 0, 1] && window[4] & 0x1f == 5)
}

struct SampleDelegateIvars {
    encoder: Arc<H264Encoder>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CoLinkCameraSampleDelegate"]
    #[ivars = SampleDelegateIvars]
    struct SampleDelegate;

    unsafe impl NSObjectProtocol for SampleDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for SampleDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn capture_output(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            self.ivars().encoder.encode(sample_buffer);
        }
    }
);

impl SampleDelegate {
    fn new(encoder: Arc<H264Encoder>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(SampleDelegateIvars { encoder });
        unsafe { msg_send![super(this), init] }
    }
}

struct CaptureSession {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    _delegate: Retained<SampleDelegate>,
    _queue: dispatch2::DispatchRetained<DispatchQueue>,
}

impl CaptureSession {
    fn start(
        device: &AVCaptureDevice,
        format: &AVCaptureDeviceFormat,
        frame_duration: CMTime,
        profile: CameraCaptureProfile,
        encoder: Arc<H264Encoder>,
    ) -> AppResult<Self> {
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(device) }.map_err(
            |error| {
                AppError::message(format!(
                    "failed to open the camera: {}",
                    error.localizedDescription()
                ))
            },
        )?;
        let session = unsafe { AVCaptureSession::new() };
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        let delegate = SampleDelegate::new(encoder);
        let queue = DispatchQueue::new("dev.colink.desktop.camera", None);
        unsafe {
            output.setAlwaysDiscardsLateVideoFrames(true);
            output.setVideoSettings(Some(&video_settings(profile)));
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            );

            session.beginConfiguration();
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                return Err(AppError::message(
                    "camera input cannot be added to the capture session",
                ));
            }
            session.addInput(&input);
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                return Err(AppError::message(
                    "camera output cannot be added to the capture session",
                ));
            }
            session.addOutput(&output);

            // The format must be locked in while the session starts, or the session preset wins.
            device.lockForConfiguration().map_err(|error| {
                session.commitConfiguration();
                AppError::message(format!(
                    "failed to configure the camera: {}",
                    error.localizedDescription()
                ))
            })?;
            device.setActiveFormat(format);
            device.setActiveVideoMinFrameDuration(frame_duration);
            device.setActiveVideoMaxFrameDuration(frame_duration);
            session.commitConfiguration();
            session.startRunning();
            device.unlockForConfiguration();
            if !session.isRunning() {
                return Err(AppError::message("camera capture session did not start"));
            }
        }
        Ok(Self {
            session,
            output,
            _delegate: delegate,
            _queue: queue,
        })
    }

    fn stop(&self) {
        unsafe {
            self.session.stopRunning();
            self.output.setSampleBufferDelegate_queue(None, None);
        }
    }
}

fn video_settings(
    profile: CameraCaptureProfile,
) -> Retained<NSDictionary<NSString, objc2::runtime::AnyObject>> {
    let key = |value: &CFString| NSString::from_str(&value.to_string());
    let keys = unsafe {
        [
            key(kCVPixelBufferPixelFormatTypeKey),
            key(kCVPixelBufferWidthKey),
            key(kCVPixelBufferHeightKey),
        ]
    };
    let values = [
        NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
        NSNumber::new_u32(profile.width),
        NSNumber::new_u32(profile.height),
    ];
    let keys = keys.iter().map(|key| &**key).collect::<Vec<_>>();
    let values = values
        .iter()
        .map(|value| -> &objc2::runtime::AnyObject { value })
        .collect::<Vec<_>>();
    NSDictionary::from_slices(&keys, &values)
}

#[cfg(test)]
mod tests {
    use super::{avcc_to_annex_b, contains_idr, frame_rates_in_range};

    #[test]
    fn converts_avcc_samples_to_annex_b() {
        let avcc = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x06];
        let annex_b = avcc_to_annex_b(&avcc).unwrap();
        assert_eq!(annex_b, [0, 0, 0, 1, 0x65, 0xaa, 0, 0, 0, 1, 0x06]);
        assert!(contains_idr(&annex_b));
        assert!(!contains_idr(
            &avcc_to_annex_b(&[0, 0, 0, 1, 0x41]).unwrap()
        ));
        assert_eq!(avcc_to_annex_b(&[0, 0, 0, 5, 0x65]), None);
    }

    #[test]
    fn lists_common_and_edge_frame_rates_inside_a_range() {
        assert_eq!(frame_rates_in_range(1.0, 30.0), vec![1, 15, 24, 25, 30]);
        assert_eq!(frame_rates_in_range(29.97, 29.97), vec![30]);
        assert_eq!(
            frame_rates_in_range(1.875, 30.000030),
            vec![2, 15, 24, 25, 30]
        );
        assert_eq!(frame_rates_in_range(60.0, 60.0), vec![60]);
        assert!(frame_rates_in_range(0.0, 0.5).is_empty());
    }
}

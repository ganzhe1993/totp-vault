//! Cross-platform camera capture for QR scanning.
//!
//! The rest of the app only knows two things: whether this device can offer a camera
//! ([`available`]) and how to open one ([`open`]). The concrete backend is selected by
//! target, mirroring the `platform` split in `gate.rs`:
//!
//! | target | backend | source |
//! | --- | --- | --- |
//! | Linux | Video4Linux2 | `nokhwa` native |
//! | Windows | MediaFoundation | `nokhwa` native |
//! | macOS | AVFoundation | `nokhwa` native |
//! | iOS | AVFoundation | the objc2 bridge in this file |
//! | Android | none | image entry lives on the add-account page |
//! | other / WASM | none | image entry lives on the add-account page |
//!
//! Every frame is delivered as straight-alpha RGBA8 (rows top-to-bottom) so the caller can
//! hand it straight to `rune::Pixels` for preview and to `totpvault_qrimg::decode_rgba` for
//! detection. The crate-level `#![deny(unsafe_code)]` holds: nokhwa's unsafe internals stay
//! inside that dependency; this module only uses its safe API.
//!
//! A camera is optional. When no device exists, is busy, or is denied, [`open`] returns an
//! error and the scan screen shows the reason; the image entry lives on the add-account page.
//! Nothing here panics on a missing or hostile device.

use std::time::Duration;

/// One captured frame, ready for both preview and decoding.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA8, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Failure to enumerate or open a camera. Kept deliberately coarse: the UI shows one
/// "camera unavailable, use an image" message for all of them; details go to the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// This target has no capture backend compiled in (Android / WASM). Kept for the
    /// cross-platform contract even though the desktop targets never construct it.
    #[allow(dead_code)]
    Unsupported,
    /// No camera device is present.
    NotFound,
    /// The device exists but could not be opened (busy, permission denied, unplugged).
    Busy,
    /// A frame could not be captured or converted to RGBA.
    Frame,
}

impl Error {
    pub fn i18n_key(self) -> &'static str {
        match self {
            Error::Unsupported | Error::NotFound => "scan.no_camera",
            Error::Busy => "scan.camera_busy",
            Error::Frame => "scan.camera_frame",
        }
    }
}

/// A live capture session. `next_frame` blocks until a frame arrives or the timeout elapses.
/// Dropping the session releases the device. The session stays on its dedicated thread, so
/// it does not need to be `Send` (nokhwa's device holds a non-Send backend handle).
pub trait Camera {
    fn next_frame(&mut self, timeout: Duration) -> Result<Frame, Error>;
}

/// Whether this build can offer a camera at all (compiled backend + at least one device).
/// Cheap enough to call when entering a scan screen. A false result must not disable the
/// image/clipboard fallback.
pub fn available() -> bool {
    platform::available()
}

/// Open the first usable camera. Callers must treat an error as "fall back to image".
pub fn open() -> Result<Box<dyn Camera>, Error> {
    platform::open()
}

/// Start a background capture loop. It owns the device until a code is found, the stop flag
/// is set, or capture fails. Frames paint straight into `preview` via `Pixels::set` (which
/// wakes only the windows showing it, off the UI thread); decode is throttled to roughly
/// 8 Hz so a 720p `rxing` pass never saturates the CPU. A successful decode is handed to
/// `Latest`, which wakes the window and is drained in `poll` on the UI thread.
///
/// No state is mutated off-thread except through `Pixels`/`Latest`, so the view stays pure.
pub fn spawn(
    preview: rune::Pixels,
    latest: std::sync::Arc<rune::Latest<Result<String, Error>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    started: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("qr-camera".into())
        .spawn(move || {
            use std::sync::atomic::Ordering;
            use std::time::Instant;

            let mut cam = match open() {
                Ok(c) => c,
                Err(e) => {
                    latest.request((), move |_| Err(e));
                    return;
                }
            };
            let mut last_decode = Instant::now() - Duration::from_secs(1);
            while !stop.load(Ordering::Relaxed) {
                let frame = match cam.next_frame(Duration::from_millis(500)) {
                    Ok(f) => f,
                    Err(e) => {
                        if !stop.load(Ordering::Relaxed) {
                            latest.request((), move |_| Err(e));
                        }
                        return;
                    }
                };
                preview.set(frame.width, frame.height, frame.rgba.clone());
                started.store(true, Ordering::Relaxed);

                if last_decode.elapsed() >= Duration::from_millis(120) {
                    last_decode = Instant::now();
                    if let Ok(text) =
                        totpvault_qrimg::decode_rgba(frame.width, frame.height, &frame.rgba)
                    {
                        latest.request((), move |_| Ok(text));
                        return;
                    }
                }
            }
            // Device drops here, releasing the camera for the next scan.
        });
}

// ---- Platform backends ----------------------------------------------------------------

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod platform {
    use super::*;
    use nokhwa::pixel_format::RgbAFormat;
    use nokhwa::utils::{
        ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
        Resolution,
    };
    use nokhwa::Camera as NokhwaDevice;

    /// 720p is plenty for a QR symbol and keeps per-frame RGBA (~3.7 MB) and decode time low.
    /// `Closest` lets the device pick its nearest supported format instead of failing on an
    /// exact match.
    fn requested() -> RequestedFormat<'static> {
        RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Closest(CameraFormat::new(
            Resolution::new(1280, 720),
            FrameFormat::MJPEG,
            30,
        )))
    }

    /// Every enumerated device index. Enumeration order is not a usability signal: on Linux
    /// a virtual/unplugged node can be listed first and fail to negotiate any format, while
    /// a later real device works. Callers must try each index rather than trust the first.
    fn candidate_indices() -> Result<Vec<CameraIndex>, Error> {
        let backend = nokhwa::native_api_backend().unwrap_or(ApiBackend::Auto);
        let devices = nokhwa::query(backend).map_err(|_| Error::Busy)?;
        if devices.is_empty() {
            return Err(Error::NotFound);
        }
        Ok(devices.into_iter().map(|d| d.index().clone()).collect())
    }

    pub fn available() -> bool {
        // Opening here would grab the device twice; just check that enumeration found one.
        // `open()` does the real format negotiation and reports Busy if none can stream.
        candidate_indices().is_ok()
    }

    pub fn open() -> Result<Box<dyn Camera>, Error> {
        let indices = candidate_indices()?;
        let mut last_error = Error::NotFound;
        for index in indices {
            match NokhwaDevice::new(index, requested())
                .and_then(|mut cam| cam.open_stream().map(|_| cam))
            {
                Ok(cam) => return Ok(Box::new(NokhwaCamera { cam })),
                Err(_) => last_error = Error::Busy, // this index is busy/unusable; try the next
            }
        }
        Err(last_error)
    }

    struct NokhwaCamera {
        cam: NokhwaDevice,
    }

    impl Camera for NokhwaCamera {
        fn next_frame(&mut self, _timeout: Duration) -> Result<Frame, Error> {
            // nokhwa's native V4L2/MSMF/AVFoundation `frame()` blocks until the next frame;
            // the scan loop runs on its own thread so that blocking never stalls the UI.
            let buffer = self.cam.frame().map_err(|_| Error::Frame)?;
            let (width, height) = (buffer.resolution().width_x, buffer.resolution().height_y);
            let img = buffer
                .decode_image::<RgbAFormat>()
                .map_err(|_| Error::Frame)?;
            Ok(Frame {
                width,
                height,
                rgba: img.into_raw(),
            })
        }
    }
}

// ---- iOS ------------------------------------------------------------------------------
//
// AVFoundation's capture pipeline is callback-driven, so the blocking Camera contract is
// bridged with a one-slot channel: the video-data delegate copies each sample buffer into the
// shared RGBA representation and the scan thread drains it. Everything here runs on the
// dedicated capture thread created by spawn; the delegate runs on its own serial queue.
// This is an audited unsafe island because objc2 exposes every Objective-C call as unsafe.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod platform {
    use super::*;
    use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
    use std::time::Duration;

    use block2::RcBlock;
    use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
    #[allow(deprecated)]
    use objc2_av_foundation::{
        AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
        AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset1280x720,
        AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
        AVCaptureVideoOrientation, AVMediaType, AVMediaTypeVideo,
    };
    use objc2_core_media::CMSampleBuffer;
    use objc2_core_video::{
        kCVPixelFormatType_32BGRA, CVPixelBuffer, CVPixelBufferGetBaseAddress,
        CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
        CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
        CVPixelBufferUnlockBaseAddress,
    };
    use objc2_foundation::{NSAutoreleasePool, NSDictionary, NSNumber, NSString};

    /// The system permission sheet is user-driven; wait long enough for a slow answer but
    /// never park the capture thread forever.
    const PERMISSION_TIMEOUT: Duration = Duration::from_secs(60);

    fn video_media() -> Result<&'static AVMediaType, Error> {
        // SAFETY: AVMediaTypeVideo is a framework constant that is linked for every iOS build.
        unsafe { AVMediaTypeVideo }.ok_or(Error::Unsupported)
    }

    pub fn available() -> bool {
        let Ok(media) = video_media() else {
            return false;
        };
        // A denied permission still means the device exists: let open() report that as a
        // permission problem (scan.camera_busy) rather than claiming there is no camera.
        // SAFETY: enumerating the default device does not prompt or open a stream.
        unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media).is_some() }
    }

    fn request_access(media: &AVMediaType) -> Result<(), Error> {
        // SAFETY: a media-type constant and a class method; the status is a plain enum.
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) } {
            AVAuthorizationStatus::Authorized => Ok(()),
            AVAuthorizationStatus::NotDetermined => {
                let (sender, receiver) = std::sync::mpsc::channel();
                let reply = RcBlock::new(move |granted: Bool| {
                    // The receiver may be gone after the timeout; that is not an error.
                    let _ = sender.send(granted.as_bool());
                });
                // SAFETY: the block matches `void (^)(BOOL)` and stays alive for the call.
                unsafe {
                    AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &reply);
                }
                match receiver.recv_timeout(PERMISSION_TIMEOUT) {
                    Ok(true) => Ok(()),
                    _ => Err(Error::Busy),
                }
            }
            _ => Err(Error::Busy),
        }
    }

    pub fn open() -> Result<Box<dyn Camera>, Error> {
        // The capture thread has no run loop, so setup needs its own autorelease pool. It is
        // drained when this function returns; every object the session needs is retained.
        // SAFETY: NSAutoreleasePool::new initializes a fresh pool on this thread.
        let _pool = unsafe { NSAutoreleasePool::new() };

        let media = video_media()?;
        request_access(media)?;

        // SAFETY: every call below is the documented AVFoundation setup sequence; each object
        // stays retained by IosCamera for as long as the session runs.
        unsafe {
            let device =
                AVCaptureDevice::defaultDeviceWithMediaType(media).ok_or(Error::NotFound)?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|_| Error::Busy)?;

            let session = AVCaptureSession::new();
            let output = AVCaptureVideoDataOutput::new();
            let (sender, frames) = sync_channel(1);
            let delegate = FrameDelegate::new(sender);
            // Must be a serial queue: AVFoundation delivers delegate callbacks in order on it.
            let queue = DispatchQueue::new("dev.totpvault.qr-camera", DispatchQueueAttr::SERIAL);

            session.beginConfiguration();
            if session.canSetSessionPreset(AVCaptureSessionPreset1280x720) {
                session.setSessionPreset(AVCaptureSessionPreset1280x720);
            }
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                return Err(Error::Busy);
            }
            session.addInput(&input);

            // kCVPixelBufferPixelFormatTypeKey's documented string value. BGRA is the one
            // uncompressed format every iPhone camera delivers, and the copy below expects it.
            let key = NSString::from_str("PixelFormatType");
            let value = NSNumber::numberWithUnsignedInt(kCVPixelFormatType_32BGRA);
            let settings = NSDictionary::<NSString, AnyObject>::from_retained_objects(
                &[&*key],
                &[value.into()],
            );
            output.setVideoSettings(Some(&settings));
            output.setAlwaysDiscardsLateVideoFrames(true);
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                return Err(Error::Busy);
            }
            session.addOutput(&output);

            // The sensor is landscape. Rotate the buffers so the preview and the decoder see
            // an upright frame. `videoOrientation` is deprecated in favour of
            // `videoRotationAngle` (iOS 17), but this app targets iOS 15 and sending the newer
            // selector there would be an unrecognised message.
            if let Some(connection) = output.connectionWithMediaType(media) {
                #[allow(deprecated)]
                if connection.isVideoOrientationSupported() {
                    #[allow(deprecated)]
                    connection.setVideoOrientation(AVCaptureVideoOrientation::Portrait);
                }
            }

            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&queue),
            );
            session.commitConfiguration();
            // Blocks until the pipeline is running; the scan loop is already on its own thread.
            session.startRunning();

            Ok(Box::new(IosCamera {
                session,
                _output: output,
                _delegate: delegate,
                _queue: queue,
                frames,
            }) as Box<dyn Camera>)
        }
    }

    struct IosCamera {
        session: Retained<AVCaptureSession>,
        /// The delegate and queue are weak references on the output, so the camera owns them.
        _output: Retained<AVCaptureVideoDataOutput>,
        _delegate: Retained<FrameDelegate>,
        _queue: DispatchRetained<DispatchQueue>,
        frames: Receiver<Frame>,
    }

    impl Camera for IosCamera {
        fn next_frame(&mut self, timeout: Duration) -> Result<Frame, Error> {
            self.frames.recv_timeout(timeout).map_err(|_| Error::Frame)
        }
    }

    impl Drop for IosCamera {
        fn drop(&mut self) {
            // Called on the capture thread; stopping blocks briefly and releases the device
            // before the next scan can open it.
            // SAFETY: the session was started by open and is retained by this struct.
            unsafe { self.session.stopRunning() };
        }
    }

    struct FrameDelegateIvars {
        frames: SyncSender<Frame>,
    }

    define_class!(
        /// Receives sample buffers on the capture queue and forwards them as RGBA frames.
        #[unsafe(super(NSObject))]
        #[ivars = FrameDelegateIvars]
        struct FrameDelegate;

        unsafe impl NSObjectProtocol for FrameDelegate {}

        unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for FrameDelegate {
            #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
            fn capture_output(
                &self,
                _output: &AVCaptureOutput,
                sample_buffer: &CMSampleBuffer,
                _connection: &AVCaptureConnection,
            ) {
                if let Some(frame) = copy_frame(sample_buffer) {
                    // One slot: if the scan loop is still decoding, drop this frame instead of
                    // letting a queue grow while the camera keeps producing them.
                    let _ = self.ivars().frames.try_send(frame);
                }
            }
        }
    );

    impl FrameDelegate {
        fn new(frames: SyncSender<Frame>) -> Retained<Self> {
            let this = Self::alloc();
            let this = this.set_ivars(FrameDelegateIvars { frames });
            // SAFETY: NSObject's init initializes a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Copy one BGRA pixel buffer into straight-alpha RGBA, row by row (the buffer stride is
    /// usually wider than the image, so a single contiguous copy would shear the picture).
    fn copy_frame(sample_buffer: &CMSampleBuffer) -> Option<Frame> {
        // SAFETY: the callback hands us a valid sample buffer for the duration of the call.
        let pixel_buffer = unsafe { sample_buffer.image_buffer() }?;
        let pixel_buffer: &CVPixelBuffer = &pixel_buffer;
        if CVPixelBufferGetPixelFormatType(pixel_buffer) != kCVPixelFormatType_32BGRA {
            return None;
        }
        let width = CVPixelBufferGetWidth(pixel_buffer);
        let height = CVPixelBufferGetHeight(pixel_buffer);
        let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
        if width == 0 || height == 0 || stride < width.checked_mul(4)? {
            return None;
        }
        let len = width.checked_mul(height)?.checked_mul(4)?;
        // SAFETY: a read-only lock; the unlock below is unconditional and uses the same flags.
        if unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) }
            != 0
        {
            return None;
        }
        let base = CVPixelBufferGetBaseAddress(pixel_buffer) as *const u8;
        let mut rgba = vec![0u8; len];
        if !base.is_null() {
            for y in 0..height {
                for x in 0..width {
                    // SAFETY: every row is `stride` bytes and `x * 4 + 3 < stride`, so these
                    // four reads stay inside the locked buffer.
                    unsafe {
                        let src = base.add(y * stride + x * 4);
                        let dst = (y * width + x) * 4;
                        rgba[dst] = *src.add(2);
                        rgba[dst + 1] = *src.add(1);
                        rgba[dst + 2] = *src;
                        rgba[dst + 3] = *src.add(3);
                    }
                }
            }
        }
        // SAFETY: matches the lock above; the copy is finished.
        unsafe {
            CVPixelBufferUnlockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
        }
        Some(Frame {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}
#[cfg(not(any(
    target_os = "linux",
    target_os = "windows",
    target_os = "macos",
    target_os = "ios"
)))]
mod platform {
    use super::*;

    // Android needs a Camera2/JNI bridge and WASM needs getUserMedia; neither is wired in
    // this build, so they continue through the image/clipboard path.
    pub fn available() -> bool {
        false
    }

    pub fn open() -> Result<Box<dyn Camera>, Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_keys_are_stable_and_distinct() {
        assert_eq!(Error::Unsupported.i18n_key(), "scan.no_camera");
        assert_eq!(Error::NotFound.i18n_key(), "scan.no_camera");
        assert_eq!(Error::Busy.i18n_key(), "scan.camera_busy");
        assert_eq!(Error::Frame.i18n_key(), "scan.camera_frame");
    }

    /// Enumerating must never panic, even on a headless machine with no device nodes.
    #[test]
    fn enumeration_never_panics() {
        let _ = available();
        // On a target without a backend open must fail closed, never succeed.
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        assert!(matches!(open(), Err(Error::Unsupported)));
    }
}

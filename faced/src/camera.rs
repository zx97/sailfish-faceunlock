//! Camera capture through GStreamer's `droidcamsrc` element (Sailfish's
//! Android HAL bridge), loaded at run time so the binary has no link-time
//! dependency on GStreamer.
//!
//! The element's viewfinder pad produces NV21 frames in plain memory, which is
//! exactly what `faceunlock_core::image::RgbImage::from_nv21` consumes.

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::Arc;

/// GStreamer state values (`GstState`).
const GST_STATE_NULL: c_int = 1;
const GST_STATE_PLAYING: c_int = 4;

/// Opaque pointer type for GStreamer objects.
type GstPtr = *mut c_void;

pub struct GstApi {
    _gst: Library,
    _app: Library,
    parse_launch: unsafe extern "C" fn(*const c_char, *mut c_void) -> GstPtr,
    element_set_state: unsafe extern "C" fn(GstPtr, c_int) -> c_int,
    bin_get_by_name: unsafe extern "C" fn(GstPtr, *const c_char) -> GstPtr,
    object_unref: unsafe extern "C" fn(GstPtr),
    sample_get_buffer: unsafe extern "C" fn(GstPtr) -> GstPtr,
    sample_get_caps: unsafe extern "C" fn(GstPtr) -> GstPtr,
    sample_unref: unsafe extern "C" fn(GstPtr),
    buffer_extract: unsafe extern "C" fn(GstPtr, usize, *mut c_void, usize) -> usize,
    buffer_get_size: unsafe extern "C" fn(GstPtr) -> usize,
    caps_get_structure: unsafe extern "C" fn(GstPtr, u32) -> GstPtr,
    structure_get_int: unsafe extern "C" fn(GstPtr, *const c_char, *mut c_int) -> c_int,
    structure_get_string: unsafe extern "C" fn(GstPtr, *const c_char) -> *const c_char,
    app_sink_try_pull_sample: unsafe extern "C" fn(GstPtr, u64) -> GstPtr,
    init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char),
}

impl GstApi {
    /// Load the libraries and resolve the handful of entry points we need.
    pub fn load() -> Result<Arc<Self>, String> {
        unsafe {
            let gst = Library::new("libgstreamer-1.0.so.0")
                .map_err(|e| format!("libgstreamer-1.0.so.0: {e}"))?;
            let app = Library::new("libgstapp-1.0.so.0")
                .map_err(|e| format!("libgstapp-1.0.so.0: {e}"))?;
            macro_rules! sym {
                ($lib:expr, $name:literal, $ty:ty) => {{
                    let s = $lib
                        .get::<$ty>(concat!($name, "\0").as_bytes())
                        .map_err(|e| format!("{}: {e}", $name))?;
                    *s
                }};
            }
            let api = GstApi {
                parse_launch: sym!(gst, "gst_parse_launch", unsafe extern "C" fn(*const c_char, *mut c_void) -> GstPtr),
                element_set_state: sym!(gst, "gst_element_set_state", unsafe extern "C" fn(GstPtr, c_int) -> c_int),
                bin_get_by_name: sym!(gst, "gst_bin_get_by_name", unsafe extern "C" fn(GstPtr, *const c_char) -> GstPtr),
                object_unref: sym!(gst, "gst_object_unref", unsafe extern "C" fn(GstPtr)),
                sample_get_buffer: sym!(gst, "gst_sample_get_buffer", unsafe extern "C" fn(GstPtr) -> GstPtr),
                sample_get_caps: sym!(gst, "gst_sample_get_caps", unsafe extern "C" fn(GstPtr) -> GstPtr),
                sample_unref: sym!(gst, "gst_sample_unref", unsafe extern "C" fn(GstPtr)),
                buffer_extract: sym!(gst, "gst_buffer_extract", unsafe extern "C" fn(GstPtr, usize, *mut c_void, usize) -> usize),
                buffer_get_size: sym!(gst, "gst_buffer_get_size", unsafe extern "C" fn(GstPtr) -> usize),
                caps_get_structure: sym!(gst, "gst_caps_get_structure", unsafe extern "C" fn(GstPtr, u32) -> GstPtr),
                structure_get_int: sym!(gst, "gst_structure_get_int", unsafe extern "C" fn(GstPtr, *const c_char, *mut c_int) -> c_int),
                structure_get_string: sym!(gst, "gst_structure_get_string", unsafe extern "C" fn(GstPtr, *const c_char) -> *const c_char),
                app_sink_try_pull_sample: sym!(app, "gst_app_sink_try_pull_sample", unsafe extern "C" fn(GstPtr, u64) -> GstPtr),
                init: sym!(gst, "gst_init", unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char)),
                _gst: gst,
                _app: app,
            };
            (api.init)(std::ptr::null_mut(), std::ptr::null_mut());
            Ok(Arc::new(api))
        }
    }
}

/// How the pixels of a frame are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    Nv21,
    Nv12,
    Rgb,
}

impl FrameFormat {
    fn from_gst(name: &str) -> Self {
        match name {
            "NV21" => FrameFormat::Nv21,
            "NV12" => FrameFormat::Nv12,
            "RGB" => FrameFormat::Rgb,
            _ => FrameFormat::Rgb,
        }
    }
}

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub format: FrameFormat,
    pub data: Vec<u8>,
}

pub struct Capture {
    api: Arc<GstApi>,
    pipeline: GstPtr,
    sink: GstPtr,
    width: usize,
    height: usize,
}

// The GStreamer objects are used from a single worker thread at a time.
unsafe impl Send for Capture {}

impl Capture {
    /// Start the viewfinder pipeline on `device` (0 = back, 1 = front).
    pub fn open(api: &Arc<GstApi>, device: i32, width: usize, height: usize) -> Result<Self, String> {
        let desc = format!(
            "droidcamsrc mode=2 camera-device={device} name=cam \
             cam.vfsrc ! video/x-raw,format=NV21,width={width},height={height} ! \
             appsink name=sink max-buffers=2 drop=true sync=false emit-signals=false"
        );
        let cdesc = CString::new(desc.clone()).map_err(|e| e.to_string())?;
        let pipeline = unsafe { (api.parse_launch)(cdesc.as_ptr(), std::ptr::null_mut()) };
        if pipeline.is_null() {
            return Err(format!("gst_parse_launch failed for: {desc}"));
        }
        let sink_name = CString::new("sink").unwrap();
        let sink = unsafe { (api.bin_get_by_name)(pipeline, sink_name.as_ptr()) };
        if sink.is_null() {
            unsafe { (api.object_unref)(pipeline) };
            return Err("appsink named sink not found in pipeline".to_string());
        }
        let ret = unsafe { (api.element_set_state)(pipeline, GST_STATE_PLAYING) };
        // GstStateChangeReturn: 0 FAILURE, 1 SUCCESS, 2 ASYNC, 3 NO_PREROLL
        if ret == 0 {
            unsafe {
                (api.object_unref)(sink);
                (api.object_unref)(pipeline);
            }
            return Err("pipeline refused to go to PLAYING".to_string());
        }
        Ok(Self { api: api.clone(), pipeline, sink, width, height })
    }

    /// Pull the next frame, waiting at most `timeout_ms`.
    pub fn pull(&self, timeout_ms: u64) -> Option<Frame> {
        let sample = unsafe {
            (self.api.app_sink_try_pull_sample)(self.sink, timeout_ms.saturating_mul(1_000_000))
        };
        if sample.is_null() {
            return None;
        }
        unsafe {
            let caps = (self.api.sample_get_caps)(sample);
            let mut width = self.width as c_int;
            let mut height = self.height as c_int;
            let mut format = FrameFormat::Nv21;
            if !caps.is_null() {
                let st = (self.api.caps_get_structure)(caps, 0);
                if !st.is_null() {
                    let k_w = CString::new("width").unwrap();
                    let k_h = CString::new("height").unwrap();
                    let k_f = CString::new("format").unwrap();
                    (self.api.structure_get_int)(st, k_w.as_ptr(), &mut width);
                    (self.api.structure_get_int)(st, k_h.as_ptr(), &mut height);
                    let f = (self.api.structure_get_string)(st, k_f.as_ptr());
                    if !f.is_null() {
                        let fname = std::ffi::CStr::from_ptr(f).to_string_lossy().into_owned();
                        format = FrameFormat::from_gst(&fname);
                    }
                }
            }
            let buffer = (self.api.sample_get_buffer)(sample);
            if buffer.is_null() {
                (self.api.sample_unref)(sample);
                return None;
            }
            let size = (self.api.buffer_get_size)(buffer);
            let mut data = vec![0u8; size];
            let copied = (self.api.buffer_extract)(buffer, 0, data.as_mut_ptr() as *mut c_void, size);
            data.truncate(copied);
            (self.api.sample_unref)(sample);
            Some(Frame { width: width as usize, height: height as usize, format, data })
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            (self.api.element_set_state)(self.pipeline, GST_STATE_NULL);
            (self.api.object_unref)(self.sink);
            (self.api.object_unref)(self.pipeline);
        }
    }
}

//! The `org.sailfishos.fingerprint1` D-Bus service, backed by the front camera.
//!
//! `sailfish-devicelock-fpd` (the device lock daemon) is a client of that
//! interface: it calls `Identify` while the lock screen asks for an
//! authentication, waits for `Identified(key)`, calls `Enroll(key)` from the
//! fingerprint settings page and `Remove`/`GetAll` to manage templates.
//! Answering with a face match therefore unlocks the device through the
//! stock device lock, without any change to Sailfish's own components.

use crate::camera::{Capture, FrameFormat, GstApi};
use crate::config::Config;
use faceunlock_core::{embed::cosine, FaceEngine, RgbImage, Store};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SERVICE_NAME: &str = "org.sailfishos.fingerprint1";
const OBJECT_PATH: &str = "/org/sailfishos/fingerprint1";

// Reply codes of the fingerprint daemon API.
const FPREPLY_STARTED: i32 = 0;
const FPREPLY_FAILED: i32 = 1;
const FPREPLY_ALREADY_IDLE: i32 = 2;
const FPREPLY_ALREADY_BUSY: i32 = 3;
const FPREPLY_DENIED: i32 = 4;
const FPREPLY_KEY_ALREADY_EXISTS: i32 = 5;
const FPREPLY_KEY_DOES_NOT_EXIST: i32 = 6;
const FPREPLY_NO_KEYS_AVAILABLE: i32 = 7;
const FPREPLY_KEY_IS_INVALID: i32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)] // the full protocol enum, some states are never entered
enum FpdState {
    Idle,
    Enrolling,
    Identifying,
    Enumerating,
    Removing,
    Verifying,
    Aborting,
    Unset,
}

impl FpdState {
    fn name(self) -> &'static str {
        match self {
            FpdState::Idle => "FPSTATE_IDLE",
            FpdState::Enrolling => "FPSTATE_ENROLLING",
            FpdState::Identifying => "FPSTATE_IDENTIFYING",
            FpdState::Enumerating => "FPSTATE_ENUMERATING",
            FpdState::Removing => "FPSTATE_REMOVING",
            FpdState::Verifying => "FPSTATE_VERIFYING",
            FpdState::Aborting => "FPSTATE_ABORTING",
            FpdState::Unset => "FPSTATE_UNSET",
        }
    }
}

enum Command {
    Identify { verify: bool },
    Enroll { key: String },
    Remove { keys: Vec<String> },
}

struct Service {
    cfg: Config,
    state: Mutex<FpdState>,
    caller: Mutex<Option<String>>,
    store: Mutex<Store>,
    conn: OnceLock<zbus::Connection>,
    cmd_tx: mpsc::Sender<Command>,
    abort: AtomicBool,
    fetching: AtomicBool,
}

impl Service {
    /// Emit a signal without arguments (`Aborted`, `Failed`, `Verified`).
    fn emit_none(&self, signal: &str) {
        let Some(conn) = self.conn.get() else { return };
        let r = zbus::block_on(async {
            let e = zbus::object_server::SignalEmitter::new(conn, OBJECT_PATH)?;
            match signal {
                "Aborted" => e.aborted().await,
                "Failed" => e.failed().await,
                "Verified" => e.verified().await,
                other => Err(zbus::Error::Failure(format!("unknown signal {other}"))),
            }
        });
        if let Err(e) = r {
            eprintln!("faced: emit {signal} failed: {e}");
        }
    }

    /// Emit a string-carrying signal.
    fn emit_str(&self, signal: &str, value: &str) {
        let Some(conn) = self.conn.get() else { return };
        let r = zbus::block_on(async {
            let e = zbus::object_server::SignalEmitter::new(conn, OBJECT_PATH)?;
            match signal {
                "StateChanged" => e.state_changed(value).await,
                "ErrorInfo" => e.error_info(value).await,
                "AcquisitionInfo" => e.acquisition_info(value).await,
                "Added" => e.added(value).await,
                "Removed" => e.removed(value).await,
                "Identified" => e.identified(value).await,
                "ModelsChanged" => e.models_changed(value).await,
                "EnrollHint" => e.enroll_hint(value).await,
                other => Err(zbus::Error::Failure(format!("unknown signal {other}"))),
            }
        });
        if let Err(e) = r {
            eprintln!("faced: emit {signal} failed: {e}");
        }
    }

    /// Emit an integer-carrying signal (`EnrollProgressChanged`).
    fn emit_i32(&self, signal: &str, value: i32) {
        let Some(conn) = self.conn.get() else { return };
        let r = zbus::block_on(async {
            let e = zbus::object_server::SignalEmitter::new(conn, OBJECT_PATH)?;
            match signal {
                "EnrollProgressChanged" => e.enroll_progress_changed(value).await,
                other => Err(zbus::Error::Failure(format!("unknown signal {other}"))),
            }
        });
        if let Err(e) = r {
            eprintln!("faced: emit {signal} failed: {e}");
        }
    }

    fn state_name(&self) -> &'static str {
        self.state.lock().unwrap().name()
    }

    /// Is the display on (or dimmed)? Asked to MCE over the system bus: the
    /// device lock keeps `Identify` armed while the screen is off, and running
    /// the camera then would burn the battery for nothing. When MCE cannot be
    /// reached we assume the screen is on (fail open).
    fn display_is_on(&self) -> bool {
        if !self.cfg.display_gate {
            return true;
        }
        let Some(conn) = self.conn.get() else { return true };
        let result: Result<String, zbus::Error> = zbus::block_on(async {
            let reply = conn
                .call_method(
                    Some("com.nokia.mce"),
                    "/com/nokia/mce/request",
                    Some("com.nokia.mce.request"),
                    "get_display_status",
                    &(),
                )
                .await?;
            let status: String = reply.body().deserialize::<String>()?;
            Ok(status)
        });
        match result {
            Ok(status) => status == "on" || status == "dim",
            Err(_) => true,
        }
    }

    /// Should an `Identify` request look at the camera right now?
    ///
    /// The device lock keeps `Identify` armed after an unlock too, and while
    /// the display is off, so neither "an Identify is pending" nor "the screen
    /// is on" is enough: the device must also be locked. State comes from the
    /// device lock itself (1 Locked, 2/3 lockouts). Both queries fail open.
    fn identify_wanted(&self) -> bool {
        if !self.cfg.display_gate {
            return true;
        }
        if !self.display_is_on() {
            return false;
        }
        let Some(conn) = self.conn.get() else { return true };
        let state: Result<u32, zbus::Error> = zbus::block_on(async {
            let reply = conn
                .call_method(
                    Some("org.nemomobile.devicelock"),
                    "/devicelock",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.nemomobile.devicelock.DeviceLock", "State"),
                )
                .await?;
            let value: zbus::zvariant::OwnedValue = reply.body().deserialize()?;
            u32::try_from(value).map_err(|e| zbus::Error::Failure(e.to_string()))
        });
        match state {
            Ok(0) => false, // Unlocked
            _ => true,
        }
    }

    /// Change state and announce it. Callers must have released the lock.
    fn set_state(&self, new: FpdState) {
        let changed = {
            let mut st = self.state.lock().unwrap();
            let changed = *st != new;
            *st = new;
            changed
        };
        if new == FpdState::Idle {
            *self.caller.lock().unwrap() = None;
        }
        if changed {
            eprintln!("faced: state -> {}", new.name());
            self.emit_str("StateChanged", new.name());
        }
    }

    fn busy_for_other(&self, caller: &Option<String>) -> bool {
        let cur = self.caller.lock().unwrap();
        match (cur.as_ref(), caller) {
            (Some(held), Some(me)) => held != me,
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// Start `new` from Idle, or from an armed Identify: the device lock keeps
    /// Identify open even when nobody is authenticating (device unlocked, screen
    /// off), so Enroll/Remove break it first and let the worker enter `new`
    /// after the abort. Any other state means another operation is running.
    fn begin_or_preempt(&self, caller: Option<String>, new: FpdState) -> i32 {
        let cur = *self.state.lock().unwrap();
        match cur {
            FpdState::Idle => {
                if !self.try_begin(caller, new) {
                    return FPREPLY_ALREADY_BUSY;
                }
                FPREPLY_STARTED
            }
            FpdState::Identifying => {
                *self.caller.lock().unwrap() = caller;
                *self.state.lock().unwrap() = FpdState::Aborting;
                self.abort.store(true, Ordering::SeqCst);
                FPREPLY_STARTED
            }
            _ => FPREPLY_ALREADY_BUSY,
        }
    }

    /// Take the daemon from Idle to `new`, recording the caller.
    fn try_begin(&self, caller: Option<String>, new: FpdState) -> bool {
        if self.busy_for_other(&caller) {
            return false;
        }
        let mut st = self.state.lock().unwrap();
        if *st != FpdState::Idle {
            return false;
        }
        *st = new;
        *self.caller.lock().unwrap() = caller;
        self.abort.store(false, Ordering::SeqCst);
        drop(st);
        self.emit_str("StateChanged", new.name());
        true
    }
}

struct FpdIface {
    svc: Arc<Service>,
}

fn sender(hdr: &zbus::message::Header<'_>) -> Option<String> {
    hdr.sender().map(|s| s.to_string())
}

#[zbus::interface(name = "org.sailfishos.fingerprint1")]
impl FpdIface {
    /// Start enrolling a new face under `key`.
    async fn enroll(&self, key: String, #[zbus(header)] hdr: zbus::message::Header<'_>) -> i32 {
        let caller = sender(&hdr);
        let key = key.trim().to_string();
        eprintln!("faced: Enroll({key:?}) from {caller:?}");
        if key.is_empty()
            || key.len() > 64
            || key.chars().any(|c| c.is_control() || c == '/')
        {
            return FPREPLY_KEY_IS_INVALID;
        }
        // Jolla's fingerprint settings page names its entries finger<N>.
        // Faces are enrolled as visage<N> by our own page only; refusing
        // anything else keeps the template list free of fingerprint names.
        if !key.starts_with("visage") {
            eprintln!("faced: refusing Enroll({key:?}): face names start with visage");
            return FPREPLY_DENIED;
        }
        if self.svc.store.lock().unwrap().contains(&key) {
            return FPREPLY_KEY_ALREADY_EXISTS;
        }
        if self.svc.begin_or_preempt(caller, FpdState::Enrolling) != FPREPLY_STARTED {
            return FPREPLY_ALREADY_BUSY;
        }
        self.svc.emit_i32("EnrollProgressChanged", 0);
        if self.svc.cmd_tx.send(Command::Enroll { key }).is_err() {
            self.svc.set_state(FpdState::Idle);
            return FPREPLY_FAILED;
        }
        FPREPLY_STARTED
    }

    /// Authenticate the user: emits `Identified(key)` on success.
    async fn identify(&self, #[zbus(header)] hdr: zbus::message::Header<'_>) -> i32 {
        let caller = sender(&hdr);
        eprintln!("faced: Identify from {caller:?}");
        if self.svc.store.lock().unwrap().keys().is_empty() {
            return FPREPLY_NO_KEYS_AVAILABLE;
        }
        if !self.svc.try_begin(caller, FpdState::Identifying) {
            return FPREPLY_ALREADY_BUSY;
        }
        if self.svc.cmd_tx.send(Command::Identify { verify: false }).is_err() {
            self.svc.set_state(FpdState::Idle);
            return FPREPLY_FAILED;
        }
        FPREPLY_STARTED
    }

    /// Authenticate without naming the face: emits `Verified()` on success.
    async fn verify(&self, #[zbus(header)] hdr: zbus::message::Header<'_>) -> i32 {
        let caller = sender(&hdr);
        eprintln!("faced: Verify from {caller:?}");
        if self.svc.store.lock().unwrap().keys().is_empty() {
            return FPREPLY_NO_KEYS_AVAILABLE;
        }
        if !self.svc.try_begin(caller, FpdState::Verifying) {
            return FPREPLY_ALREADY_BUSY;
        }
        if self.svc.cmd_tx.send(Command::Identify { verify: true }).is_err() {
            self.svc.set_state(FpdState::Idle);
            return FPREPLY_FAILED;
        }
        FPREPLY_STARTED
    }

    /// Abort the operation in progress.
    async fn abort(&self, #[zbus(header)] hdr: zbus::message::Header<'_>) -> i32 {
        let caller = sender(&hdr);
        eprintln!("faced: Abort from {caller:?}");
        if self.svc.busy_for_other(&caller) {
            return FPREPLY_ALREADY_IDLE;
        }
        let current = *self.svc.state.lock().unwrap();
        if current == FpdState::Idle || current == FpdState::Aborting {
            return FPREPLY_ALREADY_IDLE;
        }
        *self.svc.state.lock().unwrap() = FpdState::Aborting;
        self.svc.abort.store(true, Ordering::SeqCst);
        FPREPLY_STARTED
    }

    /// Names of the enrolled faces.
    fn get_all(&self) -> Vec<String> {
        let keys = self.svc.store.lock().unwrap().keys();
        eprintln!("faced: GetAll -> {keys:?}");
        keys
    }

    /// Remove every face whose name matches the glob `key_pattern`.
    async fn remove(
        &self,
        key_pattern: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
    ) -> i32 {
        let caller = sender(&hdr);
        eprintln!("faced: Remove({key_pattern:?}) from {caller:?}");
        let keys = self
            .svc
            .store
            .lock()
            .unwrap()
            .templates
            .iter()
            .filter(|t| faceunlock_core::store::glob_match(&key_pattern, &t.key))
            .map(|t| t.key.clone())
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return FPREPLY_KEY_DOES_NOT_EXIST;
        }
        if self.svc.begin_or_preempt(caller, FpdState::Removing) != FPREPLY_STARTED {
            return FPREPLY_ALREADY_BUSY;
        }
        if self.svc.cmd_tx.send(Command::Remove { keys }).is_err() {
            self.svc.set_state(FpdState::Idle);
            return FPREPLY_FAILED;
        }
        FPREPLY_STARTED
    }

    /// Current state name, e.g. `FPSTATE_IDLE`.
    fn get_state(&self) -> String {
        self.svc.state_name().to_string()
    }

    /// Device lock asks for the owner's uid before listing or enrolling.
    fn set_user(&self, uid: u32) -> i32 {
        eprintln!("faced: SetUser({uid})");
        FPREPLY_STARTED
    }

    /// State of the model files: "ready", "missing" or "downloading".
    /// Extension of the fingerprint API for the Visage settings page.
    fn model_status(&self) -> String {
        if self.svc.fetching.load(Ordering::SeqCst) {
            "downloading".to_string()
        } else if crate::models::models_ready(&self.svc.cfg.model_dir) {
            "ready".to_string()
        } else {
            "missing".to_string()
        }
    }

    /// Download the InsightFace models from the upstream release into the
    /// model directory. Progress and result arrive as `ModelsChanged` signals
    /// ("downloading NN", "ready", "failed").
    async fn fetch_models(&self, #[zbus(header)] hdr: zbus::message::Header<'_>) -> i32 {
        let caller = sender(&hdr);
        eprintln!("faced: FetchModels from {caller:?}");
        if self.svc.fetching.swap(true, Ordering::SeqCst) {
            return FPREPLY_ALREADY_BUSY;
        }
        let svc = Arc::clone(&self.svc);
        let spawned = std::thread::Builder::new()
            .name("faced-models".into())
            .spawn(move || {
                let mut last = String::new();
                let result = crate::models::fetch_models(&svc.cfg.model_dir, |state| {
                    if state != last {
                        last = state.to_string();
                        eprintln!("faced: {state}");
                        svc.emit_str("ModelsChanged", state);
                    }
                });
                match result {
                    Ok(()) => {
                        eprintln!("faced: models ready in {}", svc.cfg.model_dir.display());
                        svc.emit_str("ModelsChanged", "ready");
                    }
                    Err(e) => {
                        eprintln!("faced: model download failed: {e}");
                        svc.emit_str("ModelsChanged", "failed");
                    }
                }
                svc.fetching.store(false, Ordering::SeqCst);
            });
        match spawned {
            Ok(_) => FPREPLY_STARTED,
            Err(e) => {
                eprintln!("faced: cannot start download thread: {e}");
                self.svc.fetching.store(false, Ordering::SeqCst);
                FPREPLY_FAILED
            }
        }
    }

    /// Rename an enrolled face (extension of the fingerprint API, used by the
    /// Visage settings page). Allowed while idle or with an armed Identify.
    async fn rename_face(
        &self,
        old_key: String,
        new_key: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
    ) -> i32 {
        let caller = sender(&hdr);
        let new_key = new_key.trim().to_string();
        eprintln!("faced: RenameFace({old_key:?} -> {new_key:?}) from {caller:?}");
        if new_key.is_empty()
            || new_key.len() > 64
            || new_key.chars().any(|c| c.is_control() || c == '/')
        {
            return FPREPLY_KEY_IS_INVALID;
        }
        if new_key == old_key {
            return FPREPLY_STARTED;
        }
        let mut store = self.svc.store.lock().unwrap();
        if store.contains(&new_key) {
            return FPREPLY_KEY_ALREADY_EXISTS;
        }
        let Some(template) = store.templates.iter_mut().find(|t| t.key == old_key) else {
            return FPREPLY_KEY_DOES_NOT_EXIST;
        };
        template.key = new_key;
        if let Err(e) = store.save(&self.svc.cfg.store_path) {
            eprintln!("faceunlock: cannot save store: {e}");
            return FPREPLY_FAILED;
        }
        FPREPLY_STARTED
    }

    // Signals of the fingerprint daemon API. They are declared here so zbus
    // lists them in the introspection XML: Nemo.DBus (the QML side of the
    // settings page) only connects handlers for signals it can introspect.
    #[zbus(signal)]
    async fn state_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        state: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn acquisition_info(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        info: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn enroll_progress_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        percent: i32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn error_info(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        error: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn removed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        key: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn added(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        key: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn identified(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        key: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn aborted(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn failed(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn verified(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn models_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        state: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn enroll_hint(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        hint: &str,
    ) -> zbus::Result<()>;
}

pub fn run(cfg: Config) -> Result<(), String> {
    let mut store = Store::load(&cfg.store_path);
    if cfg.threshold > 0.0 {
        store.threshold = cfg.threshold;
    }
    eprintln!(
        "faced: {} template(s) in {}, threshold {:.2}",
        store.templates.len(),
        cfg.store_path.display(),
        store.threshold()
    );

    let (tx, rx) = mpsc::channel();
    let svc = Arc::new(Service {
        state: Mutex::new(FpdState::Idle),
        caller: Mutex::new(None),
        store: Mutex::new(store),
        conn: OnceLock::new(),
        cmd_tx: tx,
        abort: AtomicBool::new(false),
        fetching: AtomicBool::new(false),
        cfg,
    });

    let worker_svc = Arc::clone(&svc);
    std::thread::Builder::new()
        .name("faced-worker".into())
        .spawn(move || worker_loop(worker_svc, rx))
        .map_err(|e| format!("cannot spawn worker: {e}"))?;

    zbus::block_on(async {
        let conn = zbus::connection::Builder::system()
            .map_err(|e| format!("system bus: {e}"))?
            .name(SERVICE_NAME)
            .map_err(|e| format!("bus name: {e}"))?
            .serve_at(
                OBJECT_PATH,
                FpdIface { svc: Arc::clone(&svc) },
            )
            .map_err(|e| format!("serve object: {e}"))?
            .build()
            .await
            .map_err(|e| format!("connect: {e}"))?;
        svc.conn.set(conn).ok();
        eprintln!("faced: registered {SERVICE_NAME} at {OBJECT_PATH}");
        std::future::pending::<()>().await;
        Ok::<(), String>(())
    })
}

// ---------------------------------------------------------------------------
// Worker thread: camera + face engine, reaches the store and the bus through
// `Service` (the D-Bus methods only queue commands and flip flags).
// ---------------------------------------------------------------------------

fn worker_loop(svc: Arc<Service>, rx: mpsc::Receiver<Command>) {
    let api = match GstApi::load() {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("faced: GStreamer unavailable: {e}");
            None
        }
    };
    let mut engine: Option<FaceEngine> = None;
    while let Ok(cmd) = rx.recv() {
        match &cmd {
            Command::Identify { verify } => svc.set_state(if *verify {
                FpdState::Verifying
            } else {
                FpdState::Identifying
            }),
            Command::Enroll { .. } => svc.set_state(FpdState::Enrolling),
            Command::Remove { .. } => svc.set_state(FpdState::Removing),
        }
        let result = match cmd {
            Command::Identify { verify } => {
                run_identify(&svc, api.as_ref(), &mut engine, verify)
            }
            Command::Enroll { key } => run_enroll(&svc, api.as_ref(), &mut engine, &key),
            Command::Remove { keys } => run_remove(&svc, &keys),
        };
        if let Err(e) = result {
            eprintln!("faced: operation failed: {e}");
            svc.emit_str("ErrorInfo", "FPERROR_UNABLE_TO_PROCESS");
            svc.emit_none("Failed");
            // The device lock re-arms Identify as soon as it is idle; pause a
            // little so a persistent failure (missing models, busy camera)
            // does not turn into a busy loop.
            std::thread::sleep(Duration::from_secs(2));
        }
        svc.set_state(FpdState::Idle);
    }
}

fn load_engine<'a>(slot: &'a mut Option<FaceEngine>, cfg: &Config) -> Result<&'a mut FaceEngine, String> {
    if slot.is_none() {
        let det = cfg.det_model();
        let emb = cfg.emb_model();
        let engine = FaceEngine::new(&det, &emb).map_err(|e| {
            format!("cannot load models {} / {}: {e}", det.display(), emb.display())
        })?;
        eprintln!("faced: models loaded");
        *slot = Some(engine);
    }
    Ok(slot.as_mut().unwrap())
}

/// Read a PPM image for `--fake-camera` runs.
fn read_fake_frame(path: &std::path::Path) -> Result<RgbImage, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("fake camera {}: {e}", path.display()))?;
    RgbImage::from_ppm(&bytes).ok_or_else(|| format!("fake camera: cannot parse {}", path.display()))
}

fn open_camera(api: Option<&Arc<GstApi>>, cfg: &Config) -> Result<Capture, String> {
    let api = api.ok_or_else(|| "GStreamer not loaded".to_string())?;
    Capture::open(api, cfg.camera_device, cfg.width, cfg.height)
}

/// Convert a frame to RGB, or `None` when the format is not supported.
fn frame_to_rgb(frame: &crate::camera::Frame) -> Option<RgbImage> {
    match frame.format {
        FrameFormat::Nv21 => Some(RgbImage::from_nv21(&frame.data, frame.width, frame.height)),
        FrameFormat::Rgb => {
            let mut img = RgbImage::new(frame.width, frame.height);
            let need = img.data.len();
            if frame.data.len() < need {
                return None;
            }
            img.data.copy_from_slice(&frame.data[..need]);
            Some(img)
        }
        _ => None,
    }
}

/// Largest face in the frame, if it is big enough to be trusted.
fn detect_face(
    engine: &mut FaceEngine,
    img: &RgbImage,
    min_face_px: usize,
) -> Result<Option<faceunlock_core::Analyzed>, String> {
    let face = engine.analyze_largest(img).map_err(|e| e.to_string())?;
    Ok(face.filter(|f| f.detection.width() >= min_face_px as f32))
}

fn run_identify(
    svc: &Service,
    api: Option<&Arc<GstApi>>,
    engine: &mut Option<FaceEngine>,
    verify: bool,
) -> Result<(), String> {
    let cfg = &svc.cfg;
    load_engine(engine, cfg)?;
    let fake = cfg.fake_camera.as_deref().map(read_fake_frame).transpose()?;
    let capture = if fake.is_none() { Some(open_camera(api, cfg)?) } else { None };
    let mut started: Option<Instant> = None;
    let timeout = Duration::from_secs(cfg.identify_timeout_secs);
    let mut frames = 0u64;
    loop {
        if svc.abort.load(Ordering::SeqCst) {
            eprintln!("faced: identify aborted after {frames} frame(s)");
            svc.emit_none("Aborted");
            return Ok(());
        }
        // Wait for a visible lock screen instead of filming a dark pocket or
        // the home screen: the device lock keeps Identify armed all the time.
        if !svc.identify_wanted() {
            started = None;
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let t0 = *started.get_or_insert_with(Instant::now);
        if cfg.identify_timeout_secs > 0 && t0.elapsed() >= timeout {
            eprintln!("faced: identify timed out after {frames} frame(s)");
            svc.emit_str("ErrorInfo", "FPERROR_TIMEOUT");
            svc.emit_none("Failed");
            return Ok(());
        }
        let img = match (&fake, &capture) {
            (Some(img), _) => {
                std::thread::sleep(Duration::from_millis(120));
                img.clone()
            }
            (None, Some(cap)) => {
                let Some(frame) = cap.pull(150) else { continue };
                let Some(img) = frame_to_rgb(&frame) else {
                    return Err(format!("unsupported camera format {:?}", frame.format));
                };
                img
            }
            _ => return Err("no camera".into()),
        };
        frames += 1;
        let Some(face) = detect_face(engine.as_mut().unwrap(), &img, cfg.min_face_px)? else {
            continue;
        };
        if svc.abort.load(Ordering::SeqCst) {
            // An Abort arrived while the frame was being analysed.
            eprintln!("faced: identify aborted after {frames} frame(s)");
            svc.emit_none("Aborted");
            return Ok(());
        }
        let matched = svc.store.lock().unwrap().identify(&face.embedding);
        match matched {
            Some(m) => {
                eprintln!(
                    "faced: face matched {:?} score {:.3} after {} ms ({} frames)",
                    m.key,
                    m.score,
                    t0.elapsed().as_millis(),
                    frames
                );
                if verify {
                    svc.emit_none("Verified");
                } else {
                    svc.emit_str("Identified", &m.key);
                }
                return Ok(());
            }
            None => {
                // Log the best cosine every few frames: it is what tells an
                // impostor (low everywhere) from a bad match (close to the
                // threshold), and it is how the threshold gets tuned.
                if frames % 4 == 1 {
                    let best = svc.store.lock().unwrap().best(&face.embedding);
                    match best {
                        Some(b) => eprintln!(
                            "faced: face {:.0}px, no match: best {:.3} for {:?} (threshold {:.2})",
                            face.detection.width(),
                            b.score,
                            b.key,
                            svc.store.lock().unwrap().threshold()
                        ),
                        None => eprintln!("faced: face {:.0}px, empty store", face.detection.width()),
                    }
                }
            }
        }
    }
}

fn emit_hint(svc: &Service, last: &mut &'static str, hint: &'static str) {
    if *last != hint {
        *last = hint;
        if !hint.is_empty() {
            eprintln!("faced: enroll hint: {hint}");
        }
        svc.emit_str("EnrollHint", hint);
    }
}

fn run_enroll(
    svc: &Service,
    api: Option<&Arc<GstApi>>,
    engine: &mut Option<FaceEngine>,
    key: &str,
) -> Result<(), String> {
    let cfg = &svc.cfg;
    load_engine(engine, cfg)?;
    let fake = cfg.fake_camera.as_deref().map(read_fake_frame).transpose()?;
    let capture = if fake.is_none() { Some(open_camera(api, cfg)?) } else { None };
    let target = if fake.is_some() { 1 } else { cfg.enroll_samples.max(1) };
    let mut started: Option<Instant> = None;
    let timeout = Duration::from_secs(cfg.enroll_timeout_secs);
    let mut samples: Vec<Vec<f32>> = Vec::new();
    let mut frames = 0u64;
    let mut rejects = 0u32;
    // The first camera frames are dark while exposure settles: taking the
    // anchor sample then used to poison the whole enrollment.
    let warmup = Duration::from_millis(900);
    let mut hint: &'static str = "";
    let mut last_face: Option<Instant> = None;
    loop {
        if svc.abort.load(Ordering::SeqCst) {
            eprintln!("faced: enroll aborted");
            svc.emit_none("Aborted");
            return Ok(());
        }
        if !svc.display_is_on() {
            started = None;
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let t0 = *started.get_or_insert_with(Instant::now);
        if cfg.enroll_timeout_secs > 0 && t0.elapsed() >= timeout {
            eprintln!("faced: enroll timed out with {}/{target} sample(s)", samples.len());
            svc.emit_str("ErrorInfo", "FPERROR_TIMEOUT");
            svc.emit_none("Failed");
            return Ok(());
        }
        let img = match (&fake, &capture) {
            (Some(img), _) => {
                std::thread::sleep(Duration::from_millis(120));
                img.clone()
            }
            (None, Some(cap)) => {
                let Some(frame) = cap.pull(150) else { continue };
                let Some(img) = frame_to_rgb(&frame) else {
                    return Err(format!("unsupported camera format {:?}", frame.format));
                };
                img
            }
            _ => return Err("no camera".into()),
        };
        frames += 1;
        if fake.is_none() && t0.elapsed() < warmup {
            continue;
        }
        let Some(face) = detect_face(engine.as_mut().unwrap(), &img, cfg.min_face_px)? else {
            rejects = 0;
            // Tell the page when no face has been visible for a while.
            if last_face.map_or(true, |t| t.elapsed() > Duration::from_millis(1200)) {
                emit_hint(svc, &mut hint, "noface");
            }
            continue;
        };
        last_face = Some(Instant::now());
        let emb = face.embedding;
        // Exposure of the face tells the user why nothing progresses.
        let luma = img.mean_luma(&face.detection.bbox);
        // Confident detections only for the anchor; later samples just have
        // to look like it.
        let anchor_ok = face.detection.score >= 0.60;
        let similar = samples
            .first()
            .map(|anchor| cosine(anchor, &emb) >= 0.40)
            .unwrap_or(false);
        if luma < 55.0 {
            emit_hint(svc, &mut hint, "dark");
        } else if luma > 215.0 {
            emit_hint(svc, &mut hint, "bright");
        } else if !samples.is_empty() && !similar && rejects >= 1 {
            emit_hint(svc, &mut hint, "unclear");
        } else {
            emit_hint(svc, &mut hint, "");
        }
        if !samples.is_empty() && !similar {
            rejects += 1;
            if rejects % 4 == 1 {
                eprintln!(
                    "faced: enroll: face seen but too different from the anchor sample ({rejects} rejects, luma {luma:.0})"
                );
            }
            if (rejects >= 4 && anchor_ok) || rejects >= 8 {
                // The anchor was a bad frame (blur, half-lit): start over
                // from this face instead of stalling until the timeout.
                eprintln!("faced: enroll: restarting with a fresh anchor sample");
                samples.clear();
                rejects = 0;
            } else {
                continue;
            }
        } else if samples.is_empty() && !anchor_ok {
            continue;
        } else {
            rejects = 0;
        }
        samples.push(emb);
        let progress = ((samples.len() * 100) / target).min(99) as i32;
        eprintln!(
            "faced: enroll {}/{} sample(s) for {key:?} ({} frames)",
            samples.len(),
            target,
            frames
        );
        svc.emit_i32("EnrollProgressChanged", progress);
        if samples.len() >= target {
            break;
        }
    }
    // Store the individual samples plus their centroid: matching uses the
    // best cosine across all of them, the centroid smooths noise.
    let mut centroid = vec![0f32; samples[0].len()];
    for s in &samples {
        for (c, v) in centroid.iter_mut().zip(s.iter()) {
            *c += v;
        }
    }
    for c in centroid.iter_mut() {
        *c /= samples.len() as f32;
    }
    faceunlock_core::embed::l2_normalize(&mut centroid);
    let mut vectors = samples;
    vectors.push(centroid);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let save_result = {
        let mut store = svc.store.lock().unwrap();
        store.insert(key, vectors, now);
        store.save(&cfg.store_path)
    };
    if let Err(e) = save_result {
        return Err(format!("cannot save {}: {e}", cfg.store_path.display()));
    }
    eprintln!("faced: face {key:?} enrolled");
    svc.emit_i32("EnrollProgressChanged", 100);
    svc.emit_str("Added", key);
    Ok(())
}

fn run_remove(svc: &Service, keys: &[String]) -> Result<(), String> {
    let save_result = {
        let mut store = svc.store.lock().unwrap();
        store.templates.retain(|t| !keys.contains(&t.key));
        store.save(&svc.cfg.store_path)
    };
    for k in keys {
        eprintln!("faced: removed {k:?}");
        svc.emit_str("Removed", k);
    }
    save_result.map_err(|e| format!("cannot save store: {e}"))
}

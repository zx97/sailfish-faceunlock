# Architecture

`sailfish-faceunlock` is a single daemon (`faced`) plus a Rust core library
(`faceunlock-core`). The daemon speaks the D-Bus API of the Sailfish fingerprint
daemon, so the system believes it is talking to a fingerprint sensor.

## System context

```mermaid
flowchart LR
    subgraph UI["Sailfish UI"]
        LS["Lock screen<br/>(lipstick, DeviceLockAuthenticationInput)"]
        SET["Settings → Device lock → Fingerprints<br/>(FingerprintSensor, FingerprintSettings)"]
    end

    subgraph DL["Device lock daemon (root)"]
        DEV["encsfa-fpd<br/>(org.nemomobile.devicelock)<br/>state machine, LUKS code,<br/>authentication methods"]
    end

    subgraph FACEUNLOCK["sailfish-faceunlock"]
        FACED["faced<br/>org.sailfishos.fingerprint1"]
        CORE["faceunlock-core<br/>SCRFD + MobileFaceNet"]
        STORE["/var/lib/sailfish-faceunlock/faces.json<br/>mode 0600"]
    end

    subgraph HW["Hardware / system"]
        CAM["Front camera<br/>Android HAL via libhybris"]
        GST["GStreamer droidcamsrc"]
        MCE["MCE<br/>display state"]
    end

    LS -->|Authenticator D-Bus + socket| DEV
    SET -->|FingerprintSensor/Gst| DEV
    DEV -->|"Identify / Enroll / Abort /<br/>GetAll / Remove / GetState"| FACED
    FACED -->|"Identified / Added / Removed /<br/>Failed / Aborted / Progress / StateChanged"| DEV
    FACED --> CORE
    FACED --> STORE
    FACED --> GST --> CAM
    FACED -.->|"get_display_status"| MCE
```

`org.sailfishos.fingerprint1` is a single-owner bus name, so face unlock and
fingerprint unlock are mutually exclusive: while `sailfish-faced.service`
holds the name, the stock `sailfish-fpd` (fingerprint daemon) is masked and
stopped and the sensor cannot unlock the device (its templates stay stored).
`sailfish-faceunlock-switch` moves the name between the two services. The device lock
daemon notices the name owner change (`QDBusServiceWatcher`) and uses the new
owner with the same protocol.

Why not a device lock *plugin*? The device lock daemon loads in-process Qt
plugins (`/usr/lib64/sailfish-devicelock/plugins`, interface
`SailfishDeviceLock::AuthenticatorInterface`) but that ABI is private and the
lock screen UI only knows the built-in authentication methods (code,
fingerprint, confirmation). The D-Bus interface of the fingerprint daemon is a
documented, stable contract (the community port of `sailfish-fpd` implements
it), so taking over the bus name gives full integration — lock screen,
settings, feedback, enrollment progress — without patching Jolla's components.

## D-Bus API (`org.sailfishos.fingerprint1` at `/org/sailfishos/fingerprint1`)

Mirrors the Sailfish fingerprint daemon; `faced` implements the subset the
device lock daemon uses plus the rest for completeness.

### Methods

| Method | In | Out | Behaviour in `faced` |
|---|---|---|---|
| `Identify` | — | `i32` | If idle and the store is not empty: state `IDENTIFYING`, start a camera session. Reply `0` (`STARTED`), `3` (`ALREADY_BUSY`), `7` (`NO_KEYS_AVAILABLE`). |
| `Verify` | — | `i32` | Same as `Identify` but emits `Verified` instead of `Identified(key)`. |
| `Enroll` | `s` key | `i32` | State `ENROLLING`; collects `enroll_samples` embeddings of the largest face; saves; emits `Added(key)`. `5` (`KEY_ALREADY_EXISTS`), `8` (`KEY_IS_INVALID`). |
| `Abort` | — | `i32` | Sets the abort flag; the worker stops the camera and emits `Aborted`. `2` (`ALREADY_IDLE`) when nothing runs. |
| `Remove` | `s` key_pattern | `i32` | Glob match against the stored keys; state `REMOVING`; emits `Removed(key)` per entry. `6` (`KEY_DOES_NOT_EXIST`). |
| `GetAll` | — | `as` | Stored face keys. |
| `GetState` | — | `s` | `FPSTATE_IDLE`, `FPSTATE_IDENTIFYING`, … |
| `SetUser` | `u` uid | `i32` | Accepted and ignored (single-user store, root path). |
| `RenameFace` | `ss` old, new | `i32` | Extension of this daemon, used by the Visage page. Idle or armed `Identify`; `5` if the new name is taken, `6` if the old one is unknown. |
| `ModelStatus` | — | `s` | `ready`, `missing` or `downloading`. Extension used by the Visage page to show the download button. |
| `FetchModels` | — | `i32` | Starts the model download in a thread; progress arrives as `ModelsChanged`. |

### Signals

`StateChanged(s)`, `EnrollProgressChanged(i)`, `AcquisitionInfo(s)`,
`ErrorInfo(s)`, `Added(s)`, `Removed(s)`, `Identified(s)`, `Verified()`,
`Aborted()`, `Failed()`, and the extension `ModelsChanged(s)` with
`downloading NN`, `ready` or `failed`.

`ErrorInfo` carries `FPERROR_TIMEOUT` before a `Failed` triggered by the
identify/enroll timeout.

### Matching and tuning

`identify` takes the maximum cosine over all stored vectors of all faces (the
enrolment samples plus their centroid). On the phone with the default
threshold 0.45: the owner scores 0.57-0.62 on the lock screen, two other
people 0.14-0.26. A rejected face logs its best cosine:
`face 269px, no match: best 0.259 for "visage1" (threshold 0.45)`.

### Armed Identify and preemption

The device lock re-issues `Identify` whenever it is idle (after an unlock,
with the screen off, ...). `Enroll` and `Remove` therefore treat an armed
`Identify` (state `IDENTIFYING`) as preemptable: they set the abort flag and
queue the command; the worker emits `Aborted`, goes `IDLE`, then enters
`ENROLLING`/`REMOVING`. Any other non-idle state answers `ALREADY_BUSY`.

### State machine

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Identifying: Identify() / Verify()
    Idle --> Enrolling: Enroll(key)
    Idle --> Removing: Remove(pattern)
    Identifying --> Idle: Identified(key) / Verified() / Failed / Aborted
    Enrolling --> Idle: Added(key) / Failed / Aborted
    Removing --> Idle: Removed(key)…
    Identifying --> Aborting: Abort()
    Enrolling --> Aborting: Abort()
    Aborting --> Idle: Aborted()
```

The `Service` struct holds the state and the caller's bus name; `try_begin`
performs the *idle → new* transition atomically and emits `StateChanged`.
D-Bus methods only flip state and push an instruction on a channel; the
worker thread owns the camera and the face engine, and emits the result
signals when the work is done.

## Unlock sequence

```mermaid
sequenceDiagram
    participant LS as Lock screen (lipstick)
    participant DL as Device lock (encsfa-fpd)
    participant F as faced
    participant CAM as droidcamsrc
    participant EN as faceunlock-core

    LS->>DL: authentication input active
    DL->>F: Identify()
    F-->>DL: 0 (STARTED)
    F->>F: StateChanged("FPSTATE_IDENTIFYING")
    loop while display on and not aborted
        F->>CAM: try_pull_sample(150 ms)
        CAM-->>F: NV21 640x480
        F->>F: NV21 → RGB
        F->>EN: SCRFD detect (640x640 letterbox)
        EN-->>F: largest face + 5 landmarks
        F->>EN: similarity transform + MobileFaceNet
        EN-->>F: 512-d embedding
        F->>F: cosine against the store (threshold 0.45)
    end
    F-->>DL: Identified("visage1")
    F->>F: StateChanged("FPSTATE_IDLE")
    DL->>LS: authentication succeeded
    LS->>DL: DeviceLock.Unlock()
```

Enrollment follows the same loop: each accepted sample emits
`EnrollProgressChanged(percent)`, the last step saves the store and emits
`EnrollProgressChanged(100)` then `Added(key)`.

## Recognition pipeline

```mermaid
flowchart LR
    A["NV21 640x480<br/>camera frame"] --> B["RgbImage<br/>BT.601 limited range"]
    B --> C["letterbox to 640x640<br/>(aspect kept, black padding)"]
    C --> D["SCRFD-500M<br/>9 heads, strides 8/16/32"]
    D --> E["decode + NMS<br/>(score 0.6, IoU 0.4)"]
    E --> F["largest face bbox + 5 landmarks"]
    F --> G["Umeyama similarity transform<br/>template → landmarks"]
    G --> H["bilinear warp to 112x112<br/>(pixel-127.5)/127.5 RGB"]
    H --> I["MobileFaceNet w600k_mbf"]
    I --> J["L2-normalised 512-d embedding"]
    J --> K["max cosine over stored vectors<br/>≥ 0.45 → match"]
```

### Core modules (`core-rs/`)

| Module | Role |
|---|---|
| `image.rs` | `RgbImage`, NV21 → RGB (BT.601), bilinear resize, PPM reader/writer, NCHW blob packing |
| `detect.rs` | SCRFD-500M on tract: letterbox, anchor grid, `distance2bbox`/`distance2kps`, NMS |
| `align.rs` | 2D similarity transform (Umeyama) and bilinear warp to the 112x112 ArcFace template |
| `embed.rs` | MobileFaceNet on tract, L2 normalisation, cosine |
| `store.rs` | JSON template store: keys, vectors, threshold, glob remove, best-match and best-overall lookup |
| `engine.rs` | `FaceEngine`: detect, analyze, largest-face shortcut |

### Why tract, and the in-memory detector patch

`tract-onnx` is a pure-Rust ONNX runtime: no C library to cross-compile, one
static binary with `libc` only. Two model quirks need a workaround; both are
checked against `onnxruntime` on the same inputs:

1. **SCRFD needs a static input shape.** The daemon pins the loaded model to
   1x3x640x640; with a dynamic input the tract graph gave wrong box rows.
2. **`Resize` (opset 11, `sizes` input) is a no-op in tract 0.21**, so every
   head output was garbage. `core-rs/src/onnx_patch.rs` rewrites the upstream
   `det_500m.onnx` in memory at load time: each of the two nearest 2x
   upsamplers becomes an equivalent `ConvTranspose` (per-channel 2x2 ones
   kernel, stride 2, group 16) plus a matching initializer. Only the handful
   of protobuf fields involved are re-encoded; the rest of the model bytes are
   copied through. After the patch the tract outputs match `onnxruntime` to
   1e-6 on all nine heads, and identical detections to a previously converted
   copy.

The embedding model (`w600k_mbf.onnx`) needs no conversion.

### Model download (`faced/src/models.rs`)

Because InsightFace licenses the weights for non-commercial research only,
the package ships none: root-only
`/var/lib/sailfish-faceunlock/models/` is filled on demand from the Visage
page (`FetchModels`) or `faced --fetch-models`. The daemon runs the system
`curl` on the upstream `buffalo_s.zip` (~127 MB, progress from the growing
file size), then a minimal ZIP reader (stored/deflate entries, `flate2` for
the raw deflate stream) writes `det_500m.onnx` and `w600k_mbf.onnx` through a
temporary file. No TLS or archive library is linked into `faced`.

### Camera capture without link-time GStreamer

`faced` loads `libgstreamer-1.0.so.0` and `libgstapp-1.0.so.0` with `dlopen`
(`libloading`), resolves 14 symbols and runs:

```
droidcamsrc mode=2 camera-device=1 name=cam \
  cam.vfsrc ! video/x-raw,format=NV21,width=640,height=480 ! \
  appsink name=sink max-buffers=2 drop=true sync=false emit-signals=false
```

Frames are pulled with `gst_app_sink_try_pull_sample(150 ms)` and copied with
`gst_buffer_extract` (no `GstMapInfo` ABI guessing). Measured on the phone:
pipeline starts in ~0.9 s, first frame ~0.3 s later, then ~10 fps available
while the engine consumes ~1.3 fps.

### Display gate

The device lock re-arms `Identify` as soon as an attempt ends, including while
the screen is off. A camera + inference loop in that state would film a dark
pocket at 100 % CPU. Before processing frames, the worker asks MCE
(`com.nokia.mce.request.get_display_status`); while the display is `off` it
sleeps and leaves the timeout clock paused. The lock screen path resumes the
moment the screen turns on. If MCE cannot be reached the gate fails open.
`display_gate = 0` in the config disables it.

## Settings integration

Jolla's Settings app builds its pages from `/usr/share/jolla-settings/entries/*.json`.
The package registers no top-level page; instead a section *inside* the
stock device lock page is added: `/usr/libexec/sailfish-faceunlock/patch-devicelock.sh` inserts
the block `devicelock-face-section.qml` (a `Visage` section styled like the
fingerprint section, with a « Gérer les visages » button pushing
`/usr/share/jolla-settings/pages/sailfish-faceunlock/FaceUnlockPage.qml`)
before the security code section, after keeping a copy of the original file in
`/var/lib/sailfish-faceunlock/devicelock.qml.orig`. `%post` applies it (and
kills the prestarted settings process so the page list is reloaded), `%preun`
restores the original. After a Sailfish OS update that replaces
`devicelock.qml`, re-run `patch-devicelock.sh apply`.

Translations: the page and the devicelock block use `qsTr()` with English
sources; `scripts/build-translations.py` builds one `.qm` per Sailfish locale
into `/usr/share/translations/sailfish-faceunlock-<locale>.qm`, and the
`translation_catalog` field of
`/usr/share/jolla-settings/entries/sailfish-faceunlock.json` makes the
Settings app load that catalogue (the file has no page entries on purpose).

The page talks to the daemon with Nemo.DBus (`DBusInterface`): Nemo.DBus
introspects the service to discover signals (hence the `#[zbus(signal)]`
declarations) and maps signal names to QML functions named after them with a
lower-case first letter (`EnrollProgressChanged` → `enrollProgressChanged`).

## Storage and security

- Models: `/var/lib/sailfish-faceunlock/models/{det_500m.onnx,w600k_mbf.onnx}`,
  downloaded on demand (see above).
- Templates: `/var/lib/sailfish-faceunlock/faces.json`, written atomically with
  mode 0600 by root. Each face stores its enrolment samples and their centroid
  as L2-normalised 512-d vectors (float32).
- Embeddings are not reversible pictures, but they are biometric data; the
  file is never world-readable.
- No liveness detection in this version (see README "Limits").
- The daemon runs as root because the bus name policy (`sailfish-fpd`'s
  `/etc/dbus-1/system.d/org.sailfishos.fingerprint1.conf`) only allows root to
  own it, and because MCE queries and camera access are simple that way.
  D-Bus sends from other users are limited to the interface by that policy.

## Repository layout

```
core-rs/      faceunlock-core library + examples/probe.rs
faced/        the daemon: main.rs (CLI), daemon.rs (D-Bus + worker),
              camera.rs (GStreamer FFI), models.rs (model download/ZIP),
              config.rs
models/       det_500m.onnx, w600k_mbf.onnx (upstream InsightFace, not versioned;
              scripts/fetch-models.sh fills it for tests)
settings/     FaceUnlockPage.qml, devicelock-face-section.qml, entries json
translations/ translations.json, ts/, qm/ (compiled catalogues are versioned)
rpm/          spec, systemd unit, default config, switch script
scripts/      build-rust.sh, build-rpm.sh, build-translations.py,
              patch-devicelock.sh, fetch-models.sh, phone-exec.sh, phone-put.sh
.github/      workflows/build.yml (tests, RPM, GitHub release on tags)
.gitlab-ci.yml  same pipeline on GitLab
```

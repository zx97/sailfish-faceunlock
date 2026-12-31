# sailfish-faceunlock

Face unlock for Sailfish OS, plugged in where the fingerprint reader sits:
the daemon owns `org.sailfishos.fingerprint1` on the system bus, the interface
Sailfish's own device lock (`sailfish-devicelock-fpd`) is a client of.

**Face unlock and fingerprint unlock are mutually exclusive.** The bus name
`org.sailfishos.fingerprint1` has a single owner: while face unlock is active,
`sailfish-fpd.service` (the stock fingerprint daemon) is stopped and masked
and the fingerprint sensor does not unlock the device. The fingerprint
templates stay stored in `sailfish-fpd`; `sailfish-faceunlock-switch
fingerprint` gives the bus name back to it and disables face unlock
(`sailfish-faceunlock-switch face` reverses it).

The stock components drive it unchanged:

- **Lock screen / device lock**: `Identify` is called when the lock screen asks
  for an authentication; the daemon looks at the front camera, matches the
  face against the enrolled templates and emits `Identified(key)`, which
  unlocks the device like a matching finger.
- **Settings → Device lock → Face**: a section added to Jolla's device lock
  page (`scripts/patch-devicelock.sh`; the stock file is backed up and
  restored on removal) with the same look as the fingerprint section and a
  "Manage faces" button opening this package's page. The page lists the
  enrolled faces (`GetAll`), enrolls a new one (`Enroll`, progress fed by
  `EnrollProgressChanged`, drawn as an animated wireframe face with a scanner
  sweep, five detection points and one dot per captured sample), renames
  (`RenameFace`, a daemon extension) and deletes (`Remove`) them. While
  enrolling it shows why nothing progresses (`EnrollHint`: face too dark, too
  bright, no face in view, picture unclear). The first 900 ms of camera
  frames are ignored until exposure settles, and a bad first frame makes the
  enrollment restart from a fresh anchor instead of stalling.
- **Settings → Device lock → Fingerprints**: Jolla's own page still drives the
  same daemon (`Enroll`, `GetAll`, `Remove`). It works, but its wording says
  "fingerprint"; the *Face* page is the one to use for faces.
- **Other apps** that request an authentication through the device lock
  (`RequestPermission`) get the same face check.

Recognition runs on the device: SCRFD-500M detects the face and its five
landmarks, a similarity transform aligns the crop to the ArcFace template,
MobileFaceNet (`w600k_mbf`) produces a 512-d embedding, and templates are
compared by cosine similarity. Frames come from the front camera through
GStreamer's `droidcamsrc` element. Nothing leaves the phone.

The two model files come from InsightFace (`buffalo_s`, non-commercial
research licence) and are not bundled: the Face page downloads them from
the upstream release on first use.

## Requirements

- Jolla Phone (2026), Sailfish OS 5.2, aarch64 (`gstreamer1.0-droid`,
  `sailfish-fpd` and `sailfish-devicelock-fpd` are already on the phone).
- A security code set on the device (the device lock fallback).

## Install

Download `sailfish-faceunlock-<version>-1.aarch64.rpm` from the
[GitHub releases](https://github.com/zx97/sailfish-faceunlock/releases) or
the [GitLab releases](https://gitlab.com/zx97/sailfish-faceunlock/-/releases),
copy it to the phone, then, as root on the phone:

```sh
devel-su rpm -Uvh sailfish-faceunlock-0.1.0-1.aarch64.rpm
```

`%post` stops and masks `sailfish-fpd.service` (the stock fingerprint daemon),
then enables and starts `sailfish-faced.service`, which takes over the bus
name `org.sailfishos.fingerprint1` and adds the *Face* section to Settings.

Only one of the two unlock methods is active at a time; switch with:

```sh
devel-su sailfish-faceunlock-switch fingerprint
devel-su sailfish-faceunlock-switch face
devel-su sailfish-faceunlock-switch status
```

Removing the package (`rpm -e sailfish-faceunlock`) unmasks and restarts
`sailfish-fpd.service` and drops the face templates. Fingerprint templates
stay with `sailfish-fpd`; Sailfish's settings list follows whichever daemon
owns the bus name, so the fingerprints reappear with the switch back.

## First run

The button labels below are the English UI strings; they follow the device
language.

1. Unlock the phone with the security code and keep the display on.
2. Open *Settings → Device lock → Face → Manage faces*. The page says
   the recognition models are missing, shows their source and licence; tap
   *Download the models* and wait for the ~127 MB download (progress bar).
3. Tap *Add a face* and look at the front camera in decent light;
   the wireframe face, capture points and sample dots fill in (five samples,
   2-3 s).
4. Lock the phone, wake the screen (power button) and look at the camera: the
   device unlocks without touching it.

If another application holds the camera (`jolla-camera`), no frames are
available and the security code remains the fallback.

## Configuration

`/etc/sailfish-faceunlock.conf`:

| Key | Default | Meaning |
|---|---|---|
| `camera_device` | `1` | droidcamsrc index, 1 is the front camera |
| `width`, `height` | `640`, `480` | viewfinder resolution |
| `model_dir` | `/var/lib/sailfish-faceunlock/models` | the two ONNX models |
| `store_path` | `/var/lib/sailfish-faceunlock/faces.json` | template store, root-only 0600 |
| `threshold` | `0` | cosine threshold, 0 keeps the store's own value (0.45) |
| `enroll_samples` | `5` | face samples per enrolment |
| `identify_timeout_secs`, `enroll_timeout_secs` | `25`, `40` | active window while the display is on; 0 waits for the device lock to abort |
| `detection_score` | `0.6` | detector confidence threshold |
| `min_face_px` | `70` | minimum face width in camera pixels |
| `display_gate` | `1` | only look at the camera while the display is on (asked to MCE) |

`devel-su systemctl restart sailfish-faced.service` after an edit.

## Command line

```sh
faced --daemon [--config PATH] [--fake-camera img.ppm] [--store PATH] [--timeout SECS]
faced --camera-test out.ppm [--device 1] [--size 640x480] [--frames 30]
faced --fetch-models [--model-dir DIR]
faced --enroll-image img.ppm key [--store PATH] [--model-dir DIR]
faced --match-image img.ppm [--store PATH] [--model-dir DIR]
```

## Limits

- 2D face unlock can be fooled by a photo: there is no liveness detection
  yet. The hook for one is in `faced` before `Identified` is emitted.
- Face unlock only runs while the display is on (see `display_gate`): with
  the screen off the device lock keeps `Identify` armed, and running the
  camera then would only drain the battery. Waking the screen from a face is
  not implemented.
- One daemon owns `org.sailfishos.fingerprint1`: face and fingerprint do not
  work at the same time; the switch command moves the bus name.
- Threshold: cosine 0.45. On the Jolla Phone the owner scores 0.57-0.62 on
  the lock screen and other people 0.14-0.26; a rejected face logs its best
  cosine (`no match: best 0.259 for "visage1"`), so the value can be tuned
  with `threshold =` in the configuration.
- Engine speed: about 0.2-0.7 s per detect+embed round on the phone.

## Licence and models

The project (core, daemon, settings page, scripts, translations) is
© 2026 Manuel FLURY and released under the MIT licence (see `LICENSE`).

The two ONNX models come from InsightFace's `buffalo_s` release, which
InsightFace publishes for non-commercial research use only. They are not part
of this repository nor of the packages: the phone downloads them from the
upstream release on demand (`faced --fetch-models` does the same from a
shell), and the detector is patched in memory at load time, so no converted
copy is redistributed. For commercial use, contact
recognition-oss-pack@insightface.ai.

## Translations

The UI strings are English `qsTr()` sources translated in
`translations/translations.json` and compiled to Qt catalogues
(`/usr/share/translations/sailfish-faceunlock-<locale>.qm`) with
`scripts/build-translations.py`. Covered locales: bg ca cs da de el es es_ES
et fi fr hi hu it ja ko lt lv nb nl nl_BE pl pt pt_BR ro ru sk sl sv tr uk vi
zh_CN zh_HK zh_TW; `bn_IN gu kn ml mr pa ta te tt` fall back to English —
their entries are one JSON object each in `translations/translations.json`.

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md): components, D-Bus API, state machine,
  recognition pipeline, storage, model download.
- [BUILDING.md](BUILDING.md): host tests, cross-build, RPM, translation
  build, model fetch for tests.

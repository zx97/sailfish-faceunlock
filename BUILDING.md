# Building

Three steps: host tests, aarch64 cross-build of the binary, RPM packaging.

## 1. Host tests

```sh
cargo test                      # unit tests and model smoke tests, no network
cargo build --release
```

Requirements: Rust 1.82+ (2021 edition, `OnceLock`). `cargo test` covers the
image conversions, the similarity transform, the store, the NMS, the ONNX
patch helpers and the ZIP helpers. The model tests run when the models are
present in `models/` (see section 2) and only check the absent-model case
otherwise.

Integration checks against the real models, on the host:

```sh
# detector + embedding on two images, similarity matrix
cargo run --release -p faceunlock-core --example probe -- \
    models/det_500m.onnx models/w600k_mbf.onnx a.ppm b.ppm

# enroll from one image, identify another
./target/release/faced --enroll-image a.ppm visage1 --store /tmp/faces.json --model-dir models
./target/release/faced --match-image b.ppm --store /tmp/faces.json --model-dir models
```

Two photos of the same person give a cosine around 0.98; two different people
around 0.0.

## 2. Models

The ONNX files are not in the repository (InsightFace licence). On the host,
for tests:

```sh
scripts/fetch-models.sh     # downloads det_500m.onnx + w600k_mbf.onnx into models/
```

On the phone the Visage page (or `faced --fetch-models`) downloads the same
two files; the upstream detector is patched in memory at load time
(`core-rs/src/onnx_patch.rs`), so no converted file is needed anywhere.

## 3. Cross-build for the phone (aarch64)

```sh
scripts/build-rust.sh aarch64
# -> target/aarch64-unknown-linux-gnu/release/faced (libc/libm/libgcc_s only)
```

Runs in `debian:12-slim` with rustup and `gcc-aarch64-linux-gnu`. Debian 12's
glibc (2.36) is older than Sailfish 5.2's (2.41). The crate registry is kept
in `.cargo-home/` and the build cache in `target/`. Nothing from GStreamer, Qt
or the Sailfish sysroot is needed at build time: the binary dlopen()s
GStreamer at run time.

Link dependencies:

```sh
aarch64-linux-gnu-readelf -d target/aarch64-unknown-linux-gnu/release/faced | grep NEEDED
```

## 4. Translations

The compiled catalogues in `translations/qm/` are part of the repository and
go into the RPM as they are. After editing the UI strings or
`translations/translations.json`:

```sh
scripts/build-translations.py
```

It checks that every `qsTr()` string in the QML files has a translation for
each language, writes `.ts` files under `translations/ts/` and runs `lrelease`
(`LRELEASE=...`, default `dev-run /usr/lib64/qt6/bin/lrelease-qt6` from the
`dev` distrobox container).

## 5. RPM

```sh
scripts/build-rpm.sh
# -> sailfish-faceunlock-0.1.0-1.aarch64.rpm (~5.5 MB, no model files)
```

The payload is prebuilt (binary, Settings page and section, systemd unit,
config, switch script, catalogues, patch script), so the script only runs
`rpmbuild` inside a container. `SFOS_SDK_IMAGE` selects the image (default
`ghcr.io/r1tschy/sailfishos-platform-sdk:5.1.0.11-aarch64`, needs `--user
root` under rootless podman). The spec builds with any rpmbuild:

```sh
rpmbuild -bb --target aarch64 --define "_topdir $PWD/_rpmbuild" rpm/sailfish-faceunlock.spec
```

with the payload laid out as the spec's `%install` expects (see
`scripts/build-rpm.sh`).

## 6. Packages in CI

- GitHub Actions: `.github/workflows/build.yml` runs the tests, cross-builds
  `faced`, builds the RPM on Ubuntu (rustup aarch64 target, `rpm` package)
  and, for a `v*` tag, creates a GitHub release with the `.rpm` attached.
  Branch pushes keep the RPM as workflow artifact.
- GitLab CI: `.gitlab-ci.yml` does the same steps in a `rust:bookworm` image
  and creates a GitLab release with the `.rpm` link on tags.

The RPM never contains the InsightFace models; the device downloads them from
the upstream release from the Visage page.

## 7. Deploy by hand

```sh
scp -C sailfish-faceunlock-0.1.0-1.aarch64.rpm phone:/home/defaultuser/
# on the phone, as root:
rpm -Uvh /home/defaultuser/sailfish-faceunlock-0.1.0-1.aarch64.rpm
```

Fast iteration on one file (daemon already installed):

```sh
scripts/build-rust.sh aarch64
SFOS_MODE=0755 scripts/phone-put.sh target/aarch64-unknown-linux-gnu/release/faced /usr/bin/faced
devel-su systemctl restart sailfish-faced.service
```

`scripts/phone-exec.sh '<command>'` runs one command as root over SSH (the
sudo password is read from `${SFOS_DEVEL_SU:-~/.config/sfos-devel-su}`).
`scripts/phone-put.sh` copies atomically: file beside the target as
`defaultuser`, then `mv` as root. `SFOS_HOST` selects the SSH alias
(default `phone`).

## 8. Check on the phone

```sh
# camera only
faced --camera-test /dev/shm/cam.ppm --device 1 --size 640x480 --frames 30

# engine on a still frame (no daemon needed)
faced --fetch-models --model-dir /path/models
faced --enroll-image /path/img.ppm visage1 --model-dir /path/models --store /path/faces.json
faced --match-image /path/img.ppm --model-dir /path/models --store /path/faces.json

# daemon without a camera, replaying a PPM (integration test of the D-Bus side)
faced --daemon --fake-camera /path/img.ppm --model-dir /path/models \
      --store /path/faces.json --timeout 0
```

With the daemon running:

```sh
dbus-send --system --print-reply --dest=org.sailfishos.fingerprint1 \
    /org/sailfishos/fingerprint1 org.sailfishos.fingerprint1.GetState
dbus-send --system --print-reply --dest=org.sailfishos.fingerprint1 \
    /org/sailfishos/fingerprint1 org.sailfishos.fingerprint1.GetAll
journalctl -b | grep faced          # as root
```

To drive the lock screen from a shell (as root): turn the display on with
`busctl call com.nokia.mce /com/nokia/mce/request com.nokia.mce.request
req_display_state_on` and lock with `req_tklock_mode_change s locked`. This
needs a clear proximity sensor (not covered).

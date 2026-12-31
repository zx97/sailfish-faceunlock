%global _missing_build_ids_terminate_build 0
%global debug_package %{nil}

Name:       sailfish-faceunlock
Version:    0.1.0
Release:    1
Summary:    Face unlock for Sailfish OS (org.sailfishos.fingerprint1 daemon)
License:    MIT
URL:        https://example.org/sailfish-faceunlock
Source0:    %{name}-%{version}.tar.bz2

# The device lock daemon (sailfish-devicelock-fpd) is the client. The D-Bus
# policy that lets root own org.sailfishos.fingerprint1 ships in sailfish-fpd,
# which stays installed so fingerprint unlock comes back on removal.
Requires:   sailfish-fpd
Requires:   sailfish-devicelock-fpd
Requires:   gstreamer1.0-droid

%description
Face unlock for Sailfish OS, integrated the way the fingerprint sensor is:
a daemon owns org.sailfishos.fingerprint1 on the system bus, so the stock
device lock, lock screen and fingerprint enrollment pages drive it.

Recognition runs locally: SCRFD-500M detects the face, MobileFaceNet produces
an ArcFace embedding, and the template matching happens on the device.
Frames come from the front camera through GStreamer's droidcamsrc.

The two ONNX model files come from InsightFace (buffalo_s) and are licensed
for non-commercial research use only, so they are not shipped in this
package: the Visage settings page (or "faced --fetch-models") downloads them
from https://github.com/deepinsight/insightface/releases/tag/v0.7 on first
use.

%prep
%setup -q

%build
# The payload is prebuilt: the aarch64 binary is cross-compiled on the build
# host (scripts/build-rust.sh aarch64) and the rest is configuration.

%install
rm -rf %{buildroot}
install -D -m 0755 faced %{buildroot}%{_bindir}/faced
install -D -m 0644 sailfish-faceunlock.conf %{buildroot}%{_sysconfdir}/sailfish-faceunlock.conf
install -D -m 0644 sailfish-faced.service %{buildroot}/usr/lib/systemd/system/sailfish-faced.service
install -D -m 0755 sailfish-faceunlock-switch %{buildroot}%{_bindir}/sailfish-faceunlock-switch
install -D -m 0644 settings/FaceUnlockPage.qml %{buildroot}/usr/share/jolla-settings/pages/sailfish-faceunlock/FaceUnlockPage.qml
install -D -m 0644 settings/devicelock-face-section.qml %{buildroot}%{_datadir}/sailfish-faceunlock/devicelock-face-section.qml
install -D -m 0644 settings/entries-sailfish-faceunlock.json %{buildroot}/usr/share/jolla-settings/entries/sailfish-faceunlock.json
mkdir -p %{buildroot}%{_datadir}/translations
install -m 0644 qm/*.qm %{buildroot}%{_datadir}/translations/
install -D -m 0755 patch-devicelock.sh %{buildroot}/usr/libexec/sailfish-faceunlock/patch-devicelock.sh

%post
# Older packages shipped the models in /usr/share; point the config to the
# per-device model directory that the downloader fills.
if [ -f %{_sysconfdir}/sailfish-faceunlock.conf ]; then
    sed -i 's|^model_dir = /usr/share/sailfish-faceunlock/models$|model_dir = /var/lib/sailfish-faceunlock/models|' %{_sysconfdir}/sailfish-faceunlock.conf || :
fi
if [ $1 -eq 1 ]; then
    # First install: take over org.sailfishos.fingerprint1 from sailfish-fpd.
    systemctl stop sailfish-fpd.service >/dev/null 2>&1 || :
    systemctl mask sailfish-fpd.service >/dev/null 2>&1 || :
fi
systemctl daemon-reload >/dev/null 2>&1 || :
systemctl enable sailfish-faced.service >/dev/null 2>&1 || :
systemctl restart sailfish-faced.service >/dev/null 2>&1 || :
# Add the "Visage" section to Jolla's Device lock page (keeps a backup).
/usr/libexec/sailfish-faceunlock/patch-devicelock.sh apply >/dev/null 2>&1 || :
# Settings keeps its page list in memory; restart it so the section shows up.
pkill -x jolla-settings >/dev/null 2>&1 || :

%preun
if [ $1 -eq 0 ]; then
    /usr/libexec/sailfish-faceunlock/patch-devicelock.sh revert >/dev/null 2>&1 || :
    pkill -x jolla-settings >/dev/null 2>&1 || :
    systemctl stop sailfish-faced.service >/dev/null 2>&1 || :
    systemctl disable sailfish-faced.service >/dev/null 2>&1 || :
    systemctl unmask sailfish-fpd.service >/dev/null 2>&1 || :
    systemctl daemon-reload >/dev/null 2>&1 || :
fi

%postun
if [ $1 -eq 0 ]; then
    # Removing the package gives the bus name back to the fingerprint daemon.
    systemctl start sailfish-fpd.service >/dev/null 2>&1 || :
    rm -rf /var/lib/sailfish-faceunlock
fi

%files
%defattr(-,root,root,-)
%{_bindir}/faced
%{_bindir}/sailfish-faceunlock-switch
%config(noreplace) %{_sysconfdir}/sailfish-faceunlock.conf
/usr/lib/systemd/system/sailfish-faced.service
/usr/share/jolla-settings/pages/sailfish-faceunlock/FaceUnlockPage.qml
/usr/share/sailfish-faceunlock/devicelock-face-section.qml
/usr/libexec/sailfish-faceunlock/patch-devicelock.sh
/usr/share/jolla-settings/entries/sailfish-faceunlock.json
%{_datadir}/translations/sailfish-faceunlock-*.qm

%changelog
* Wed Dec 30 2026 Manuel FLURY <zx97@users.noreply.github.com> 0.1.0-1
- First release: face unlock daemon, SCRFD-500M + MobileFaceNet engine.

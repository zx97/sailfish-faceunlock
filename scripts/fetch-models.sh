#!/bin/sh
# Fetch the two ONNX models the daemon needs (for host tests or a local build).
#
#   scripts/fetch-models.sh
#
# On the phone the settings page (or `faced --fetch-models`) downloads them
# directly; this script is the host-side equivalent.
#
# Source: InsightFace `buffalo_s` release. The model weights are published
# for non-commercial research use only and are not part of this repository.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
mkdir -p models

work=$(mktemp -d -p /dev/shm)
chmod 700 "$work"
trap 'rm -rf "$work"' EXIT INT TERM

echo "downloading InsightFace buffalo_s..."
curl -sSL -o "$work/buffalo_s.zip" \
    https://github.com/deepinsight/insightface/releases/download/v0.7/buffalo_s.zip
unzip -o -q "$work/buffalo_s.zip" det_500m.onnx w600k_mbf.onnx -d "$work"
cp "$work/det_500m.onnx" "$work/w600k_mbf.onnx" models/
ls -l models/*.onnx

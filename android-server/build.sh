#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ANDROID_SDK="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
ANDROID_JAR="${ANDROID_SDK}/platforms/android-35/android.jar"
D8="${ANDROID_SDK}/build-tools/35.0.0/d8"

if [[ ! -f "$ANDROID_JAR" ]]; then
  echo "Error: android.jar not found at $ANDROID_JAR" >&2
  exit 1
fi
if [[ ! -x "$D8" ]]; then
  echo "Error: d8 not found at $D8" >&2
  exit 1
fi

BUILD_DIR="$SCRIPT_DIR/build"
CLASSES_DIR="$BUILD_DIR/classes"
rm -rf "$BUILD_DIR"
mkdir -p "$CLASSES_DIR"

echo "Compiling Java sources..."
javac -source 1.8 -target 1.8 \
  -bootclasspath "$ANDROID_JAR" \
  -d "$CLASSES_DIR" \
  "$SCRIPT_DIR"/src/com/mirroring/server/*.java

echo "Packaging DEX..."
"$D8" --min-api 26 --output "$BUILD_DIR" $(find "$CLASSES_DIR" -name '*.class')
mv "$BUILD_DIR/classes.dex" "$BUILD_DIR/mirroring-server.dex"

echo "Built: $BUILD_DIR/mirroring-server.dex"

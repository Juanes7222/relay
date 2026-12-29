#!/usr/bin/env bash
# Run under Linux with MinGW-w64 (GCC 13 win32), NASM, make, curl, tar, xz and gzip.
set -euo pipefail
out=$(cd "$(dirname "$0")" && pwd)
archive=ffmpeg-8.1.4.tar.xz
hash=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
if [[ -f "$out/$archive" ]]; then
    cp "$out/$archive" .
else
    curl -fsSLO "https://ffmpeg.org/releases/$archive"
fi
echo "$hash  $archive" | sha256sum --check
tar -xf "$archive"
cd ffmpeg-8.1.4
./configure \
    --enable-cross-compile \
    --target-os=mingw32 \
    --arch=x86_64 \
    --cross-prefix=x86_64-w64-mingw32- \
    --cc=x86_64-w64-mingw32-gcc-win32 \
    --disable-autodetect \
    --disable-network \
    --disable-everything \
    --disable-doc \
    --disable-debug \
    --disable-ffplay \
    --disable-ffprobe \
    --disable-avdevice \
    --disable-hwaccels \
    --disable-d3d11va \
    --disable-d3d12va \
    --disable-dxva2 \
    --disable-mediafoundation \
    --disable-schannel \
    --enable-small \
    --enable-ffmpeg \
    --enable-protocol=fd,pipe \
    --enable-demuxer=mov,matroska \
    --enable-decoder=h264,hevc,mpeg4,vp8,vp9,mjpeg,prores \
    --enable-parser=h264,hevc,mpeg4video,vp8,vp9,mjpeg \
    --enable-filter=scale,fps,format,transpose,hflip,vflip,rotate \
    --enable-encoder=pam \
    --enable-muxer=image2pipe \
    --extra-ldflags=-Wl,--no-insert-timestamp
make -j"${JOBS:-8}" ffmpeg.exe
gzip -n -9 -c ffmpeg.exe > "$out/ffmpeg-windows-x86_64.exe.gz"
sha256sum ffmpeg.exe "$out/ffmpeg-windows-x86_64.exe.gz"

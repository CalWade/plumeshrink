"""Build the macOS 13 media tools for the requested architecture from pinned sources."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
from contextlib import contextmanager

PROJECT = Path(__file__).resolve().parents[1]
CARGO = PROJECT / "src-tauri"
LOCK = json.loads((PROJECT / "scripts/media-sources.json").read_text())
TOOLS = {"jpeg-xl": ("cjxl", "djxl"), "libavif": ("avifenc", "avifdec"), "ffmpeg": ("ffmpeg", "ffprobe")}
MIN_OS = "13.0"


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@contextmanager
def locked(path):
    with path.open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def unpack(package, cache, source):
    entry = LOCK[package]
    archive = cache / package
    with locked(cache / (package + ".lock")):
        if not archive.is_file() or sha256(archive) != entry["sha256"]:
            part = archive.with_suffix(".download")
            subprocess.run(["curl", "--fail", "--location", "--retry", "3", "--output", part, entry["url"]], check=True)
            if sha256(part) != entry["sha256"]:
                raise ValueError(f"Checksum mismatch for {package}")
            part.replace(archive)
    source_id = source / ".plume-source"
    if source_id.is_file() and source_id.read_text() == entry["sha256"]:
        return
    if source.exists():
        shutil.rmtree(source)
    scratch = source.with_suffix(".unpacking")
    shutil.rmtree(scratch, ignore_errors=True)
    scratch.mkdir()
    with tarfile.open(archive) as tar:
        tar.extractall(scratch, filter="data")
    children = list(scratch.iterdir())
    if len(children) != 1 or not children[0].is_dir():
        raise ValueError(f"Unexpected archive layout for {package}")
    children[0].rename(source)
    source_id.write_text(entry["sha256"])
    scratch.rmdir()


class Build:
    def __init__(self, arch):
        self.arch = arch
        self.recipe = hashlib.sha256(Path(__file__).read_bytes() + json.dumps(LOCK, sort_keys=True).encode()).hexdigest()
        self.cache = CARGO / "target/engine-sources"
        self.work = CARGO / "target" / ("engines-" + arch)
        self.prefix = self.work / "prefix"
        self.sdk = subprocess.check_output(["xcrun", "--sdk", "macosx", "--show-sdk-path"], text=True).strip()
        self.flags = f"-arch {arch} -mmacosx-version-min={MIN_OS} -isysroot {self.sdk}"
        self.jobs = str(min(os.cpu_count() or 4, 8))
        self.env = dict(os.environ, CC="/usr/bin/clang", CXX="/usr/bin/clang++",
                        MACOSX_DEPLOYMENT_TARGET=MIN_OS, SDKROOT=self.sdk,
                        CFLAGS=self.flags, CXXFLAGS=self.flags, LDFLAGS=self.flags,
                        PKG_CONFIG_PATH="", PKG_CONFIG_LIBDIR=str(self.prefix / "lib/pkgconfig"))
        self.cache.mkdir(parents=True, exist_ok=True)

    def prepare(self):
        # Ninja also relies on upstream archive mtimes. A changed recipe needs fresh objects and headers.
        stamp = self.work / ".recipe"
        if not stamp.is_file() or stamp.read_text() != self.recipe:
            if self.work.exists():
                shutil.rmtree(self.work)
            self.prefix.mkdir(parents=True)
            stamp.write_text(self.recipe)
        for package in LOCK:
            print(f"Preparing {package} for {self.arch}", flush=True)
            self.build(package)
        self.bundle()

    def run(self, args, cwd=None):
        subprocess.run(list(map(str, args)), env=self.env, cwd=cwd, check=True)

    def cmake(self, src, obj, extra):
        # Do not link the distributable tools to libraries installed on the build machine.
        flags = ["-DCMAKE_BUILD_TYPE=Release", "-DBUILD_SHARED_LIBS=OFF", "-DBUILD_TESTING=OFF",
                 "-DCMAKE_POLICY_VERSION_MINIMUM=3.10", f"-DCMAKE_INSTALL_PREFIX={self.prefix}",
                 f"-DCMAKE_PREFIX_PATH={self.prefix}", f"-DCMAKE_OSX_DEPLOYMENT_TARGET={MIN_OS}",
                 f"-DCMAKE_OSX_ARCHITECTURES={self.arch}", f"-DCMAKE_OSX_SYSROOT={self.sdk}",
                 "-DCMAKE_IGNORE_PREFIX_PATH=/opt/homebrew;/usr/local", "-DCMAKE_INSTALL_LIBDIR=lib"]
        if self.arch != platform.machine():
            flags += ["-DCMAKE_SYSTEM_NAME=Darwin", f"-DCMAKE_SYSTEM_PROCESSOR={self.arch}"]
        self.run(["cmake", "-S", src, "-B", obj, "-G", "Ninja", *flags, *extra])
        self.run(["cmake", "--build", obj, "--parallel", self.jobs])
        self.run(["cmake", "--install", obj])

    def build(self, package):
        p = self.prefix
        src = self.work / ("src-" + package)
        obj = self.work / ("build-" + package)
        stamp = self.work / ("done-" + package)
        if stamp.is_file() and stamp.read_text() == self.recipe:
            return
        unpack(package, self.cache, src)
        obj.mkdir(exist_ok=True)
        options = {
            "libpng": ["-DPNG_SHARED=OFF", "-DPNG_FRAMEWORK=OFF", "-DPNG_TESTS=OFF", "-DPNG_TOOLS=OFF"],
            "jpeg-turbo": ["-DENABLE_SHARED=OFF", "-DWITH_TURBOJPEG=OFF", "-DWITH_TOOLS=OFF", "-DWITH_TESTS=OFF"],
            "brotli": ["-DBROTLI_DISABLE_TESTS=ON"],
            "highway": ["-DHWY_ENABLE_TESTS=OFF", "-DHWY_ENABLE_EXAMPLES=OFF", "-DHWY_ENABLE_CONTRIB=OFF"],
            "aom": ["-DENABLE_TESTS=OFF", "-DENABLE_DOCS=OFF", "-DENABLE_EXAMPLES=OFF", "-DENABLE_TOOLS=OFF"],
            "opus": ["-DOPUS_BUILD_TESTING=OFF", "-DOPUS_BUILD_PROGRAMS=OFF"],
            "svt-av1": ["-DBUILD_APPS=OFF", "-DBUILD_TESTING=OFF"],
            "jpeg-xl": [f"-DPNG_LIBRARY_RELEASE={p}/lib/libpng16.a", "-DJPEGXL_FORCE_SYSTEM_BROTLI=ON", "-DJPEGXL_FORCE_SYSTEM_HWY=ON",
                        "-DJPEGXL_FORCE_SYSTEM_LCMS2=ON", "-DJPEGXL_ENABLE_SKCMS=OFF", "-DJPEGXL_ENABLE_SJPEG=OFF",
                        "-DJPEGXL_ENABLE_OPENEXR=OFF", "-DJPEGXL_ENABLE_JPEGLI=OFF", "-DJPEGXL_ENABLE_JNI=OFF",
                        "-DJPEGXL_ENABLE_MANPAGES=OFF", "-DJPEGXL_ENABLE_EXAMPLES=OFF", "-DJPEGXL_ENABLE_BENCHMARK=OFF",
                        "-DCMAKE_DISABLE_FIND_PACKAGE_GIF=ON", "-DCMAKE_DISABLE_FIND_PACKAGE_WebP=ON"],
            "libavif": ["-DAVIF_CODEC_AOM=SYSTEM", "-DAVIF_BUILD_APPS=ON", "-DAVIF_BUILD_TESTS=OFF",
                        "-DAVIF_LIBYUV=OFF", "-DAVIF_LIBSHARPYUV=OFF", "-DAVIF_ENABLE_JPEG_GAIN_MAP_CONVERSION=OFF",
                        "-DAVIF_ENABLE_COMPLIANCE_WARDEN=OFF", "-DAVIF_BUILD_MAN_PAGES=OFF"],
        }
        if package in options:
            self.cmake(src, obj, options[package])
        elif package == "little-cms2":
            self.run([src / "configure", "--prefix=" + str(p), "--host=" + self.arch + "-apple-darwin",
                      "--disable-shared", "--enable-static", "--without-jpeg", "--without-tiff"], obj)
            self.run(["make", "-j" + self.jobs], obj)
            self.run(["make", "install"], obj)
        elif package == "ffmpeg":
            args = [src / "configure", "--prefix=" + str(p), "--disable-shared", "--enable-static",
                    "--disable-network", "--disable-autodetect", "--disable-doc", "--disable-debug", "--disable-ffplay",
                    "--enable-videotoolbox", "--enable-audiotoolbox", "--enable-libsvtav1", "--enable-libopus",
                    "--enable-libaom", "--enable-zlib", "--disable-devices", "--enable-indev=lavfi",
                    "--disable-encoders", "--enable-encoder=ffv1,libsvtav1,hevc_videotoolbox,libopus,rawvideo,pcm_s16le,wrapped_avframe,png,mjpeg,gif,prores_ks,h264_videotoolbox,aac",
                    "--pkg-config-flags=--static", "--cc=/usr/bin/clang", "--cxx=/usr/bin/clang++",
                    "--extra-cflags=" + self.flags + " -I" + str(p / "include"),
                    "--extra-ldflags=" + self.flags + " -L" + str(p / "lib"), "--extra-libs=-lc++",
                    "--arch=" + ("aarch64" if self.arch == "arm64" else "x86_64"), "--target-os=darwin"]
            if self.arch != platform.machine():
                args.append("--enable-cross-compile")
            self.run(args, obj)
            self.run(["make", "-j" + self.jobs], obj)
            self.run(["make", "install"], obj)
        stamp.write_text(self.recipe)

    def bundle(self):
        bundle = self.work / "bundle"
        if (bundle / ".recipe").is_file() and (bundle / ".recipe").read_text() == self.recipe:
            return
        scratch = self.work / "bundle.next"
        shutil.rmtree(scratch, ignore_errors=True)
        binaries = scratch / "bin"
        binaries.mkdir(parents=True)
        for names in TOOLS.values():
            for name in names:
                exe = binaries / name
                shutil.copy2(self.prefix / "bin" / name, exe)
                self.run(["strip", "-x", exe])
                self.run(["codesign", "--force", "--sign", "-", exe])
                links = subprocess.check_output(["otool", "-L", exe], text=True)
                for line in links.splitlines()[1:]:
                    if not line.strip().startswith(("/System/Library/", "/usr/lib/")):
                        raise ValueError(f"{name} depends on an external library: {line}")
        perl = self.work / "src-exiftool"
        shutil.copytree(perl / "lib", binaries / "lib")
        script = binaries / "exiftool"
        body = (perl / "exiftool").read_bytes().split(b"\n", 1)[1]
        script.write_bytes(b"#!/usr/bin/perl\n" + body)
        script.chmod(0o755)
        for package in LOCK:
            src = self.work / ("src-" + package)
            out = scratch / "licenses" / package
            out.mkdir(parents=True)
            for pat in ("LICENSE*", "COPYING*", "COPYRIGHT*", "PATENTS*", "README.ijg"):
                for license_file in src.glob(pat):
                    if license_file.is_file():
                        shutil.copy2(license_file, out)
            if package == "exiftool":
                shutil.copy2(src / "README", out / "README")
        shutil.copy2(PROJECT / "scripts/media-sources.json", scratch / "sources.json")
        (scratch / ".recipe").write_text(self.recipe)
        if bundle.exists():
            shutil.rmtree(bundle)
        scratch.rename(bundle)
        print(f"Packaged {self.arch} macOS {MIN_OS} engines at {bundle}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), default=os.environ.get("PLUME_ARCH", platform.machine()))
    build = Build(parser.parse_args().arch)
    with locked(build.cache / (build.arch + ".build.lock")):
        build.prepare()

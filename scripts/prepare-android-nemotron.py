#!/usr/bin/env python3
"""Build an isolated CPU-only Android JNI library and stage the pinned diarization weights."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
NEMO = "20999cc921d2b14aa58708f61756a8b2e787ba20"
LLAMA = "bd4f514db14d87fded667787a7a963bfbaa98e89"
SPM = "31646a467d2051eb904e0b45de3a73e91fe1c1e3"
SPM_SHA = "b4eb17e6bea5c9380ddd79d04d01d6aa5e280be8f3e3cef1f745a80e6d9451ce"
MODEL = "Nemotron-3-Diarization.q8_0.gguf"
MODEL_REV = "f667ed73aee57d40cc39428eb768b4fd87a0a29e"
MODEL_SHA = "08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1"


def run(*args):
    subprocess.run(list(map(str, args)), check=True)


def checkout(source, revision, dest):
    run("git", "init", "-q", dest)
    run("git", "-C", dest, "fetch", "--depth", "1", str(source), revision)
    run("git", "-C", dest, "checkout", "--quiet", "--detach", "FETCH_HEAD")
    if subprocess.check_output(["git", "-C", dest, "rev-parse", "HEAD"], text=True).strip() != revision:
        raise ValueError("Unexpected source revision: " + str(dest))


def verified(url, file, checksum, local=None):
    if local:
        file = local
    else:
        run("curl", "-fsSL", "--retry", "3", "-o", file, url)
    digest = hashlib.sha256()
    with file.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != checksum:
        raise ValueError("Invalid SHA-256: " + str(file))
    return file


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source", type=Path, help="local NeMo git checkout with llama.cpp submodule")
    parser.add_argument("--sentencepiece-archive", type=Path)
    parser.add_argument("--model", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    sdk = Path(os.environ["ANDROID_HOME"])
    cmake = sdk / "cmake/3.31.6/bin/cmake"
    ndk = sdk / "ndk/28.2.13676358"
    common = ["-G", "Ninja", "-DCMAKE_MAKE_PROGRAM=" + str(cmake.with_name("ninja")),
              "-DCMAKE_TOOLCHAIN_FILE=" + str(ndk / "build/cmake/android.toolchain.cmake"),
              "-DANDROID_ABI=arm64-v8a", "-DANDROID_PLATFORM=android-26", "-DANDROID_STL=c++_static",
              "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_POSITION_INDEPENDENT_CODE=ON"]
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        work = Path(folder)
        src = work / "nemo"
        checkout(args.source or "https://github.com/NVIDIA/NeMo-Speech.cpp.git", NEMO, src)
        checkout(args.source / "llama.cpp" if args.source else "https://github.com/ggml-org/llama.cpp.git",
                 LLAMA, src / "llama.cpp")
        archive = verified(f"https://codeload.github.com/google/sentencepiece/tar.gz/{SPM}",
                           work / "spm.tar.gz", SPM_SHA, args.sentencepiece_archive)
        # Exact archive hash is pinned above.
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(work)
        spm = work / f"sentencepiece-{SPM}"
        spm_build = work / "spm-build"
        run(cmake, "-S", spm, "-B", spm_build, *common, "-DSPM_BUILD_TEST=OFF",
            "-DSPM_ENABLE_SHARED=OFF", "-DSPM_ENABLE_TCMALLOC=OFF")
        run(cmake, "--build", spm_build, "--target", "sentencepiece-static", "-j4")

        # The upstream desktop build defines both ASR libraries as SHARED. Static
        # linkage hides this independent ggml entirely from the app's ASR libraries.
        asr_cmake = src / "src/asr/CMakeLists.txt"
        source = asr_cmake.read_text()
        for target in ("nemo_speech_asr", "nemo_speech_asr_c"):
            old = f"add_library({target} SHARED "
            if source.count(old) != 1:
                raise ValueError("Unexpected upstream library definition: " + target)
            source = source.replace(old, f"add_library({target} STATIC ")
        asr_cmake.write_text(source)
        shutil.copytree(ROOT / "native/nemotron-android", src / "solflow-jni")
        with (src / "CMakeLists.txt").open("a") as file:
            file.write("\nadd_subdirectory(solflow-jni)\n")
        build = work / "native-build"
        disable = ["NEMO_SPEECH_BUILD_" + name for name in
                   ("ASR", "TTS", "NMT", "S2S", "SPEECHLM", "CLI", "MIC_CAPTURE", "HTTP",
                    "GRPC", "EXAMPLES", "TESTS", "TOOLS")]
        disable += ["BUILD_TESTING", "BUILD_SHARED_LIBS", "GGML_NATIVE", "GGML_OPENMP",
                    "GGML_METAL", "GGML_CUDA", "GGML_VULKAN", "GGML_BLAS"]
        run(cmake, "-S", src, "-B", build, *common, *[f"-D{name}=OFF" for name in disable],
            "-DNEMO_SPEECH_BUILD_DIAR=ON", "-DGGML_LLAMAFILE=ON",
            "-DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,max-page-size=16384",
            "-DSENTENCEPIECE_STATIC_LIB=" + str(spm_build / "src/libsentencepiece.a"),
            "-DSENTENCEPIECE_INCLUDE_DIR=" + str(spm / "src"))
        run(cmake, "--build", build, "--target", "solflow_nemotron", "-j4")
        stage = work / "stage"
        libs = stage / "jniLibs/arm64-v8a"
        libs.mkdir(parents=True)
        so = libs / "libsolflow_nemotron.so"
        shutil.copyfile(next(build.rglob(so.name)), so)
        llvm = next((ndk / "toolchains/llvm/prebuilt").glob("*/bin/llvm-strip")).parent
        run(llvm / "llvm-strip", "--strip-unneeded", so)
        deps = subprocess.check_output([llvm / "llvm-readelf", "-d", so], text=True)
        for shared in ("libggml", "libnemo", "libc++_shared"):
            if shared in deps:
                raise ValueError("Expected a self-contained JNI engine: " + shared)
        assets = stage / "assets/nemotron"
        notices = assets / "licenses"
        notices.mkdir(parents=True)
        model = verified(f"https://huggingface.co/nvidia/Nemotron-3-Diarization/resolve/{MODEL_REV}/{MODEL}",
                         work / MODEL, MODEL_SHA, args.model)
        shutil.copyfile(model, assets / MODEL)
        for name in ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"):
            shutil.copyfile(src / name, notices / name)
        for path, name in [(src / "llama.cpp/LICENSE", "ggml"), (src / "third_party/miniaudio/LICENSE", "miniaudio"),
                           (spm / "LICENSE", "sentencepiece"), (spm / "third_party/absl/LICENSE", "absl"),
                           (spm / "third_party/darts_clone/LICENSE", "darts-clone"),
                           (spm / "third_party/protobuf-lite/LICENSE", "protobuf-lite")]:
            shutil.copyfile(path, notices / (name + "-LICENSE"))
        shutil.copyfile(ndk / "NOTICE", notices / "android-ndk-NOTICE")
        shutil.copyfile(ROOT / "native/licenses/Nemotron-3-Diarization.txt", notices / "Nemotron-3-Diarization.txt")
        stage.rename(output)
    print(output)


if __name__ == "__main__":
    main()

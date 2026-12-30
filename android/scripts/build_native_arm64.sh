#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
MANIFEST_PATH="${REPO_ROOT}/rust/Cargo.toml"
UNSTRIPPED_SO="${REPO_ROOT}/rust/target/aarch64-linux-android/release/liblanstream.so"
OUT_DIR="${REPO_ROOT}/android/app/src/main/jniLibs/arm64-v8a"
STRIPPED_SO="${OUT_DIR}/liblanstream.so"

SDK_ROOT="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-/opt/android-sdk}}"
DEFAULT_NDK_VERSION="27.2.12479018"

find_ndk() {
    if [[ -n "${ANDROID_NDK_HOME:-}" && -d "${ANDROID_NDK_HOME}" ]]; then
        echo "${ANDROID_NDK_HOME}"
        return 0
    fi
    if [[ -n "${ANDROID_NDK_ROOT:-}" && -d "${ANDROID_NDK_ROOT}" ]]; then
        echo "${ANDROID_NDK_ROOT}"
        return 0
    fi
    if [[ -d "${SDK_ROOT}/ndk" ]]; then
        local found
        found="$(find "${SDK_ROOT}/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1 || true)"
        if [[ -n "${found}" ]]; then
            echo "${found}"
            return 0
        fi
    fi
    return 1
}

if ! NDK_DIR="$(find_ndk)"; then
    echo "[build_native_arm64] Android NDK no encontrado; instalando con sdkmanager..."
    SDKMANAGER="$(command -v sdkmanager || echo "${SDK_ROOT}/cmdline-tools/latest/bin/sdkmanager")"
    if [[ ! -x "${SDKMANAGER}" ]]; then
        echo "[build_native_arm64] ERROR: sdkmanager no disponible en ${SDKMANAGER}" >&2
        exit 1
    fi
    yes | "${SDKMANAGER}" --licenses >/dev/null || true
    if ! "${SDKMANAGER}" "ndk;${DEFAULT_NDK_VERSION}"; then
        echo "[build_native_arm64] Falló ndk;${DEFAULT_NDK_VERSION}; buscando última versión disponible..."
        LATEST_NDK="$("${SDKMANAGER}" --list | awk '/ndk;[0-9]/{print $1}' | sort -V | tail -n 1 || true)"
        if [[ -z "${LATEST_NDK}" ]]; then
            echo "[build_native_arm64] ERROR: no se encontró ningún paquete NDK en sdkmanager --list" >&2
            exit 1
        fi
        "${SDKMANAGER}" "${LATEST_NDK}"
    fi
    NDK_DIR="$(find_ndk)"
fi

export ANDROID_NDK_HOME="${NDK_DIR}"
export ANDROID_NDK_ROOT="${NDK_DIR}"
echo "[build_native_arm64] Usando ANDROID_NDK_HOME=${ANDROID_NDK_HOME}"

if ! rustup target list --installed | grep -qx "aarch64-linux-android"; then
    echo "[build_native_arm64] Instalando target Rust aarch64-linux-android..."
    rustup target add aarch64-linux-android
fi

if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "[build_native_arm64] Instalando cargo-ndk..."
    cargo install cargo-ndk --locked || cargo install cargo-ndk
fi

echo "[build_native_arm64] Compilando liblanstream.so (arm64-v8a, API 33, release, 16 KB page alignment)..."
(
    cd "${REPO_ROOT}/rust"
    RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
        cargo ndk -t arm64-v8a --platform 33 build --manifest-path "${MANIFEST_PATH}" --release
)

if [[ ! -f "${UNSTRIPPED_SO}" ]]; then
    echo "[build_native_arm64] ERROR: no se generó ${UNSTRIPPED_SO}" >&2
    exit 1
fi

LLVM_TOOLCHAIN_BIN="$(find "${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt" -mindepth 2 -maxdepth 2 -type d -name bin | head -n 1 || true)"
LLVM_STRIP="${LLVM_TOOLCHAIN_BIN:+${LLVM_TOOLCHAIN_BIN}/llvm-strip}"
LLVM_READELF="${LLVM_TOOLCHAIN_BIN:+${LLVM_TOOLCHAIN_BIN}/llvm-readelf}"

if [[ -z "${LLVM_STRIP}" || ! -x "${LLVM_STRIP}" ]]; then
    echo "[build_native_arm64] ERROR: llvm-strip no encontrado bajo ${ANDROID_NDK_HOME}" >&2
    exit 1
fi

mkdir -p "${OUT_DIR}"
cp "${UNSTRIPPED_SO}" "${STRIPPED_SO}"
"${LLVM_STRIP}" "${STRIPPED_SO}"
echo "[build_native_arm64] Binario sin strip conservado en: ${UNSTRIPPED_SO}"
echo "[build_native_arm64] Binario stripped escrito en: ${STRIPPED_SO}"

READELF_BIN=""
if [[ -n "${LLVM_READELF}" && -x "${LLVM_READELF}" ]]; then
    READELF_BIN="${LLVM_READELF}"
elif command -v readelf >/dev/null 2>&1; then
    READELF_BIN="$(command -v readelf)"
else
    echo "[build_native_arm64] ERROR: readelf/llvm-readelf no disponible" >&2
    exit 1
fi

echo "[build_native_arm64] Verificando alineación PT_LOAD (>= 0x4000 / 16 KB)..."
"${READELF_BIN}" -lW "${STRIPPED_SO}" | awk '
    $1 == "LOAD" {
        count++
        align = $NF
        val = strtonum(align)
        printf "  LOAD #%d align=%s (%d bytes)\n", count, align, val
        if (val < 16384) {
            printf "ERROR: PT_LOAD #%d tiene alineación %s < 0x4000\n", count, align > "/dev/stderr"
            bad = 1
        }
    }
    END {
        if (count == 0) {
            print "ERROR: no se encontraron segmentos PT_LOAD" > "/dev/stderr"
            exit 1
        }
        if (bad) {
            exit 1
        }
    }
'

echo "[build_native_arm64] Verificando firmas reales de web/index.html embebidas..."
for sig in "player-stage" "CAPABILITY_PROBE"; do
    if ! grep -aqF "${sig}" "${STRIPPED_SO}"; then
        echo "[build_native_arm64] ERROR: firma HTML requerida ausente en ${STRIPPED_SO}: ${sig}" >&2
        exit 1
    fi
    echo "  OK: ${sig}"
done

UNSTRIPPED_SIZE="$(stat -c%s "${UNSTRIPPED_SO}")"
STRIPPED_SIZE="$(stat -c%s "${STRIPPED_SO}")"
echo "[build_native_arm64] DONE | unstripped=${UNSTRIPPED_SIZE} bytes | stripped=${STRIPPED_SIZE} bytes"

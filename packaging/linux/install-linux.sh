#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PREFIX="${PREFIX:-$HOME/.local}"
XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
ENDPOINT="${HALFCUT_ENDPOINT:-}"
SKIP_BUILD=0

usage() {
    cat <<'EOF'
Usage: install-linux.sh [OPTIONS]

Options:
  --prefix <dir>      Installation prefix (default: ~/.local)
  --endpoint <ep>     Default Halfcut daemon endpoint (optional)
  --skip-build        Install prebuilt binaries from target/release or target/debug
  --help, -h          Show this help text
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix)
            PREFIX="$2"
            shift 2
            ;;
        --endpoint)
            ENDPOINT="$2"
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --help|-h)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

BIN_DIR="${PREFIX}/bin"
mkdir -p "${BIN_DIR}"

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    echo "==> Building halfcutd, halfcut, and halfcut-linux-ime (release)"
    cargo build --release \
        --manifest-path "${REPO_ROOT}/Cargo.toml" \
        -p halfcutd \
        -p halfcut-cli \
        -p halfcut-linux-bridge \
        --bin halfcutd \
        --bin halfcut \
        --bin halfcut-linux-ime
fi

find_bin() {
    local name="$1"
    if [[ -x "${REPO_ROOT}/target/release/${name}" ]]; then
        echo "${REPO_ROOT}/target/release/${name}"
    elif [[ -x "${REPO_ROOT}/target/debug/${name}" ]]; then
        echo "${REPO_ROOT}/target/debug/${name}"
    else
        echo ""
    fi
}

for bin_name in halfcutd halfcut halfcut-linux-ime; do
    src="$(find_bin "${bin_name}")"
    if [[ -z "${src}" ]]; then
        echo "ERROR: Could not find built binary '${bin_name}' in target/release or target/debug" >&2
        exit 1
    fi
    install -m 0755 "${src}" "${BIN_DIR}/${bin_name}"
    echo "==> Installed ${BIN_DIR}/${bin_name}"
done

# Build and install Fcitx5 C++ addon if cmake + Fcitx5Core are available
FCITX_SRC_DIR="${SCRIPT_DIR}/fcitx5-halfcut"
FCITX_BUILD_DIR="${REPO_ROOT}/target/fcitx5-halfcut-build"
if command -v cmake >/dev/null 2>&1; then
    echo "==> Attempting to configure Fcitx5 C++ addon"
    if cmake -S "${FCITX_SRC_DIR}" -B "${FCITX_BUILD_DIR}" \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="${PREFIX}" \
        -DHALFCUT_LINUX_IME_BIN="${BIN_DIR}/halfcut-linux-ime"; then
        cmake --build "${FCITX_BUILD_DIR}" --parallel
        cmake --install "${FCITX_BUILD_DIR}"
        echo "==> Installed Fcitx5 addon into ${PREFIX}"
    else
        echo "==> Skipping Fcitx5 C++ addon build (Fcitx5Core development files not found)."
        echo "    Install fcitx5 development headers (e.g. libfcitx5core-dev / fcitx5-devel) and re-run."
    fi
else
    echo "==> Skipping Fcitx5 C++ addon build (cmake not installed)."
fi

# Install IBus component XML
IBUS_DIR="${XDG_DATA_HOME}/ibus/component"
mkdir -p "${IBUS_DIR}"
IBUS_ARGS=(--print-ibus-xml --bin "${BIN_DIR}/halfcut-linux-ime")
if [[ -n "${ENDPOINT}" ]]; then
    IBUS_ARGS+=(--endpoint "${ENDPOINT}")
fi
"${BIN_DIR}/halfcut-linux-ime" "${IBUS_ARGS[@]}" > "${IBUS_DIR}/halfcut.xml"
echo "==> Installed IBus component XML at ${IBUS_DIR}/halfcut.xml"

# Install systemd user service for halfcutd
SYSTEMD_USER_DIR="${XDG_CONFIG_HOME}/systemd/user"
mkdir -p "${SYSTEMD_USER_DIR}"
EXEC_START="${BIN_DIR}/halfcutd"
if [[ -n "${ENDPOINT}" ]]; then
    EXEC_START="${EXEC_START} --endpoint ${ENDPOINT}"
fi
cat > "${SYSTEMD_USER_DIR}/halfcutd.service" <<EOF
[Unit]
Description=Halfcut zero-dependency O(1) neural Japanese IME daemon
After=graphical-session.target

[Service]
Type=simple
ExecStart=${EXEC_START}
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF
echo "==> Installed systemd user service at ${SYSTEMD_USER_DIR}/halfcutd.service"

cat <<EOF

Installation complete!
Next steps:
  1. Enable and start the daemon:
       systemctl --user daemon-reload
       systemctl --user enable --now halfcutd.service
  2. For Fcitx5: restart Fcitx5 (fcitx5 -r) and add "Halfcut" in fcitx5-configtool.
  3. For IBus: restart IBus (ibus restart) and add "Halfcut Japanese" in IBus preferences.
  4. Verify daemon health:
       ${BIN_DIR}/halfcut status
EOF

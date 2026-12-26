#!/usr/bin/env bash
set -euo pipefail

REPO="zxp841103-design/LazyDBA"
APP_NAME="LazyDBA"
BIN_NAME="lazydba"
API_BASE="https://api.github.com/repos/${REPO}/releases"

VERSION=""
FORCE_APPIMAGE=0
DO_UNINSTALL=0
DRY_RUN=0

TMP_DIR=""
MOUNT_DIR=""

usage() {
  cat <<'EOF'
LazyDBA (懒人DBA) CLI Installer for macOS & Linux (Ubuntu/Debian)

Usage:
  curl -fsSL https://raw.githubusercontent.com/zxp841103-design/LazyDBA/main/scripts/install.sh | bash
  curl -fsSL https://raw.githubusercontent.com/zxp841103-design/LazyDBA/main/scripts/install.sh | bash -s -- [OPTIONS]

Options:
  --version vX.Y.Z   Install a specific release tag (default: latest GitHub Release)
  --appimage         Force AppImage installation on Linux (installs to ~/.local/bin/lazydba)
  --uninstall        Uninstall LazyDBA from this machine
  --dry-run          Print planned actions without downloading or modifying the system
  -h, --help         Show this help message and exit

Environment:
  GITHUB_TOKEN       Optional GitHub token to avoid API rate limits
EOF
}

log() {
  printf '[lazydba-install] %s\n' "$*"
}

warn() {
  printf '[lazydba-install] WARN: %s\n' "$*" >&2
}

err() {
  printf '[lazydba-install] ERROR: %s\n' "$*" >&2
}

die() {
  err "$*"
  exit 1
}

cleanup() {
  if [ -n "${MOUNT_DIR}" ] && [ -d "${MOUNT_DIR}" ]; then
    hdiutil detach "${MOUNT_DIR}" -quiet >/dev/null 2>&1 || true
  fi
  if [ -n "${TMP_DIR}" ] && [ -d "${TMP_DIR}" ]; then
    rm -rf "${TMP_DIR}"
  fi
}

trap cleanup EXIT INT TERM

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "Required command '$1' is not installed."
}

run_sudo() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  else
    need_cmd sudo
    sudo "$@"
  fi
}

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --version)
        shift
        [ "$#" -gt 0 ] || die "--version requires a value (e.g. --version v0.1.0)"
        VERSION="$1"
        ;;
      --version=*)
        VERSION="${1#*=}"
        [ -n "${VERSION}" ] || die "--version requires a value (e.g. --version=v0.1.0)"
        ;;
      --appimage)
        FORCE_APPIMAGE=1
        ;;
      --uninstall)
        DO_UNINSTALL=1
        ;;
      --dry-run)
        DRY_RUN=1
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        err "Unknown option: $1"
        usage >&2
        exit 1
        ;;
    esac
    shift
  done

  if [ -n "${VERSION}" ] && [ "${VERSION#v}" = "${VERSION}" ]; then
    VERSION="v${VERSION}"
  fi
}

detect_platform() {
  RAW_OS="$(uname -s)"
  RAW_ARCH="$(uname -m)"

  case "${RAW_OS}" in
    Darwin) OS="macos" ;;
    Linux)  OS="linux" ;;
    *)
      die "Unsupported operating system: ${RAW_OS}. This script supports macOS and Linux (Ubuntu/Debian)."
      ;;
  esac

  case "${RAW_ARCH}" in
    arm64|aarch64) ARCH="arm64" ;;
    x86_64|amd64)  ARCH="x64" ;;
    *)
      die "Unsupported CPU architecture: ${RAW_ARCH}. Supported architectures: x86_64/amd64, arm64/aarch64."
      ;;
  esac
}

uninstall_app() {
  log "Uninstalling ${APP_NAME} on ${OS} (${ARCH})..."
  if [ "${OS}" = "macos" ]; then
    local removed=0
    for app_path in "/Applications/${APP_NAME}.app" "${HOME}/Applications/${APP_NAME}.app"; do
      if [ -d "${app_path}" ]; then
        if [ "${DRY_RUN}" -eq 1 ]; then
          log "[dry-run] Would remove ${app_path}"
        else
          log "Removing ${app_path}..."
          rm -rf "${app_path}"
        fi
        removed=1
      fi
    done
    if [ "${removed}" -eq 0 ]; then
      log "${APP_NAME}.app was not found in /Applications or ~/Applications."
    else
      log "Uninstall complete. User data (if any) remains in ~/Library/Application Support/com.lazydba.desktop"
    fi
  else
    local removed=0
    if command -v dpkg >/dev/null 2>&1 && dpkg -s "${BIN_NAME}" >/dev/null 2>&1; then
      if [ "${DRY_RUN}" -eq 1 ]; then
        log "[dry-run] Would run: sudo apt-get remove -y ${BIN_NAME}"
      else
        log "Removing Debian package '${BIN_NAME}'..."
        run_sudo apt-get remove -y "${BIN_NAME}"
      fi
      removed=1
    fi
    if [ -f "${HOME}/.local/bin/${BIN_NAME}" ]; then
      if [ "${DRY_RUN}" -eq 1 ]; then
        log "[dry-run] Would remove ${HOME}/.local/bin/${BIN_NAME}"
      else
        log "Removing ${HOME}/.local/bin/${BIN_NAME}..."
        rm -f "${HOME}/.local/bin/${BIN_NAME}"
      fi
      removed=1
    fi
    if [ -f "${HOME}/.local/share/applications/${BIN_NAME}.desktop" ]; then
      if [ "${DRY_RUN}" -eq 1 ]; then
        log "[dry-run] Would remove ${HOME}/.local/share/applications/${BIN_NAME}.desktop"
      else
        log "Removing ${HOME}/.local/share/applications/${BIN_NAME}.desktop..."
        rm -f "${HOME}/.local/share/applications/${BIN_NAME}.desktop"
      fi
      removed=1
    fi
    if [ "${removed}" -eq 0 ]; then
      log "${APP_NAME} does not appear to be installed via apt or ~/.local/bin."
    else
      log "Uninstall complete."
    fi
  fi
}

fetch_release_json() {
  local url
  if [ -n "${VERSION}" ]; then
    url="${API_BASE}/tags/${VERSION}"
  else
    url="${API_BASE}/latest"
  fi

  local body_file="${TMP_DIR}/release.json"
  local http_code
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    http_code="$(curl -sSL -w '%{http_code}' -o "${body_file}" \
      -H "Accept: application/vnd.github+json" \
      -H "User-Agent: lazydba-installer" \
      -H "Authorization: Bearer ${GITHUB_TOKEN}" \
      "${url}" || echo "000")"
  else
    http_code="$(curl -sSL -w '%{http_code}' -o "${body_file}" \
      -H "Accept: application/vnd.github+json" \
      -H "User-Agent: lazydba-installer" \
      "${url}" || echo "000")"
  fi

  if [ "${http_code}" = "404" ]; then
    if [ -n "${VERSION}" ]; then
      err "GitHub Release '${VERSION}' was not found for ${REPO}."
    else
      err "No published GitHub Release was found yet for ${REPO}."
    fi
    err "Please wait for the first 'v*' release tag to be published, check https://github.com/${REPO}/releases,"
    err "or build from source:"
    err "  git clone https://github.com/${REPO}.git && cd LazyDBA && npm ci && npm run tauri build"
    exit 1
  elif [ "${http_code}" = "403" ]; then
    die "GitHub API returned HTTP 403 (likely rate-limited). Try setting GITHUB_TOKEN and re-running."
  elif [ "${http_code}" != "200" ]; then
    die "Failed to fetch release metadata from ${url} (HTTP ${http_code})."
  fi

  RELEASE_JSON="${body_file}"
}

extract_tag_name() {
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("tag_name",""))' "${RELEASE_JSON}"
  else
    grep -m1 '"tag_name"' "${RELEASE_JSON}" | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/'
  fi
}

list_asset_urls() {
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); [print(a.get("browser_download_url","")) for a in d.get("assets",[])]' "${RELEASE_JSON}"
  else
    grep '"browser_download_url"' "${RELEASE_JSON}" | sed -E 's/.*"browser_download_url"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/'
  fi
}

select_asset() {
  local urls
  urls="$(list_asset_urls)"
  if [ -z "${urls}" ]; then
    err "Release '${RESOLVED_TAG}' contains no downloadable assets yet."
    err "Wait for the release build workflow to finish or build from source:"
    err "  git clone https://github.com/${REPO}.git && cd LazyDBA && npm ci && npm run tauri build"
    exit 1
  fi

  ASSET_URL=""
  INSTALL_MODE=""

  if [ "${OS}" = "macos" ]; then
    INSTALL_MODE="dmg"
    if [ "${ARCH}" = "arm64" ]; then
      ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(aarch64|arm64).*\.dmg$' | head -n1 || true)"
    else
      ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(x64|x86_64).*\.dmg$' | head -n1 || true)"
    fi
    # Fallback to any .dmg (e.g. universal) if arch-specific one is absent
    if [ -z "${ASSET_URL}" ]; then
      ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '\.dmg$' | head -n1 || true)"
    fi
  else
    local want_deb=1
    if [ "${FORCE_APPIMAGE}" -eq 1 ] || ! command -v apt-get >/dev/null 2>&1; then
      want_deb=0
    fi

    if [ "${want_deb}" -eq 1 ]; then
      if [ "${ARCH}" = "x64" ]; then
        ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(amd64|x86_64).*\.deb$' | head -n1 || true)"
      else
        ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(arm64|aarch64).*\.deb$' | head -n1 || true)"
      fi
      if [ -n "${ASSET_URL}" ]; then
        INSTALL_MODE="deb"
      else
        warn "No matching .deb package found for ${ARCH}; falling back to AppImage."
      fi
    fi

    if [ -z "${ASSET_URL}" ]; then
      INSTALL_MODE="appimage"
      if [ "${ARCH}" = "x64" ]; then
        ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(amd64|x86_64).*\.AppImage$' | head -n1 || true)"
      else
        ASSET_URL="$(printf '%s\n' "${urls}" | grep -Ei '(arm64|aarch64).*\.AppImage$' | head -n1 || true)"
      fi
    fi
  fi

  if [ -z "${ASSET_URL}" ]; then
    die "No compatible ${OS}/${ARCH} release asset found in ${RESOLVED_TAG}. Check https://github.com/${REPO}/releases/tag/${RESOLVED_TAG}"
  fi

  ASSET_NAME="${ASSET_URL##*/}"
  CHECKSUM_URLS="$(printf '%s\n' "${urls}" | grep -E 'SHA256SUMS.*\.txt$' || true)"
}

compute_sha256() {
  local file="$1"
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "${file}" | awk '{print tolower($1)}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "${file}" | awk '{print tolower($1)}'
  else
    return 1
  fi
}

verify_checksum() {
  local file="$1"
  local filename="$2"

  if [ -z "${CHECKSUM_URLS}" ]; then
    warn "No SHA256SUMS-*.txt asset found in release ${RESOLVED_TAG}; skipping SHA-256 verification."
    return 0
  fi

  local expected=""
  local sum_url sum_file line
  while IFS= read -r sum_url; do
    [ -n "${sum_url}" ] || continue
    sum_file="${TMP_DIR}/${sum_url##*/}"
    if curl -fsSL -o "${sum_file}" "${sum_url}"; then
      line="$(grep -F "${filename}" "${sum_file}" | head -n1 || true)"
      if [ -n "${line}" ]; then
        expected="$(printf '%s\n' "${line}" | awk '{print tolower($1)}')"
        break
      fi
    fi
  done <<< "${CHECKSUM_URLS}"

  if [ -z "${expected}" ]; then
    warn "No checksum entry for '${filename}' found in release SHA256SUMS files; skipping verification."
    return 0
  fi

  # Validate expected looks like a 64-char hex SHA-256 digest
  if ! printf '%s\n' "${expected}" | grep -Eq '^[0-9a-f]{64}$'; then
    warn "Malformed checksum entry for '${filename}' ('${expected}'); skipping verification."
    return 0
  fi

  local actual
  if ! actual="$(compute_sha256 "${file}")"; then
    warn "Neither shasum nor sha256sum is available; skipping SHA-256 verification."
    return 0
  fi

  if [ "${actual}" != "${expected}" ]; then
    die "SHA-256 checksum mismatch for ${filename}! Expected: ${expected}, Got: ${actual}"
  fi

  log "SHA-256 checksum verified (${actual})."
}

install_macos_dmg() {
  local dmg_file="$1"
  local dest_dir="/Applications"
  if [ ! -w "${dest_dir}" ]; then
    dest_dir="${HOME}/Applications"
    mkdir -p "${dest_dir}"
  fi
  local dest_app="${dest_dir}/${APP_NAME}.app"

  MOUNT_DIR="${TMP_DIR}/mnt"
  mkdir -p "${MOUNT_DIR}"

  log "Mounting ${ASSET_NAME}..."
  hdiutil attach -nobrowse -quiet -mountpoint "${MOUNT_DIR}" "${dmg_file}"

  local src_app="${MOUNT_DIR}/${APP_NAME}.app"
  if [ ! -d "${src_app}" ]; then
    src_app="$(find "${MOUNT_DIR}" -maxdepth 2 -name "*.app" -type d | head -n1 || true)"
  fi
  [ -n "${src_app}" ] && [ -d "${src_app}" ] || die "Could not find ${APP_NAME}.app inside ${ASSET_NAME}."

  log "Installing to ${dest_app}..."
  rm -rf "${dest_app}"
  cp -R "${src_app}" "${dest_app}"

  log "Removing macOS quarantine attribute (unsigned community build)..."
  xattr -cr "${dest_app}" 2>/dev/null || true

  log "Unmounting ${ASSET_NAME}..."
  hdiutil detach "${MOUNT_DIR}" -quiet
  MOUNT_DIR=""

  log "${APP_NAME} ${RESOLVED_TAG} installed successfully to ${dest_app}!"
  if [ "${dest_dir}" = "/Applications" ]; then
    log "Launch with: open -a ${APP_NAME}"
  else
    log "Launch with: open \"${dest_app}\""
  fi
}

install_linux_deb() {
  local deb_file="$1"
  log "Installing ${ASSET_NAME} via apt-get (auto-installing WebKitGTK runtime dependencies)..."
  run_sudo apt-get update
  run_sudo apt-get install -y "${deb_file}"
  log "${APP_NAME} ${RESOLVED_TAG} installed successfully!"
  log "Launch with: ${BIN_NAME} (or from your desktop application menu)"
}

install_linux_appimage() {
  local appimage_file="$1"
  local bin_dir="${HOME}/.local/bin"
  local app_dir="${HOME}/.local/share/applications"
  local target_bin="${bin_dir}/${BIN_NAME}"
  local desktop_file="${app_dir}/${BIN_NAME}.desktop"

  mkdir -p "${bin_dir}" "${app_dir}"
  cp "${appimage_file}" "${target_bin}"
  chmod +x "${target_bin}"

  cat > "${desktop_file}" <<EOF
[Desktop Entry]
Name=${APP_NAME}
Comment=Lightweight cross-platform desktop database client (懒人DBA)
Exec=${target_bin}
Terminal=false
Type=Application
Categories=Development;Database;
StartupWMClass=${APP_NAME}
EOF

  log "${APP_NAME} ${RESOLVED_TAG} installed successfully to ${target_bin}!"
  log "Desktop entry created at ${desktop_file}"
  case ":${PATH}:" in
    *":${bin_dir}:"*) ;;
    *)
      warn "${bin_dir} is not in your PATH. Add 'export PATH=\"\$HOME/.local/bin:\$PATH\"' to your shell profile."
      ;;
  esac
  log "Launch with: ${target_bin}"
}

main() {
  parse_args "$@"
  detect_platform

  if [ "${DO_UNINSTALL}" -eq 1 ]; then
    uninstall_app
    exit 0
  fi

  need_cmd curl
  TMP_DIR="$(mktemp -d)"

  log "Detected platform: ${OS} (${ARCH})"
  log "Fetching release metadata from ${REPO}..."
  fetch_release_json

  RESOLVED_TAG="$(extract_tag_name)"
  [ -n "${RESOLVED_TAG}" ] || die "Could not determine release tag from GitHub API response."
  select_asset

  log "Selected release: ${RESOLVED_TAG}"
  log "Selected asset:   ${ASSET_NAME} (mode: ${INSTALL_MODE})"

  if [ "${DRY_RUN}" -eq 1 ]; then
    log "[dry-run] Download URL: ${ASSET_URL}"
    if [ -n "${CHECKSUM_URLS}" ]; then
      log "[dry-run] Checksum assets available:"
      printf '%s\n' "${CHECKSUM_URLS}" | sed 's/^/[dry-run]   /'
    else
      log "[dry-run] No SHA256SUMS-*.txt asset found in release."
    fi
    case "${INSTALL_MODE}" in
      dmg)
        log "[dry-run] Would mount DMG, copy ${APP_NAME}.app to /Applications (or ~/Applications), run 'xattr -cr', and detach."
        ;;
      deb)
        log "[dry-run] Would run: sudo apt-get update && sudo apt-get install -y \"<downloaded>/${ASSET_NAME}\""
        ;;
      appimage)
        log "[dry-run] Would install AppImage to ${HOME}/.local/bin/${BIN_NAME} and create ${HOME}/.local/share/applications/${BIN_NAME}.desktop"
        ;;
    esac
    exit 0
  fi

  local downloaded="${TMP_DIR}/${ASSET_NAME}"
  log "Downloading ${ASSET_URL}..."
  curl -fL --progress-bar -o "${downloaded}" "${ASSET_URL}"

  verify_checksum "${downloaded}" "${ASSET_NAME}"

  case "${INSTALL_MODE}" in
    dmg)      install_macos_dmg "${downloaded}" ;;
    deb)      install_linux_deb "${downloaded}" ;;
    appimage) install_linux_appimage "${downloaded}" ;;
    *)        die "Unexpected install mode: ${INSTALL_MODE}" ;;
  esac
}

main ${1+"$@"}

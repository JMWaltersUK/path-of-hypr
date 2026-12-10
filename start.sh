#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
APP_NAME="path-of-hypr"
BIN_PATH="${SCRIPT_DIR}/target/release/${APP_NAME}"
HYPR_DIR="${XDG_CONFIG_HOME:-${HOME}/.config}/hypr"
HYPRLAND_LUA="${HYPR_DIR}/hyprland.lua"
MODULE_LUA="${HYPR_DIR}/config/${APP_NAME}.lua"
LOG_PATH="${XDG_RUNTIME_DIR:-/tmp}/${APP_NAME}.log"

info() {
    printf '[info] %s\n' "$1"
}

warn() {
    printf '[warn] %s\n' "$1" >&2
}

fail() {
    printf '[error] %s\n' "$1" >&2
    exit 1
}

check_dependencies() {
    command -v cargo >/dev/null 2>&1 || fail "cargo not found. Install Rust toolchain first."
    command -v pkg-config >/dev/null 2>&1 || fail "pkg-config not found."

    pkg-config --exists gtk4 || fail "gtk4 development files not found. Install with: sudo pacman -S gtk4"
    pkg-config --exists gtk4-layer-shell-0 || fail "gtk4-layer-shell not found. Install with: sudo pacman -S gtk4-layer-shell"
}

build_binary() {
    info "Building release binary..."
    cargo build --release --manifest-path "${SCRIPT_DIR}/Cargo.toml"

    [[ -x "${BIN_PATH}" ]] || fail "Expected release binary at ${BIN_PATH}, but it was not produced."
    info "Release binary ready at ${BIN_PATH}"
}

check_or_create_module_lua() {
    if [[ ! -f "${MODULE_LUA}" ]]; then
        mkdir -p "$(dirname -- "${MODULE_LUA}")"
        cat > "${MODULE_LUA}" <<EOF
local bin = "${BIN_PATH}"

hl.on("hyprland.start", function()
    hl.exec_cmd(bin .. " --daemon")
end)

hl.bind("CTRL + D", hl.dsp.exec_cmd(bin .. " --trigger"))

hl.layer_rule({
    match = { namespace = "^path-of-hypr$" },
    no_anim = true,
    blur = true,
    ignore_alpha = 0.1,
    dim_around = true,
})

hl.layer_rule({
    match = { namespace = "^path-of-hypr-toast$" },
    no_anim = true,
    blur = true,
    ignore_alpha = 0.1,
})
EOF
        info "Created ${MODULE_LUA}"
        return 0
    fi

    info "Found ${MODULE_LUA}; verifying contents..."
    local issues=0

    for pattern in "${BIN_PATH}" "--daemon" "--trigger" "hl.bind(" "path-of-hypr" "path-of-hypr-toast"; do
        if ! grep -Fq -- "${pattern}" "${MODULE_LUA}"; then
            warn "${MODULE_LUA} is missing expected entry: ${pattern}"
            issues=1
        fi
    done

    if [[ "${issues}" -eq 0 ]]; then
        info "${MODULE_LUA} looks good."
    else
        return 1
    fi
}

check_hyprland_lua() {
    if [[ ! -f "${HYPRLAND_LUA}" ]]; then
        mkdir -p "$(dirname -- "${HYPRLAND_LUA}")"
        printf 'require("config.path-of-hypr")\n' > "${HYPRLAND_LUA}"
        info "Created ${HYPRLAND_LUA} with require(\"config.path-of-hypr\")"
        return 0
    fi

    if grep -Eq -- 'require\(\s*["'\'']config\.path-of-hypr["'\'']\s*\)' "${HYPRLAND_LUA}"; then
        info "Found require(\"config.path-of-hypr\") in ${HYPRLAND_LUA}"
        return 0
    fi

    printf '\nrequire("config.path-of-hypr")\n' >> "${HYPRLAND_LUA}"
    info "Added require(\"config.path-of-hypr\") to ${HYPRLAND_LUA}"
    return 0
}

restart_daemon() {
    if pgrep -x "${APP_NAME}" >/dev/null 2>&1; then
        info "Stopping existing ${APP_NAME} daemon..."
        pkill -x "${APP_NAME}" || true

        # Wait briefly so GApplication releases its D-Bus name before restarting.
        local attempts=0
        while pgrep -x "${APP_NAME}" >/dev/null 2>&1 && [[ "${attempts}" -lt 20 ]]; do
            sleep 0.1
            attempts=$((attempts + 1))
        done
    fi

    if command -v hyprctl >/dev/null 2>&1 && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
        info "Reloading Hyprland config..."
        hyprctl reload >/dev/null
    else
        warn "Skipped 'hyprctl reload' (not inside an active Hyprland session)."
    fi

    info "Starting ${APP_NAME} daemon detached..."
    if command -v setsid >/dev/null 2>&1; then
        setsid -f "${BIN_PATH}" --daemon </dev/null >/dev/null 2>&1
    else
        nohup "${BIN_PATH}" --daemon </dev/null >/dev/null 2>&1 &
    fi

    info "Daemon started. Logs: ${LOG_PATH}"
    info "Follow logs anytime with: tail -f \"${LOG_PATH}\""
}

main() {
    check_dependencies
    build_binary

    local status=0
    check_or_create_module_lua || status=1
    check_hyprland_lua || status=1

    if [[ "${status}" -ne 0 ]]; then
        fail "Hyprland configuration check failed; see warnings above."
    fi

    restart_daemon
}

main "$@"

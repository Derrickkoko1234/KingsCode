# Included after the installer function and per-command environment exports.
set -eu

find_binary() {
    bin=${KINGSCODE_SSH_BIN:-${KINGSCODE_BIN_DIR:-$HOME/.local/bin}/kingscode}
    if [ -x "$bin" ]; then
        return
    fi
    [ -z "${KINGSCODE_SSH_BIN:-}" ] || return 1
    bin=$(command -v kingscode)
}

case "$1" in
    inspect)
        printf '%s\n' 'KINGSCODE_SSH_RESULT'
        if find_binary; then
            "$bin" --version || printf '\n'
            "$bin" info --json
        else
            printf '\n{"running":false,"port":null}\n'
        fi
        ;;
    platform)
        system=$(uname -s)
        machine=$(uname -m)
        if [ "$system/$machine" = Darwin/x86_64 ] &&
            [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
            machine=arm64
        fi
        case "$system/$machine" in
            Linux/x86_64 | Linux/amd64) label=linux-x64 ;;
            Linux/aarch64 | Linux/arm64) label=linux-arm64 ;;
            Darwin/arm64) label=macos-arm64 ;;
            Darwin/x86_64) label=macos-x64 ;;
            *)
                printf 'KingsCode does not ship a server package for %s/%s.\n' "$system" "$machine" >&2
                exit 1
                ;;
        esac
        printf '%s\n%s\n' 'KINGSCODE_SSH_RESULT' "$label"
        ;;
    install)
        install_kingscode >&2
        ;;
    start)
        find_binary
        data_dir=${KINGSCODE_DATA_DIR:-$HOME/.kingscode}
        umask 077
        mkdir -p "$data_dir"
        log="$data_dir/ssh-daemon.log"
        if command -v setsid >/dev/null 2>&1; then
            set -- setsid "$bin"
        else
            set -- "$bin"
        fi
        # No --print-bootstrap-json: its pairing code would go unused, and the desktop asks for
        # its own with `pair` once the daemon is up.
        nohup "$@" serve --host 127.0.0.1 --port 0 --no-web \
            </dev/null >/dev/null 2>>"$log" &
        ;;
    pair)
        find_binary
        printf '%s\n' 'KINGSCODE_SSH_RESULT'
        exec "$bin" pair --json --no-qr --scopes owner --ttl 5m \
            --label "$KINGSCODE_SSH_PAIR_LABEL" --url "http://127.0.0.1:$KINGSCODE_SSH_REMOTE_PORT"
        ;;
    *)
        exit 1
        ;;
esac

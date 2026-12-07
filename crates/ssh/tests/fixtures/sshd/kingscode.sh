#!/bin/sh
# Release CLI stub. The integration test owns the HTTP listener at the advertised port.
set -eu

state=${KINGSCODE_DATA_DIR:?}
starts=$state/starts
port=${KINGSCODE_TEST_PORT:?}
version=${KINGSCODE_TEST_VERSION:?}
environment_id=${KINGSCODE_TEST_ENVIRONMENT_ID:?}

read_running_pid() {
    [ -s "$starts" ] && pid=$(tail -n 1 "$starts") && kill -0 "$pid" 2>/dev/null
}

printf '%s\n' "$1" >> "$state/commands"
case "$1" in
    --version)
        printf 'kingscode %s\n' "$version"
        ;;
    info)
        case " $* " in *' --json '*) ;; *) exit 2 ;; esac
        if read_running_pid; then
            printf '{"running":true,"pid":%s,"port":%s,"version":"%s","environmentId":"%s"}\n' \
                "$pid" "$port" "$version" "$environment_id"
        else
            printf '{"running":false,"pid":null,"port":null,"version":"%s"}\n' "$version"
        fi
        ;;
    serve)
        case " $* " in *' --no-web '*) ;; *) exit 2 ;; esac
        # The test runner reads this marker even when sshd runs the stub as another user.
        (umask 022; printf '%s\n' "$$" >> "$starts")
        printf '{"ready":true,"port":%s,"httpUrl":"http://127.0.0.1:%s","version":"%s","environmentId":"%s","pairingCode":"fixture-bootstrap-code","pairingExpiresAt":"2099-01-01T00:00:00Z"}\n' \
            "$port" "$port" "$version" "$environment_id"
        # Stay alive across SSH control connections and exit when the test removes its tempdir.
        while [ -d "$state" ]; do sleep 1; done
        ;;
    pair)
        case " $* " in *' --json '*) ;; *) exit 2 ;; esac
        read_running_pid || exit 1
        printf '%s\n' '{"code":"fixture-pair-code","expiresAt":"2099-01-01T00:00:00Z"}'
        ;;
    *)
        printf 'Unexpected kingscode invocation: %s\n' "$*" >&2
        exit 2
        ;;
esac

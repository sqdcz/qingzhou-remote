#!/bin/sh
set -eu
umask 077

credential() (
    path=$1
    if [ ! -e "$path" ]; then
        random_bytes=$(od -An -N32 -tx1 /dev/urandom)
        value=$(printf '%s' "$random_bytes" | tr -d '[:space:]')
        [ "${#value}" -eq 64 ] || exit 1

        temporary=$(mktemp /data/.credential.XXXXXXXX)
        trap 'rm -f "$temporary"' EXIT
        printf '%s\n' "$value" > "$temporary"
        # Publish the complete file without replacing a credential from another startup.
        ln -T "$temporary" "$path" 2>/dev/null || [ -f "$path" ]
    fi

    value=$(cat "$path")
    case "$value" in
        *[!0-9a-f]*) exit 1 ;;
    esac
    [ "${#value}" -eq 64 ] || exit 1
    printf '%s' "$value"
)

QZOJ_SECRET=$(credential /data/relay-secret) || { echo 'Failed to load or create the relay secret' >&2; exit 1; }
QZOJ_ADMIN_TOKEN=$(credential /data/admin-token) || { echo 'Failed to load or create the admin token' >&2; exit 1; }
export QZOJ_SECRET QZOJ_ADMIN_TOKEN

exec /usr/local/bin/qzoj-server "$@"

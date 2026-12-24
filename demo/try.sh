#!/usr/bin/env bash
# Starts the stand-in for AWS, and then ssm-tui against it. Every value that
# you see is made up. demo/README.md says more.
#
#   ./demo/try.sh                 the arguments go on to ssm-tui:
#   ./demo/try.sh --service sm
#
# This script cannot reach real AWS. It forgets every AWS setting of your
# shell, sends every AWS call to the stand-in on this computer, and gives
# ssm-tui made-up keys, which AWS would refuse.
#
# The stand-in plays two AWS accounts, and the script makes a profile for each:
#   demo        the first account. ssm-tui starts with it, unless you name one.
#   demo-prod   the second account: ./demo/try.sh --profile demo-prod
#
# Settings, as environment variables:
#   STAND_IN_OPTIONS   options for the stand-in, such as "--delay 0.3 --with-denied"
#   STAND_IN_LOG       a file that gets one line for each request of ssm-tui
#   SSM_TUI_BIN        the ssm-tui to start. Without it: the one in
#                      target/release, then target/debug, then on your PATH.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(dirname "$here")"

fail() {
    echo "try.sh: $*" >&2
    exit 1
}

release="$repo/target/release/ssm-tui"
debug="$repo/target/debug/ssm-tui"
note=""
if [[ -n "${SSM_TUI_BIN:-}" ]]; then
    tui="$SSM_TUI_BIN"
    [[ -f "$tui" && -x "$tui" ]] || fail "SSM_TUI_BIN names $tui, which is not a program."
elif [[ -x "$release" ]]; then
    tui="$release"
    if [[ -x "$debug" && "$debug" -nt "$release" ]]; then
        note="target/debug holds a newer build. To start that one: SSM_TUI_BIN=$debug $0"
    fi
elif [[ -x "$debug" ]]; then
    tui="$debug"
elif tui="$(command -v ssm-tui)"; then
    :
else
    fail "ssm-tui is not built and not on your PATH. Build it with: cargo build --release"
fi
command -v python3 >/dev/null || fail "the stand-in needs python3, which is not on your PATH."

# Forget every AWS setting of the shell that started this script: a profile,
# real keys, or a setting that sends one service to another address.
unset AWS_PROFILE
while IFS= read -r name; do
    unset "$name"
done < <(compgen -e | grep '^AWS_' || true)

work="$(mktemp -d "${TMPDIR:-/tmp}/ssm-tui-demo.XXXXXX")"
# What the stand-in says when it starts. The file is made here, so that it is
# there before the first look at it.
log="$work/stand-in.log"
: >"$log"
stand_in=""
cleanup() {
    if [[ -n "$stand_in" ]]; then
        kill "$stand_in" 2>/dev/null || true
        wait "$stand_in" 2>/dev/null || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

# Port 0 lets the stand-in take any free port. Its first line says which.
options=(--port 0)
if [[ -n "${STAND_IN_LOG:-}" ]]; then
    requests="$STAND_IN_LOG"
else
    options+=(--quiet)
    requests=/dev/null
fi
# STAND_IN_OPTIONS is not quoted, because it can hold several options.
# shellcheck disable=SC2086
python3 "$here/mock_aws.py" "${options[@]}" ${STAND_IN_OPTIONS:-} >"$requests" 2>"$log" &
stand_in=$!

port=""
for ((tries = 0; tries < 100; tries++)); do
    port="$(sed -n 's|.*http://127\.0\.0\.1:\([0-9][0-9]*\) .*|\1|p' "$log" | head -n 1)" || true
    if [[ -n "$port" ]] || ! kill -0 "$stand_in" 2>/dev/null; then
        break
    fi
    sleep 0.1
done
if [[ -z "$port" ]]; then
    echo "try.sh: the stand-in did not start. It said:" >&2
    cat "$log" >&2
    exit 1
fi

# One profile for each account of the stand-in. The access key id says which
# account a call is for: one that starts with `second` is the second account.
# The keys are made up, and AWS would refuse them.
config="$work/config"
cat >"$config" <<'PROFILES'
[profile demo]
aws_access_key_id = testing
aws_secret_access_key = testing
region = us-east-1

[profile demo-prod]
aws_access_key_id = second-testing
aws_secret_access_key = testing
region = us-east-1
PROFILES

# The address in the environment wins over a profile, so every call of every
# profile goes to the stand-in.
export AWS_ENDPOINT_URL="http://127.0.0.1:$port"
# No key is put in the environment: it would win over both profiles, and
# every call would go to the first account.
export AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1
# The only profiles are the two above. The second name holds no file, so
# ssm-tui reads no profile and no key of yours.
export AWS_CONFIG_FILE="$config" AWS_SHARED_CREDENTIALS_FILE="$work/no-credentials"
export AWS_EC2_METADATA_DISABLED=true

# Start in the first account, unless the caller names a profile.
profile=(--profile demo)
for argument in "$@"; do
    case "$argument" in
        --profile | --profile=* | -p | -p?*) profile=() ;;
    esac
done

echo "try.sh: $tui talks to the stand-in at $AWS_ENDPOINT_URL. Every value is made up." >&2
if [[ -n "$note" ]]; then
    echo "try.sh: $note" >&2
fi

# Not `exec`: the stand-in has to be stopped when ssm-tui ends.
status=0
"$tui" ${profile[@]+"${profile[@]}"} "$@" || status=$?
exit "$status"

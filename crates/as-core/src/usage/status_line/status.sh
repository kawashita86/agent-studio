#!/bin/sh
# Written by Agent Studio at every daemon start; do not edit. POSIX sh only: it runs under
# /bin/sh on Linux and macOS and under Git Bash on Windows.
# usage: sh status.sh <file to save Claude Code's JSON in> [<the user's own status line command>]
_as_input=$(cat)
_as_tmp="$1.$$.tmp"
if ! { (umask 077 && printf '%s\n' "$_as_input" >"$_as_tmp") && mv -f "$_as_tmp" "$1"; } 2>/dev/null; then
    rm -f "$_as_tmp" 2>/dev/null
fi
[ -n "${2-}" ] || exit 0
# The user's command runs in the shell running this script: Git Bash on Windows, sh elsewhere.
_as_shell=sh
[ -z "${BASH_VERSION-}" ] || _as_shell=$BASH
# A here-document, not a pipe, so that `exec` works and a cancel reaches the user's command.
exec "$_as_shell" -c "$2" <<_AS_STATUS_EOF
$_as_input
_AS_STATUS_EOF

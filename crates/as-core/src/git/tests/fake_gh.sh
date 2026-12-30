#!/bin/sh
# Stand-in for `gh` in the tests: answers `<command> <subcommand>` from the files of FAKE_GH_DIR.
dir="$FAKE_GH_DIR"
key="$1-$2"
printf '%s\n' "$*" >> "$dir/calls"
previous=""
for arg in "$@"; do
    [ "$previous" = "--body-file" ] && cat "$arg" > "$dir/body"
    previous="$arg"
done
[ -f "$dir/$key.out" ] && cat "$dir/$key.out"
[ -f "$dir/$key.err" ] && cat "$dir/$key.err" >&2
[ -f "$dir/$key.code" ] && exit "$(cat "$dir/$key.code")"
exit 0

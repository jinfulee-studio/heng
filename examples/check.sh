#!/bin/sh
# 本例只识别两种状态。无法得到明确状态时返回 2。
if [ "$1" = "--version" ]; then
    echo 'demo-check 1.0.0'
    exit 0
fi
[ -f "$1" ] || exit 2
state=$(cat "$1") || exit 2
case "$state" in
    ready) exit 0 ;;
    stopped) exit 1 ;;
    *) exit 2 ;;
esac

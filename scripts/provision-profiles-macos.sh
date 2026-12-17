#!/bin/sh
set -eu

APP_ID="${1:-com.ej-anthony_anup.interview_monk}"

if [ "$(id -u)" -ne 0 ]; then
  echo "Run this script with sudo." >&2
  exit 1
fi

case "$APP_ID" in
  ""|*/*|*..*)
    echo "Invalid application identifier: $APP_ID" >&2
    exit 1
    ;;
esac

BASE="/Library/Application Support/$APP_ID"
DIR="$BASE/profiles"

if [ -L "$BASE" ] || [ -L "$DIR" ]; then
  echo "Refusing to use symlinked reservation storage." >&2
  exit 1
fi

if [ ! -d "$BASE" ]; then
  mkdir "$BASE"
fi
chown root:wheel "$BASE"
chmod 0755 "$BASE"

if [ -e "$DIR" ] && [ ! -d "$DIR" ]; then
  echo "$DIR exists and is not a directory." >&2
  exit 1
fi

if [ ! -d "$DIR" ]; then
  mkdir "$DIR"
fi
chown root:wheel "$DIR"
chmod 1777 "$DIR"

echo "Provisioned profile reservation directory: $DIR"

#!/bin/sh
# Builds WiiCube for your Wii U, with everything that takes, into sdcard/. Safe to run again: it does only what is new.
exec sh "$(dirname "$0")/dev.sh" package "$@"

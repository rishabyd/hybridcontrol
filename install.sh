#!/bin/sh
set -eu

fail() {
  printf 'hybridcontrol installer: %s\n' "$1" >&2
  exit 1
}

[ "$#" -eq 0 ] || fail "Usage: sh install.sh"
[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] ||
  fail "The prebuilt release requires x86-64 Linux."

repo=https://github.com/rishabyd/hybridcontrol
archive=hybridcontrol-x86_64-unknown-linux-musl.tar.gz
tag_prefix="$repo/releases/tag/"

download() {
  curl --disable --fail --silent --show-error --location \
    --proto '=https' --proto-redir '=https' "$@"
}

release_page=$(download --output /dev/null --write-out '%{url_effective}' "$repo/releases/latest") ||
  fail "Could not resolve the latest stable release."
case "$release_page" in
  "$tag_prefix"*) tag=${release_page#"$tag_prefix"} ;;
  *) fail "Unexpected redirect while resolving the latest stable release." ;;
esac
printf '%s\n' "$tag" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ||
  fail "Invalid stable release tag: $tag"
release_url="$repo/releases/download/$tag"

download_dir=$(mktemp -d /tmp/hybridcontrol.XXXXXXXX)
trap 'rm -rf -- "$download_dir"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

download --output "$download_dir/$archive" "$release_url/$archive" ||
  fail "Could not download the release archive for $tag."
download --output "$download_dir/$archive.sha256" "$release_url/$archive.sha256" ||
  fail "Could not download the release checksum for $tag."

(
  cd "$download_dir"
  read -r digest filename extra < "$archive.sha256" ||
    fail "Could not read the release checksum."
  [ "$filename" = "$archive" ] && [ -z "$extra" ] ||
    fail "The release checksum does not name the expected archive."
  printf '%s  %s\n' "$digest" "$archive" | sha256sum --check --strict ||
    fail "Release archive checksum verification failed."
  tar -xOzf "$archive" hybridcontrol > hybridcontrol ||
    fail "Could not extract the hybridcontrol binary."
  [ -s hybridcontrol ] || fail "The release archive contains an empty binary."
)

# Stage on the destination filesystem so a failed copy leaves the old binary in place.
set -- sh -eu -c '
  destination=/usr/local/bin
  mkdir -p -- "$destination"
  staging_dir=$(mktemp -d "$destination/.hybridcontrol.XXXXXXXX")
  trap '\''rm -rf -- "$staging_dir"'\'' EXIT
  trap '\''exit 129'\'' HUP
  trap '\''exit 130'\'' INT
  trap '\''exit 143'\'' TERM
  install -m 0755 -- "$1" "$staging_dir/hybridcontrol"
  mv -fT -- "$staging_dir/hybridcontrol" "$destination/hybridcontrol"
' hybridcontrol-install "$download_dir/hybridcontrol"

if [ "$(id -u)" -eq 0 ]; then
  "$@"
else
  sudo -- "$@"
fi
printf 'Installed hybridcontrol %s to /usr/local/bin/hybridcontrol.\n' "$tag"

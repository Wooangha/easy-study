#!/bin/sh
# Slides for the viewer spike: the sample deck at 1600 px as WebP (what view/:n.webp?w=1600 serves), repeated to 81.
# Needs pdftoppm (poppler) and cwebp.  make-slides.sh <out-dir>
set -eu
out=$1
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
pdftoppm -png -scale-to-x 1600 -scale-to-y -1 "$here/../../../samples/sample-lecture.pdf" "$tmp/p"
mkdir -p "$out"
n=1
while [ "$n" -le 81 ]; do
  k=$(( (n - 1) % 9 + 1 ))
  [ -f "$tmp/p-$k.webp" ] || cwebp -quiet -q 80 "$tmp/p-$k.png" -o "$tmp/p-$k.webp"
  cp "$tmp/p-$k.webp" "$out/s$(printf %03d "$n").webp"
  n=$((n + 1))
done
rm -rf "$tmp"

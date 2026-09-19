#!/usr/bin/env bash
#
# Fetches MakeHuman's CC0 asset library into `target/makehuman-src/`, which is where
# `crates/ackee_engine/examples/make_human_assets` looks for it.
#
# This repository does not commit that library: `content/humans` holds the processed subset the
# engine, the samples and the tests load, which is a fortieth of the size. Run this only to
# rebuild that subset, or to reach the rest of the library — the other skins, the other
# garments, the eleven other brows.
#
# Everything fetched here was explicitly released as CC0 in September 2020 (the asset packs) or
# is published as CC0 in its own repository (MPFB2's data directory, `LICENSE.md` section C).
# MakeHuman's **application code** is AGPL-3.0 and MPFB's is GPL; neither is fetched, and
# neither was read: what `ackee_character::makehuman` implements is file formats.
#
#     scripts/fetch-makehuman.sh
#
# It is about 500 MB and it is not run by any build, any test or CI.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
into="$root/target/makehuman-src"
mkdir -p "$into"
cd "$into"

base="https://files2.makehumancommunity.org"
packs=(
  "asset_packs/makehuman_system_assets/makehuman_system_assets_cc0.zip"
  "asset_packs/skins01/skins01_cc0.zip"
  "functional/faceunits01.zip"
  "asset_packs/eyebrows01/eyebrows01_cc0.zip"
  "asset_packs/eyelashes01/eyelashes01_cc0.zip"
)

for pack in "${packs[@]}"; do
  zip="$(basename "$pack")"
  name="${zip%.zip}"
  if [ -d "$name" ]; then
    echo "$name is already here"
    continue
  fi
  echo "fetching $zip"
  curl --fail --location --output "$zip" "$base/$pack"
  unzip -q -o "$zip" -d "$name"
done

# MPFB2's data directory only: the base mesh, the target library, the rigs and the skin
# weights. A sparse checkout with no blobs fetches about 90 MB of the repository's 400, and
# **not one `.py` file**, which is the point — the code is GPL and the data is CC0.
if [ ! -d mpfb2 ]; then
  echo "cloning mpfb2 (data only)"
  git clone --depth 1 --filter=blob:none --no-checkout \
    https://github.com/makehumancommunity/mpfb2.git mpfb2
  cd mpfb2
  git sparse-checkout set --no-cone 'src/mpfb/data/' 'LICENSE.md' 'LICENSE.ASSETS.md'
  git checkout
  cd ..
fi

echo
echo "MakeHuman's CC0 library is in $into"
echo "now: cargo run --release -p ackee_engine --example make_human_assets"

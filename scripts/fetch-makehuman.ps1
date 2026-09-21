<#
.SYNOPSIS
Fetches MakeHuman's CC0 asset library into `target/makehuman-src/`, which is where
`crates/ackee_engine/examples/make_human_assets` looks for it.

.DESCRIPTION
This repository does not commit that library: `content/humans` holds the processed subset the
engine, the samples and the tests load, which is a fortieth of the size. Run this only to
rebuild that subset, or to reach the rest of the library -- the other skins, the other
garments, the eleven other brows.

Everything fetched here was explicitly released as CC0 in September 2020 (the asset packs) or
is published as CC0 in its own repository (MPFB2's data directory, `LICENSE.md` section C).
MakeHuman's **application code** is AGPL-3.0 and MPFB's is GPL; neither is fetched, and neither
was read: what `ackee_character::makehuman` implements is file formats.

It is about 500 MB and it is not run by any build, any test or CI.

.EXAMPLE
scripts/fetch-makehuman.ps1
#>
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$into = Join-Path $root 'target/makehuman-src'
New-Item -ItemType Directory -Force $into | Out-Null
Set-Location $into

$base = 'https://files2.makehumancommunity.org'
$packs = @(
    'asset_packs/makehuman_system_assets/makehuman_system_assets_cc0.zip',
    'asset_packs/skins01/skins01_cc0.zip',
    'functional/faceunits01.zip',
    'asset_packs/eyebrows01/eyebrows01_cc0.zip',
    'asset_packs/eyelashes01/eyelashes01_cc0.zip'
)

foreach ($pack in $packs) {
    $zip = Split-Path -Leaf $pack
    $name = [System.IO.Path]::GetFileNameWithoutExtension($zip)
    if (Test-Path $name) {
        Write-Host "$name is already here"
        continue
    }
    Write-Host "fetching $zip"
    Invoke-WebRequest -Uri "$base/$pack" -OutFile $zip
    Expand-Archive -Path $zip -DestinationPath $name -Force
}

# MPFB2's data directory only: the base mesh, the target library, the rigs and the skin
# weights. A sparse checkout with no blobs fetches about 90 MB of the repository's 400, and
# **not one .py file**, which is the point -- the code is GPL and the data is CC0.
if (-not (Test-Path 'mpfb2')) {
    Write-Host 'cloning mpfb2 (data only)'
    git clone --depth 1 --filter=blob:none --no-checkout `
        https://github.com/makehumancommunity/mpfb2.git mpfb2
    Set-Location mpfb2
    git sparse-checkout set --no-cone 'src/mpfb/data/' 'LICENSE.md' 'LICENSE.ASSETS.md'
    git checkout
    Set-Location ..
}

Write-Host ''
Write-Host "MakeHuman's CC0 library is in $into"
Write-Host 'now: cargo run --release -p ackee_engine --example make_human_assets'

<#
.SYNOPSIS
Copies NVIDIA's DLSS libraries out of a DLSS SDK you have downloaded, for running and packaging
games that upscale with DLSS.

.DESCRIPTION
DLSS is optional at run time. `ackee_upscale` loads the `ackee_ngx.dll` shim when it finds one
beside the binary, and the shim loads NVIDIA's libraries; without them the engine runs exactly
as before and upscales with FSR instead. Three are copied:

  * nvngx_dlss.dll   Super Resolution and DLAA. Required: the SDK must have it.
  * nvngx_dlssd.dll  Ray Reconstruction. Copied when the SDK has it.
  * nvngx_dlssg.dll  Frame Generation. Copied when the SDK has it.

`ackee package` carries whatever this script and the shim build put beside `ackee` into Windows
games (see `paths::dlss_libraries`): the shim and nvngx_dlss.dll or nothing, then whichever of
the other two are there, then DLSS-LICENSE.txt, and it names each one it carried.

The libraries come from NVIDIA's DLSS SDK (https://github.com/NVIDIA/DLSS), under the "NVIDIA
RTX SDKs LICENSE" in the SDK's LICENSE.txt. Its grant lets the SDK's files be distributed in
object code as part of an application with material functionality of its own, on terms at least
as protective as NVIDIA's -- which is why the licence is copied beside them as
DLSS-LICENSE.txt and travels with every packaged game. Its supplement also asks you to notify
NVIDIA before the commercial release of an application that uses DLSS; read it before shipping.

Only the production libraries (`lib\Windows_x86_64\rel`) are copied. The `dev` ones are debug
builds that draw a watermark and an on-screen overlay, and are for development only: never ship
them. Two limits come from the SDK, not from this script:

  * x64 only. The SDK ships Windows_x86_64 libraries and nothing else, so this refuses any
    other architecture.
  * NVIDIA RTX GPUs only. The libraries load elsewhere, but DLSS reports itself unavailable.

Run it when building an Ackee release or trying DLSS locally, not as part of a normal build:
nothing here is vendored into the repository and nothing is fetched from the network. The SDK
must already be on disk.

.PARAMETER Sdk
The root of the NVIDIA DLSS SDK -- the folder holding LICENSE.txt and lib\. Defaults to
$env:DLSS_SDK, which is also what `cargo build -p ackee_ngx` reads to build the shim.

.PARAMETER Destination
Where to put them -- the directory holding `ackee` and `ackee_player`, which is where
`ackee package` looks and where `cargo build -p ackee_ngx` puts the shim. Defaults to
`target\debug`.

.PARAMETER Arch
x64, the only architecture the SDK ships.

.EXAMPLE
pwsh scripts/fetch-dlss.ps1 -Sdk D:\sdks\DLSS
$env:DLSS_SDK = 'D:\sdks\DLSS'; pwsh scripts/fetch-dlss.ps1 -Destination target/release
#>
[CmdletBinding()]
param(
    [string] $Sdk = $env:DLSS_SDK,
    [string] $Destination = 'target/debug',
    [ValidateSet('x64')]
    [string] $Arch = 'x64'
)

$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'DLSS needs 64-bit Windows: the SDK ships Windows_x86_64 libraries only.'
}
if (-not $Sdk) {
    throw 'no DLSS SDK given. Download it from https://github.com/NVIDIA/DLSS, then pass ' +
          '-Sdk <folder> or set $env:DLSS_SDK to the folder holding its LICENSE.txt and lib\.'
}
if (-not (Test-Path $Sdk -PathType Container)) {
    throw "the DLSS SDK folder '$Sdk' does not exist."
}
$Sdk = (Resolve-Path $Sdk).Path

# Production libraries only: the `dev` folder beside `rel` holds watermarked debug builds.
$source = Join-Path $Sdk 'lib\Windows_x86_64\rel'
if (-not (Test-Path (Join-Path $source 'nvngx_dlss.dll'))) {
    throw "'$Sdk' has no lib\Windows_x86_64\rel\nvngx_dlss.dll; is it the root of the DLSS " +
          'SDK? (Its git LFS files must be pulled too: `git lfs pull` in the SDK.)'
}
$licence = Join-Path $Sdk 'LICENSE.txt'
if (-not (Test-Path $licence)) {
    throw "'$Sdk' has no LICENSE.txt, and the libraries may not ship without it."
}

if (-not (Test-Path $Destination)) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
}
$Destination = (Resolve-Path $Destination).Path

# nvngx_dlss.dll is Super Resolution and DLAA (checked above); Ray Reconstruction
# (nvngx_dlssd.dll) and Frame Generation (nvngx_dlssg.dll) are optional, and copied and packaged
# when the SDK has them.
foreach ($file in 'nvngx_dlss.dll', 'nvngx_dlssd.dll', 'nvngx_dlssg.dll') {
    $from = Join-Path $source $file
    if (-not (Test-Path $from)) {
        "skipped $file (not in this SDK)"
        # One left by an earlier SDK would be packaged beside libraries of another version.
        $stale = Join-Path $Destination $file
        if (Test-Path $stale) {
            Remove-Item $stale -Force
            "removed $stale (from an earlier SDK)"
        }
        continue
    }
    # A git checkout without LFS leaves a pointer file of a few hundred bytes in its place.
    if ((Get-Item $from).Length -lt 1MB) {
        throw "'$from' is too small to be a library; run ``git lfs pull`` in the SDK."
    }
    Copy-Item $from (Join-Path $Destination $file) -Force
    # NVIDIA's FileVersion string is comma-separated ("310,9,1,0"); the parts read cleaner.
    $info = (Get-Item $from).VersionInfo
    $version = '{0}.{1}.{2}.{3}' -f $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart,
        $info.FilePrivatePart
    "copied $file $version -> $Destination"
}

Copy-Item $licence (Join-Path $Destination 'DLSS-LICENSE.txt') -Force
"copied LICENSE.txt -> $(Join-Path $Destination 'DLSS-LICENSE.txt')"

$release = if ((Split-Path $Destination -Leaf) -eq 'release') { ' --release' } else { '' }
''
'Now build the shim that loads them (it lands in target\<profile>, beside these):'
"  `$env:DLSS_SDK = '$Sdk'; cargo build$release -p ackee_ngx"

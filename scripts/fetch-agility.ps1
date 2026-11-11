<#
.SYNOPSIS
Copies the DirectX 12 Agility SDK's D3D12 runtime out of its NuGet package, for tools and
packaged games that should run on a newer D3D12 than the system's.

.DESCRIPTION
The Agility SDK is Microsoft's D3D12 runtime shipped beside an application: `D3D12Core.dll` in a
`D3D12\` directory next to the executable. Ackee's renderer hands it to wgpu's Independent
Devices support when it finds one there, with the version read from the file itself, and falls
back to the system's runtime where Windows will not load it (builds from before August 2023) or
where the system's is newer. With it and DXC 1.9, D3D12 reaches Shader Model 6.9; without it,
nothing is lost that the system does not already have. It is optional equipment, like DXC.

The runtime comes from the `Microsoft.Direct3D.D3D12` NuGet package, under the "Microsoft
Software License Terms for Microsoft DirectX" the package names: files on its distributable list
may ship inside an application with significant primary functionality of its own, on end-user
terms at least as protective, with Microsoft indemnified and its notices kept (see the roadmap's
"Before a public release"). This copies the licence text out of the package beside the runtime
as AGILITY-LICENSE.txt, and `ackee package` carries both.

The debug layer, d3d12SDKLayers.dll, is for developers' machines and is copied only with
-DebugLayer. A debug build asks D3D12 to validate, and this runtime validates with the debug
layer of its own SDK, beside it, and no other: without the file a debug build on this runtime
runs D3D12 unvalidated, whatever Windows' "Graphics Tools" holds (the renderer's log says so).
`ackee package` never carries it, and it is not on the package's distributable list.

Run it by hand when building an Ackee release or setting up a machine, not as part of a build:
nothing here is vendored into the repository, and no build step reaches the network. It
downloads only when given no -Package.

.PARAMETER Destination
The directory holding the tools (`ackee`, `ackee_player`); the runtime goes into `D3D12\`
inside it. Defaults to `target\debug`.

.PARAMETER Version
The package version, pinned so that every build ships the same runtime: the renderer reads the
SDK version from the DLL, and the runtime refuses a version that does not match its file.

.PARAMETER Package
A `.nupkg` already on disk, instead of downloading one from nuget.org.

.PARAMETER Arch
x64 (default) or arm64.

.PARAMETER DebugLayer
Also copy the SDK's debug layer, d3d12SDKLayers.dll, beside the runtime, so that debug builds
validate on it. For a developer's machine and for CI; never for a directory a release is built
from.

.EXAMPLE
pwsh scripts/fetch-agility.ps1
pwsh scripts/fetch-agility.ps1 -DebugLayer
pwsh scripts/fetch-agility.ps1 -Destination target/release
pwsh scripts/fetch-agility.ps1 -Package C:\Downloads\microsoft.direct3d.d3d12.1.619.6.nupkg
#>
[CmdletBinding()]
param(
    [string] $Destination = 'target/debug',
    [string] $Version = '1.619.6',
    [string] $Package = '',
    [ValidateSet('x64', 'arm64')]
    [string] $Arch = 'x64',
    [switch] $DebugLayer
)

$ErrorActionPreference = 'Stop'

$work = Join-Path ([System.IO.Path]::GetTempPath()) "ackee-agility-$Version"
if (-not (Test-Path $work)) {
    New-Item -ItemType Directory -Path $work | Out-Null
}

if ($Package -eq '') {
    $Package = Join-Path $work "microsoft.direct3d.d3d12.$Version.nupkg"
    if (-not (Test-Path $Package)) {
        $url = "https://www.nuget.org/api/v2/package/Microsoft.Direct3D.D3D12/$Version"
        "downloading $url"
        Invoke-WebRequest -Uri $url -OutFile $Package
    }
}
if (-not (Test-Path $Package)) {
    throw "no package at '$Package'"
}

# A .nupkg is a zip file.
$extracted = Join-Path $work 'extracted'
if (Test-Path $extracted) {
    Remove-Item -Recurse -Force $extracted
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path $Package).Path, $extracted)

$runtime = Join-Path $extracted "build\native\bin\$Arch\D3D12Core.dll"
if (-not (Test-Path $runtime)) {
    throw "the package has no build\native\bin\$Arch\D3D12Core.dll; is it Microsoft.Direct3D.D3D12?"
}

# The licence the package itself carries, which is what the runtime ships under. Its name has
# varied between releases, so any licence file at the package's root is taken, and none at all
# is an error: the runtime does not travel without its terms.
$licences = @(Get-ChildItem -Path $extracted -File | Where-Object { $_.Name -match '^LICEN[CS]E' })
if ($licences.Count -eq 0) {
    throw "the package carries no licence file at its root; read its terms before shipping it"
}

if (-not (Test-Path $Destination)) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
}
$Destination = (Resolve-Path $Destination).Path
$target = Join-Path $Destination 'D3D12'
if (-not (Test-Path $target)) {
    New-Item -ItemType Directory -Path $target | Out-Null
}

Copy-Item $runtime (Join-Path $target 'D3D12Core.dll') -Force
"copied D3D12Core.dll ($Version, $Arch) -> $target"

# The debug layer has to be the same package's: one left from another version stops every
# device from opening under validation, and the renderer then runs D3D12 without it.
$layerTarget = Join-Path $target 'd3d12SDKLayers.dll'
if ($DebugLayer) {
    $layer = Join-Path $extracted "build\native\bin\$Arch\d3d12SDKLayers.dll"
    if (-not (Test-Path $layer)) {
        throw "the package has no build\native\bin\$Arch\d3d12SDKLayers.dll"
    }
    Copy-Item $layer $layerTarget -Force
    "copied d3d12SDKLayers.dll ($Version, $Arch) -> $target (developers' machines only; never packaged)"
} elseif (Test-Path $layerTarget) {
    Write-Warning "$layerTarget is from an earlier run and may not match this runtime: run again with -DebugLayer to replace it, or delete it"
}

$notice = Join-Path $target 'AGILITY-LICENSE.txt'
$header = @"
D3D12Core.dll is the DirectX 12 Agility SDK's D3D12 runtime, redistributed from the
Microsoft.Direct3D.D3D12 NuGet package, version $Version, under the licence terms that package
carries, reproduced below. The debug layer (D3D12SDKLayers.dll) is not redistributed.

"@
$body = ($licences | ForEach-Object { "==== $($_.Name) ====`r`n" + (Get-Content -Raw $_.FullName) }) -join "`r`n"
($header + $body) | Set-Content -Path $notice -Encoding UTF8
"wrote $notice"

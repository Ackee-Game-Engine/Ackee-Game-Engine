<#
.SYNOPSIS
Copies the DirectX shader compiler out of the Windows SDK, for packaging games that trace rays
on D3D12.

.DESCRIPTION
Ray queries are Shader Model 6.5. wgpu compiles HLSL with FXC, which stops at Shader Model 5.1,
unless DXC is beside the binary to be found -- so without these two files a D3D12 adapter
reports ray queries missing even on a card whose hardware has them, and reflections take the
screen-space path.

The files come from the Windows SDK rather than the DirectXShaderCompiler releases on GitHub.
That matters: the GitHub release's LICENSE-MS.txt has no distributable-code grant and forbids
redistribution, while the SDK's licence lists these two by name as redistributable with a
Classic Windows application (`Windows Kits\10\Licenses\<version>\sdk_license.rtf`, section
"Distributable Code", and the REDIST.TXT list at https://aka.ms/WindowsSDKRedistList).

Two limits come from that list, not from this script:

  * x64 and x86 only. `Redist\D3D\arm64` exists on disk and is *not* on the list, so this
    refuses it; Windows on ARM takes the screen-space path.
  * Classic Windows applications only. These may not ship inside a Universal Windows app.

Run it when building an Ackee release, not as part of a normal build: nothing here is vendored
into the repository and no build step reaches the network.

.PARAMETER Destination
Where to put them -- the directory holding `ackee_player`, which is where `ackee package` looks
(see `paths::dxc_libraries`). Defaults to `target\debug`.

.PARAMETER Arch
x64 (default) or x86.

.EXAMPLE
pwsh scripts/fetch-dxc.ps1
pwsh scripts/fetch-dxc.ps1 -Destination target/release -Arch x64
#>
[CmdletBinding()]
param(
    [string] $Destination = 'target/debug',
    [ValidateSet('x64', 'x86')]
    [string] $Arch = 'x64'
)

$ErrorActionPreference = 'Stop'

# wgpu needs a DXC at least this new to report Shader Model 6.5.
$minimum = [version] '1.8.2502'

$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\Redist\D3D'
if (-not (Test-Path $kits)) {
    throw "no Windows SDK D3D redistributables at '$kits'. Install the Windows SDK (the " +
          '"Desktop development with C++" workload includes it).'
}

$source = Join-Path $kits $Arch
foreach ($file in 'dxcompiler.dll', 'dxil.dll') {
    if (-not (Test-Path (Join-Path $source $file))) {
        throw "'$source' has no $file; the SDK install looks incomplete."
    }
}

# Both, or neither. dxcompiler.dll compiles the shader and dxil.dll signs it, and D3D12 refuses
# an unsigned shader on any machine without Developer Mode -- which is every machine a game
# ships to, and none of the machines it is tested on.
$version = [version] (Get-Item (Join-Path $source 'dxcompiler.dll')).VersionInfo.FileVersion
if ($version -lt $minimum) {
    throw "the SDK's dxcompiler.dll is $version; wgpu needs $minimum or newer for Shader Model 6.5."
}

if (-not (Test-Path $Destination)) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
}
$Destination = (Resolve-Path $Destination).Path

foreach ($file in 'dxcompiler.dll', 'dxil.dll') {
    Copy-Item (Join-Path $source $file) (Join-Path $Destination $file) -Force
    "copied $file $version -> $Destination"
}

$licence = Join-Path $Destination 'DXC-LICENSE.txt'
@"
dxcompiler.dll and dxil.dll are redistributed from the Microsoft Windows Software Development
Kit under the "Distributable Code" section of its licence terms, which list both files by name.

  Terms:  Windows Kits\10\Licenses\<version>\sdk_license.rtf
  List:   https://aka.ms/WindowsSDKRedistList

They may be redistributed only with Classic Windows applications, and only for x64 and x86.

Version: $version
"@ | Set-Content -Path $licence -Encoding UTF8
"wrote $licence"

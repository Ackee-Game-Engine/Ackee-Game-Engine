<#
.SYNOPSIS
Copies the DirectX shader compiler beside the tools, for packaging games that trace rays on
D3D12.

.DESCRIPTION
Ray queries are Shader Model 6.5. wgpu compiles HLSL with FXC, which stops at Shader Model 5.1,
unless DXC is beside the binary to be found -- so without these two files a D3D12 adapter
reports ray queries missing even on a card whose hardware has them, and reflections take the
screen-space path.

Two sources, by -Source:

  * NuGet (the default): the `Microsoft.Direct3D.DXC` package at a pinned version, DXC 1.9,
    which with the Agility SDK 1.619 (scripts/fetch-agility.ps1) is what brings Shader Model 6.9.
    The package calls itself the DXC "Redistributable Package", names LICENSE-LLVM.txt as its
    licence, and its README's licence table applies LICENSE-LLVM.txt (University of
    Illinois/NCSA) to every file but d3d12shader.h (LICENSE-MIT.txt). It also carries a
    LICENSE-MS.txt the table does not apply to anything; all three go into DXC-LICENSE.txt, so
    whoever ships the game has the whole set in front of them. x64, x86 and arm64.
  * Sdk: the Windows SDK's `Redist\D3D\<arch>`, whose licence lists both files by name as
    redistributable with a Classic Windows application (`Windows Kits\10\Licenses\<version>\
    sdk_license.rtf`, section "Distributable Code", and https://aka.ms/WindowsSDKRedistList).
    The SDK's DXC is 1.8 (Shader Model 6.8 at most), and its list leaves out arm64.

Run it when building an Ackee release or setting up a machine, not as part of a normal build:
nothing here is vendored into the repository and no build step reaches the network. It
downloads only for -Source NuGet without -Package.

.PARAMETER Destination
Where to put them -- the directory holding `ackee_player`, which is where `ackee package` looks
(see `paths::dxc_libraries`). Defaults to `target\debug`.

.PARAMETER Source
NuGet (default) or Sdk.

.PARAMETER Version
The NuGet package version, pinned so that every build compiles shaders with the same compiler.

.PARAMETER Package
A `.nupkg` already on disk, instead of downloading one from nuget.org.

.PARAMETER Arch
x64 (default), x86, or arm64 (NuGet only).

.EXAMPLE
pwsh scripts/fetch-dxc.ps1
pwsh scripts/fetch-dxc.ps1 -Destination target/release -Arch x64
pwsh scripts/fetch-dxc.ps1 -Source Sdk
#>
[CmdletBinding()]
param(
    [string] $Destination = 'target/debug',
    [ValidateSet('NuGet', 'Sdk')]
    [string] $Source = 'NuGet',
    [string] $Version = '1.9.2609.5',
    [string] $Package,
    [ValidateSet('x64', 'x86', 'arm64')]
    [string] $Arch = 'x64'
)

$ErrorActionPreference = 'Stop'

# wgpu needs a DXC at least this new to report Shader Model 6.5.
$minimum = [version] '1.8.2502'
$files = 'dxcompiler.dll', 'dxil.dll'

if ($Source -eq 'Sdk') {
    if ($Arch -eq 'arm64') {
        throw "the Windows SDK's redistributable list leaves out arm64; use -Source NuGet."
    }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\Redist\D3D'
    if (-not (Test-Path $kits)) {
        throw "no Windows SDK D3D redistributables at '$kits'. Install the Windows SDK (the " +
              '"Desktop development with C++" workload includes it).'
    }
    $from = Join-Path $kits $Arch
} else {
    $work = Join-Path ([System.IO.Path]::GetTempPath()) "ackee-dxc-$Version"
    if (Test-Path $work) { Remove-Item -Recurse -Force $work }
    New-Item -ItemType Directory -Path $work | Out-Null
    if (-not $Package) {
        $Package = Join-Path $work "microsoft.direct3d.dxc.$Version.nupkg"
        $url = "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.dxc/$Version/" +
               "microsoft.direct3d.dxc.$Version.nupkg"
        "downloading $url"
        Invoke-WebRequest -Uri $url -OutFile $Package
    }
    # A .nupkg is a zip; Expand-Archive wants the extension to say so.
    $zip = Join-Path $work 'package.zip'
    Copy-Item $Package $zip -Force
    $unpacked = Join-Path $work 'package'
    Expand-Archive -Path $zip -DestinationPath $unpacked
    $from = Join-Path $unpacked "build\native\bin\$Arch"
}

foreach ($file in $files) {
    if (-not (Test-Path (Join-Path $from $file))) {
        throw "'$from' has no $file; the $Source copy looks incomplete."
    }
}

# Both, or neither. dxcompiler.dll compiles the shader and dxil.dll signs it, and D3D12 refuses
# an unsigned shader on any machine without Developer Mode -- which is every machine a game
# ships to, and none of the machines it is tested on.
$found = [version] (Get-Item (Join-Path $from 'dxcompiler.dll')).VersionInfo.FileVersion
if ($found -lt $minimum) {
    throw "that dxcompiler.dll is $found; wgpu needs $minimum or newer for Shader Model 6.5."
}

if (-not (Test-Path $Destination)) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
}
$Destination = (Resolve-Path $Destination).Path

foreach ($file in $files) {
    Copy-Item (Join-Path $from $file) (Join-Path $Destination $file) -Force
    "copied $file $found -> $Destination"
}

$licence = Join-Path $Destination 'DXC-LICENSE.txt'
if ($Source -eq 'Sdk') {
    @"
dxcompiler.dll and dxil.dll are redistributed from the Microsoft Windows Software Development
Kit under the "Distributable Code" section of its licence terms, which list both files by name.

  Terms:  Windows Kits\10\Licenses\<version>\sdk_license.rtf
  List:   https://aka.ms/WindowsSDKRedistList

They may be redistributed only with Classic Windows applications, and only for x64 and x86.

Version: $found
"@ | Set-Content -Path $licence -Encoding UTF8
} else {
    $text = @"
dxcompiler.dll and dxil.dll are redistributed from Microsoft's DirectX Shader Compiler
Redistributable Package (NuGet: Microsoft.Direct3D.DXC $Version). The package's README applies
LICENSE-LLVM.txt to these files and LICENSE-MIT.txt to d3d12shader.h, which is not shipped; the
package also carries LICENSE-MS.txt. All three follow, as the package has them.

Version: $found

"@
    foreach ($name in 'LICENSE-LLVM.txt', 'LICENCE-MIT.txt', 'LICENSE-MS.txt') {
        $path = Join-Path $unpacked $name
        if (-not (Test-Path $path)) {
            throw "the package has no $name; read its licences before shipping this version."
        }
        $text += "==== $name ====`r`n`r`n" + (Get-Content -Raw $path) + "`r`n`r`n"
    }
    $text | Set-Content -Path $licence -Encoding UTF8
    Remove-Item -Recurse -Force $work
}
"wrote $licence"

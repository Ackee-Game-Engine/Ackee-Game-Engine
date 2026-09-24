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
the other two are there, then DLSS-LICENSE.txt and DLSS-NOTICES.txt, and it names each one it
carried.

DLSS-NOTICES.txt is sections 9.5 and 9.6 of the SDK's programming guide: NVIDIA's notices and
the licences of the third-party code built into nvngx_dlss.dll, which the guide (section 4.2.3)
asks a game's public documentation to include in full. They are only in the guide's PDF, so
this script extracts them with poppler's pdftotext (Git for Windows ships one).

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

.PARAMETER Pdftotext
poppler's pdftotext, which extracts the notices from the SDK's programming guide. Found on
PATH or in Git for Windows (mingw64\bin) when left out.

.EXAMPLE
pwsh scripts/fetch-dlss.ps1 -Sdk D:\sdks\DLSS
$env:DLSS_SDK = 'D:\sdks\DLSS'; pwsh scripts/fetch-dlss.ps1 -Destination target/release
#>
[CmdletBinding()]
param(
    [string] $Sdk = $env:DLSS_SDK,
    [string] $Destination = 'target/debug',
    [ValidateSet('x64')]
    [string] $Arch = 'x64',
    [string] $Pdftotext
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

# The notices. nvngx_dlss.dll has third-party code built into it, and the programming guide
# (section 4.2.3) asks for "the full text of copyright and license blurbs" of its section 9.5 in
# the game's public documentation; those blurbs run on through section 9.6 (3rd Party Software).
# They exist only in the guide's PDF, so they are extracted from it here, as the SDK on this
# machine has them, rather than copied into the repository.
$guide = Join-Path $Sdk 'doc\DLSS_Programming_Guide_Release.pdf'
if (-not (Test-Path $guide)) {
    throw "'$Sdk' has no doc\DLSS_Programming_Guide_Release.pdf, whose notices must ship with " +
          'the libraries.'
}
if (-not $Pdftotext) {
    $found = Get-Command pdftotext -ErrorAction SilentlyContinue
    if ($found) {
        $Pdftotext = $found.Source
    } else {
        # Git for Windows carries poppler's pdftotext in mingw64\bin, beside cmd\git.exe.
        $git = Get-Command git -ErrorAction SilentlyContinue
        if ($git) {
            $candidate = Join-Path (Split-Path (Split-Path $git.Source)) 'mingw64\bin\pdftotext.exe'
            if (Test-Path $candidate) { $Pdftotext = $candidate }
        }
    }
}
if (-not $Pdftotext -or -not (Test-Path $Pdftotext)) {
    throw 'pdftotext was not found, and the DLSS notices are extracted from the programming ' +
          "guide with it. Git for Windows ships one (in mingw64\bin); pass -Pdftotext <path>."
}
$text = Join-Path ([IO.Path]::GetTempPath()) "ackee-dlss-guide-$PID.txt"
& $Pdftotext -layout -enc UTF-8 $guide $text
if ($LASTEXITCODE -ne 0) { throw "pdftotext failed on '$guide' (exit $LASTEXITCODE)." }
$lines = Get-Content $text -Encoding utf8
Remove-Item $text -Force
# The body's heading, not the contents page's (which has a dotted leader after it), up to the
# next section after 9.6.
$start = -1
for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match '^\s*9\.5\s+Notices\s*$') { $start = $i; break }
}
if ($start -lt 0) {
    throw "'$guide' has no section 9.5 Notices; the guide's layout changed, so extract the " +
          'notices by hand (see section 4.2.3).'
}
$end = $lines.Count
for ($i = $start + 1; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match '^\s*(9\.[7-9]|[1-9]\d)(\.\d+)*\s+\S') { $end = $i; break }
}
$body = $lines[$start..($end - 1)] |
    Where-Object { $_ -notmatch '^\s*NVIDIA DLSS \|.*Page \|' } |
    ForEach-Object { ($_ -replace '\f', '') -replace '\s+Page \| \d+\s*$', '' }
if (-not ($body -match '^\s*9\.6\s')) {
    throw "'$guide' has section 9.5 but no 9.6 (3rd Party Software) after it; check the notices by hand."
}
$version = (Get-Item (Join-Path $source 'nvngx_dlss.dll')).VersionInfo
$header = @(
    'NVIDIA DLSS notices',
    '',
    ("Sections 9.5 and 9.6 of the NVIDIA DLSS Programming Guide, from the DLSS SDK whose " +
     "nvngx_dlss.dll is {0}.{1}.{2}.{3}." -f $version.FileMajorPart, $version.FileMinorPart,
        $version.FileBuildPart, $version.FilePrivatePart),
    'The guide (section 4.2.3) asks that a game or application that ships the DLSS library',
    'include them in its public documentation.',
    '',
    ''
)
$notices = Join-Path $Destination 'DLSS-NOTICES.txt'
Set-Content -Path $notices -Value ($header + $body) -Encoding utf8
"extracted sections 9.5-9.6 of the programming guide -> $notices"

$release = if ((Split-Path $Destination -Leaf) -eq 'release') { ' --release' } else { '' }
''
'Now build the shim that loads them (it lands in target\<profile>, beside these):'
"  `$env:DLSS_SDK = '$Sdk'; cargo build$release -p ackee_ngx"

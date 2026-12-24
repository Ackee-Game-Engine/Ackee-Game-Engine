<#
.SYNOPSIS
Copies NVIDIA's Streamline and DLSS libraries out of a Streamline SDK you have downloaded, for
running and packaging games that use DLSS and NVIDIA Reflex.

.DESCRIPTION
DLSS is optional at run time. The engine loads Streamline's `sl.interposer.dll` when it finds one
beside the binary, and Streamline loads the rest; without them the engine runs exactly as before
and upscales with FSR instead. These are copied:

  * sl.interposer.dll, sl.common.dll   Streamline itself. Required.
  * sl.dlss.dll, nvngx_dlss.dll        Super Resolution and DLAA. Required.
  * sl.dlss_d.dll, nvngx_dlssd.dll     Ray Reconstruction.
  * sl.dlss_g.dll, nvngx_dlssg.dll     Frame Generation.
  * sl.reflex.dll, sl.pcl.dll          Reflex and its latency markers, which Frame Generation
                                       needs, and NvLowLatencyVk.dll, Reflex on Vulkan.

`ackee package` carries whatever this script put beside `ackee` into Windows games (see
`paths::dlss_libraries`), with the licences and notices below, and names each one it carried.

  * STREAMLINE-LICENSE.txt   Streamline's own licence (MIT) and those of the code in it.
  * DLSS-LICENSE.txt         The NVIDIA RTX SDKs licence, which the nvngx libraries come under.
  * REFLEX-LICENSE.txt       The NVIDIA Reflex SDK licence.
  * DLSS-NOTICES.txt         Sections 9.5 and 9.6 of the DLSS programming guide: NVIDIA's notices
                             and the licences of the third-party code built into nvngx_dlss.dll,
                             which the guide (section 4.2.3) asks a game's public documentation
                             to include in full. They are only in the guide's PDF, so this script
                             extracts them with poppler's pdftotext (Git for Windows ships one).

The SDK is a release archive of NVIDIA's Streamline
(https://github.com/NVIDIA-RTX/Streamline/releases, `streamline-sdk-v*.zip`). The NVIDIA RTX SDKs
licence lets the DLSS libraries be distributed in object code as part of an application with
material functionality of its own, on terms at least as protective as NVIDIA's -- which is why
the licences are copied beside them and travel with every packaged game. Its supplement also asks
you to notify NVIDIA before the commercial release of an application that uses DLSS; read it
before shipping.

Only the production libraries (`bin\x64`) are copied. The ones in `bin\x64\development` draw a
watermark and an on-screen overlay, and are for development only: never ship them. Two limits
come from the SDK, not from this script:

  * x64 only. The SDK ships x64 Windows libraries and nothing else, so this refuses any other
    architecture.
  * NVIDIA RTX GPUs only. Elsewhere the engine does not load them.

Run it when building an Ackee release or trying DLSS locally, not as part of a normal build:
nothing here is vendored into the repository and nothing is fetched from the network. The SDK
must already be on disk.

.PARAMETER Sdk
The root of the unpacked Streamline SDK -- the folder holding license.txt and bin\. Defaults to
$env:STREAMLINE_SDK.

.PARAMETER Destination
Where to put them -- the directory holding `ackee` and `ackee_player`, which is where
`ackee package` looks. Defaults to `target\debug`.

.PARAMETER Arch
x64, the only architecture the SDK ships.

.PARAMETER Pdftotext
poppler's pdftotext, which extracts the notices from the DLSS programming guide. Found on PATH or
in Git for Windows (mingw64\bin) when left out.

.EXAMPLE
pwsh scripts/fetch-dlss.ps1 -Sdk D:\sdks\streamline
$env:STREAMLINE_SDK = 'D:\sdks\streamline'; pwsh scripts/fetch-dlss.ps1 -Destination target/release
#>
[CmdletBinding()]
param(
    [string] $Sdk = $env:STREAMLINE_SDK,
    [string] $Destination = 'target/debug',
    [ValidateSet('x64')]
    [string] $Arch = 'x64',
    [string] $Pdftotext
)

$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'DLSS needs 64-bit Windows: the SDK ships x64 libraries only.'
}
if (-not $Sdk) {
    throw 'no Streamline SDK given. Download streamline-sdk-v*.zip from ' +
          'https://github.com/NVIDIA-RTX/Streamline/releases, unpack it, then pass ' +
          '-Sdk <folder> or set $env:STREAMLINE_SDK to the folder holding its license.txt and bin\.'
}
if (-not (Test-Path $Sdk -PathType Container)) {
    throw "the Streamline SDK folder '$Sdk' does not exist."
}
$Sdk = (Resolve-Path $Sdk).Path

# Production libraries only: `development` beside them holds watermarked debug builds.
$source = Join-Path $Sdk 'bin\x64'
if (-not (Test-Path (Join-Path $source 'sl.interposer.dll'))) {
    throw "'$Sdk' has no bin\x64\sl.interposer.dll; is it the root of an unpacked Streamline " +
          'release? (A git checkout of Streamline has no built libraries.)'
}

if (-not (Test-Path $Destination)) {
    New-Item -ItemType Directory -Path $Destination | Out-Null
}
$Destination = (Resolve-Path $Destination).Path

# Each feature is its Streamline plugin and the library the plugin loads: both or neither.
$features = @(
    @{ Name = 'Streamline'; Required = $true; Files = 'sl.interposer.dll', 'sl.common.dll' }
    @{ Name = 'Super Resolution'; Required = $true; Files = 'sl.dlss.dll', 'nvngx_dlss.dll' }
    @{ Name = 'Ray Reconstruction'; Files = 'sl.dlss_d.dll', 'nvngx_dlssd.dll' }
    @{ Name = 'Frame Generation'; Files = 'sl.dlss_g.dll', 'nvngx_dlssg.dll' }
    @{ Name = 'Reflex'; Files = 'sl.reflex.dll', 'sl.pcl.dll', 'NvLowLatencyVk.dll' }
)
foreach ($feature in $features) {
    $missing = $feature.Files | Where-Object { -not (Test-Path (Join-Path $source $_)) }
    if ($missing) {
        if ($feature.Required) {
            throw "'$source' has no $($missing -join ', '), which $($feature.Name) needs."
        }
        "skipped $($feature.Name) (this SDK has no $($missing -join ', '))"
        # Files left by an earlier SDK would be packaged beside libraries of another version.
        foreach ($file in $feature.Files) {
            $stale = Join-Path $Destination $file
            if (Test-Path $stale) {
                Remove-Item $stale -Force
                "removed $stale (from an earlier SDK)"
            }
        }
        continue
    }
    foreach ($file in $feature.Files) {
        $from = Join-Path $source $file
        $info = (Get-Item $from).VersionInfo
        # Streamline's development builds say so in their version resource.
        if ("$($info.FileDescription) $($info.Comments) $($info.ProductName)" -match 'NOT FOR PRODUCTION') {
            throw "'$from' is one of NVIDIA's development builds, which may not be shipped."
        }
        Copy-Item $from (Join-Path $Destination $file) -Force
        $version = '{0}.{1}.{2}.{3}' -f $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart,
            $info.FilePrivatePart
        "copied $file $version -> $Destination"
    }
}

# The licences, without which none of this may ship.
function Read-Licence([string] $path) {
    $full = Join-Path $Sdk $path
    if (-not (Test-Path $full)) {
        throw "'$Sdk' has no $path, and the libraries may not ship without it."
    }
    (Get-Content $full -Raw -Encoding utf8).TrimEnd()
}
$licences = [ordered]@{
    'STREAMLINE-LICENSE.txt' = "$(Read-Licence 'license.txt')`n`n$(Read-Licence '3rd-party-licenses.md')"
    'DLSS-LICENSE.txt' = Read-Licence 'bin\x64\nvngx_dlss.license.txt'
    'REFLEX-LICENSE.txt' = Read-Licence 'bin\x64\reflex.license.txt'
}
foreach ($name in $licences.Keys) {
    Set-Content -Path (Join-Path $Destination $name) -Value $licences[$name] -Encoding utf8
    "wrote $(Join-Path $Destination $name)"
}

# The notices. nvngx_dlss.dll has third-party code built into it, and the programming guide
# (section 4.2.3) asks for "the full text of copyright and license blurbs" of its section 9.5 in
# the game's public documentation; those blurbs run on through section 9.6 (3rd Party Software).
# They exist only in the guide's PDF, so they are extracted from it here, as the SDK on this
# machine has them, rather than copied into the repository.
$guide = Join-Path $Sdk 'docs\DLSS Programming Guide.pdf'
if (-not (Test-Path $guide)) {
    throw "'$Sdk' has no docs\DLSS Programming Guide.pdf, whose notices must ship with " +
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
    ("Sections 9.5 and 9.6 of the NVIDIA DLSS Programming Guide, from the Streamline SDK whose " +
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

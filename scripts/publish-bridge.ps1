<#
.SYNOPSIS
    Publishes an already released version in the old releases repository,
    Jchnc/overlan-releases, so apps of 0.21 and earlier update to it and from
    then on read Jchnc/overlan.

.DESCRIPTION
    Apps up to 0.21 look for updates in Jchnc/overlan-releases and only
    accept an installer named there. Releases moved to Jchnc/overlan with
    0.22. This script copies one release that is already published in
    Jchnc/overlan (by publish-release.ps1, from the same dist folder) to the
    old repository:

    1. Checks that the installer in dist\release-X.Y.Z is the one published
       in Jchnc/overlan.
    2. Signs a second latest.json that names the installer in the old
       repository (overlan-sign --legacy), with the same notes.
    3. Creates the release there with the same files and that manifest, and
       checks the public manifest verifies for an old app. For Nightly it
       also moves the old repository's rolling `nightly` feed.

    Run it once for the first Stable and the first Nightly release of 0.22
    or later. Apps that update afterwards read Jchnc/overlan.

.PARAMETER Version
    The released version, MAJOR.MINOR.PATCH.

.PARAMETER Nightly
    Bridge the vX.Y.Z-nightly release and the Nightly feed.

.PARAMETER KeyPath
    The Ed25519 PKCS#8 PEM private key. Default: %USERPROFILE%\.overlan\update-signing.pem

.EXAMPLE
    .\scripts\publish-bridge.ps1 -Version 0.22.0
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [switch]$Nightly,
    [string]$KeyPath = (Join-Path $env:USERPROFILE '.overlan\update-signing.pem')
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
$NewRepo = 'Jchnc/overlan'
$OldRepo = 'Jchnc/overlan-releases'
$Tag = if ($Nightly) { "v$Version-nightly" } else { "v$Version" }
$Folder = Join-Path $Root $(if ($Nightly) { "dist\release-$Version-nightly" } else { "dist\release-$Version" })
$SetupName = 'Overlan-Setup.exe'
$Files = @(
    $SetupName,
    'overlan-server-linux-x86_64.tar.gz', 'overlan-server-linux-x86_64.tar.gz.sha256',
    'overlan-server-linux-aarch64.tar.gz', 'overlan-server-linux-aarch64.tar.gz.sha256',
    'overlan-linux-x86_64.tar.gz', 'overlan-linux-x86_64.tar.gz.sha256'
)

function Say([string]$Text) { Write-Host "==> $Text" }

function Run {
    $exe = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    $output = & $exe @rest
    if ($LASTEXITCODE -ne 0) { throw "'$exe $($rest -join ' ')' failed with exit code $LASTEXITCODE" }
    return $output
}

if ($Version -cnotmatch '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
    throw "Version must be MAJOR.MINOR.PATCH, not '$Version'."
}
if (-not (Test-Path -LiteralPath $KeyPath -PathType Leaf)) { throw "The signing key was not found at $KeyPath (pass -KeyPath)." }
foreach ($tool in @('gh', 'cargo')) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool is required." }
}
foreach ($name in $Files + @('notes.txt')) {
    if (-not (Test-Path -LiteralPath (Join-Path $Folder $name) -PathType Leaf)) {
        throw "$name is missing in ${Folder}: publish $Tag with publish-release.ps1 from this PC first."
    }
}
$SetupPath = Join-Path $Folder $SetupName

# The release must already be out in the new repository, with this very
# installer: the old apps must land on what the new ones run.
Say "Checking $Tag in $NewRepo"
$release = Run gh release view $Tag --repo $NewRepo --json 'tagName,isDraft' | ConvertFrom-Json
if ($release.tagName -cne $Tag -or $release.isDraft) { throw "$Tag is not published in $NewRepo." }
$check = Join-Path $Folder 'bridge'
New-Item -ItemType Directory -Force -Path $check | Out-Null
$published = Join-Path $check "published-$SetupName"
Invoke-WebRequest -UseBasicParsing "https://github.com/$NewRepo/releases/download/$Tag/$SetupName" -OutFile $published
if ((Get-FileHash $published).Hash -cne (Get-FileHash $SetupPath).Hash) {
    throw "The installer in $Folder is not the one published as $Tag in $NewRepo."
}

Say 'Signing the manifest for older apps'
$Manifest = Join-Path $check 'latest.json'
$sign = @('run', '--quiet', '--manifest-path', (Join-Path $Root 'Cargo.toml'), '-p', 'overlan-sign', '--', '--legacy')
if ($Nightly) { $sign += '--nightly' }
Run cargo @sign manifest --version $Version --installer $SetupPath --notes-file (Join-Path $Folder 'notes.txt') --out $Manifest --key $KeyPath
Run cargo @sign verify $Manifest --installer $SetupPath

$assets = @($Files | ForEach-Object { Join-Path $Folder $_ }) + @($Manifest)
$title = if ($Nightly) { "Overlan $Version Nightly" } else { "Overlan $Version" }
Say "Publishing $Tag in $OldRepo"
if ($Nightly) {
    Run gh release create $Tag --repo $OldRepo --draft --prerelease --latest=false --title $title --notes-file (Join-Path $Folder 'notes.txt') @assets
    Run gh release edit $Tag --repo $OldRepo --draft=false --prerelease --latest=false
} else {
    Run gh release create $Tag --repo $OldRepo --draft --title $title --notes-file (Join-Path $Folder 'notes.txt') @assets
    Run gh release edit $Tag --repo $OldRepo --draft=false --latest
}

$base = "https://github.com/$OldRepo/releases"
function Test-PublishedManifest([string]$Url) {
    $public = Join-Path $check 'public-latest.json'
    Invoke-WebRequest -UseBasicParsing $Url -OutFile $public
    if ((Get-FileHash $public).Hash -cne (Get-FileHash $Manifest).Hash) {
        throw "The public manifest at $Url is not the one just signed."
    }
    Run cargo @sign verify $public --installer $SetupPath
}

if ($Nightly) {
    Test-PublishedManifest "$base/download/$Tag/latest.json"
    Run gh release upload nightly --repo $OldRepo $Manifest --clobber
    Test-PublishedManifest "$base/download/nightly/latest.json"
} else {
    Test-PublishedManifest "$base/latest/download/latest.json"
}
Say "Apps of 0.21 and earlier now update to $Tag and read $NewRepo from then on."

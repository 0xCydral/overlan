<#
.SYNOPSIS
    Publishes an Overlan release: version bump, tag, CI build, signed manifest
    and the GitHub release in the public releases repository.

.DESCRIPTION
    1. Checks that the working tree is clean and on an up-to-date release branch.
    2. Raises [workspace.package] version in Cargo.toml (and Cargo.lock),
       commits "chore: release vX.Y.Z", tags vX.Y.Z and pushes both.
    3. Waits for the Build workflow of the tag and downloads its artifacts
       (Overlan-Setup.exe and the Linux server and app tarballs).
    4. Signs latest.json with the update signing key (tools/overlan-sign),
       which refuses a key that is not the one compiled into the clients.
    5. Creates the release in Jchnc/overlan (this repository) as a draft, uploads
       Overlan-Setup.exe, latest.json, the Linux tarballs and their checksums,
       publishes it, and checks the public latest.json verifies.

    Installed apps pick the release up from latest.json within hours. Apps of
    0.21 and earlier read Jchnc/overlan-releases instead: the release that
    moves them over is published there as well (scripts\publish-bridge.ps1).

    -DryRun does everything locally except what is visible outside this PC:
    it bumps the version and puts it back, makes no commit, tag, push or
    release, does not wait for CI, and works on placeholder artifacts unless
    -ArtifactsDir supplies real ones. The signed manifest is written to the
    output folder and verified like a client would.

.PARAMETER Nightly
    Use the nightly branch, vX.Y.Z-nightly tag and signed prerelease feed.
    Never publish a Nightly build as Latest.

.PARAMETER Version
    The new version, MAJOR.MINOR.PATCH, greater than the current one.

.PARAMETER Notes
    Release notes (plain text). Without -Notes or -NotesFile they are built
    from the feat/fix commits since the previous tag.

.PARAMETER NotesFile
    Release notes read from a file.

.PARAMETER KeyPath
    The Ed25519 PKCS#8 PEM private key. Default: %USERPROFILE%\.overlan\update-signing.pem
    The key is only ever read by overlan-sign; this script never prints it.

.PARAMETER ArtifactsDir
    A folder holding Overlan-Setup.exe, overlan-server-linux-x86_64.tar.gz,
    overlan-server-linux-aarch64.tar.gz and overlan-linux-x86_64.tar.gz to use instead of waiting for CI (dry
    runs, or a release when CI cannot build: the tag is still made and
    pushed, and the installer must report the released version). It cannot
    finish a release whose tag is already pushed; that needs -Resume, or
    the next version number.

.PARAMETER Resume
    Finish a release whose tag is already pushed, after its Build workflow
    was run again (a CI failure that needed no code change). Nothing is
    bumped, committed or tagged; the artifacts come from the tag's commit.

.PARAMETER OutDir
    Where the release files are gathered. Default: dist\release-X.Y.Z.

.EXAMPLE
    .\scripts\publish-release.ps1 -Version 0.2.0 -Notes "Automatic updates."

.EXAMPLE
    .\scripts\publish-release.ps1 -Version 0.2.0 -DryRun
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Notes = '',
    [string]$NotesFile = '',
    [string]$KeyPath = (Join-Path $env:USERPROFILE '.overlan\update-signing.pem'),
    [string]$ArtifactsDir = '',
    [string]$OutDir = '',
    [string]$ReleasesRepo = 'Jchnc/overlan',
    [switch]$Nightly,
    [switch]$Resume,
    [switch]$DryRun
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
$ReleaseBranch = if ($Nightly) { 'nightly' } else { 'main' }
$Tag = if ($Nightly) { "v$Version-nightly" } else { "v$Version" }
$SetupName = 'Overlan-Setup.exe'
$ServerName = 'overlan-server-linux-x86_64.tar.gz'
$ServerArmName = 'overlan-server-linux-aarch64.tar.gz'
$LinuxName = 'overlan-linux-x86_64.tar.gz'
$MaxNotesBytes = 4096

function Say([string]$Text) { Write-Host "==> $Text" }

# Runs a native command and stops when it fails. Output is returned.
function Run {
    $exe = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    $output = & $exe @rest
    if ($LASTEXITCODE -ne 0) { throw "'$exe $($rest -join ' ')' failed with exit code $LASTEXITCODE" }
    return $output
}

function Invoke-Git { Run git -C $Root @args }

# ---------------------------------------------------------------- checks

if ($Version -cnotmatch '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
    throw "Version must be MAJOR.MINOR.PATCH (for example 0.2.0), not '$Version'."
}
if ($ReleasesRepo -cne 'Jchnc/overlan') { throw 'The release repository must match the compiled update feed.' }
if (-not (Test-Path -LiteralPath $KeyPath -PathType Leaf)) {
    throw "The signing key was not found at $KeyPath (pass -KeyPath)."
}
if ($Notes -and $NotesFile) { throw 'Use -Notes or -NotesFile, not both.' }
foreach ($tool in @('git', 'cargo')) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool is required." }
}
if (-not $DryRun -and -not (Get-Command gh -ErrorAction SilentlyContinue)) { throw 'The GitHub CLI (gh) is required.' }

$cargoToml = Join-Path $Root 'Cargo.toml'
$cargoLock = Join-Path $Root 'Cargo.lock'
$manifestText = [IO.File]::ReadAllText($cargoToml)
$packageSection = [regex]::Match($manifestText, '(?ms)^\[workspace\.package\]\s*$.*?^version\s*=\s*"(?<v>[^"]+)"')
if (-not $packageSection.Success) { throw 'Cannot find version in [workspace.package] of Cargo.toml.' }
$Current = $packageSection.Groups['v'].Value

function ConvertTo-VersionKey([string]$text) {
    $p = $text.Split('.')
    return [System.Version]::new([int]$p[0], [int]$p[1], [int]$p[2])
}
if ($Resume -and $DryRun) { throw 'A resumed release is a real one: -Resume and -DryRun do not mix.' }
if ($Resume -and $ArtifactsDir) { throw 'A resumed release takes the artifacts of its tag build: drop -ArtifactsDir.' }
if (-not $Resume -and (ConvertTo-VersionKey $Version) -le (ConvertTo-VersionKey $Current)) {
    throw "Version $Version is not newer than the current $Current."
}

$status = (Invoke-Git status --porcelain)
if (-not $DryRun) {
    if ($status) { throw "The working tree is not clean:`n$($status -join "`n")" }
    # The full name: the rolling `nightly` release has a tag of the same name,
    # which makes the short one come out as `heads/nightly`.
    $branch = (Invoke-Git symbolic-ref -q HEAD) | Select-Object -First 1
    if ($branch -cne "refs/heads/$ReleaseBranch") { throw "Expected branch $ReleaseBranch, got $branch." }
    Say 'Fetching origin'
    Invoke-Git fetch --quiet --tags origin
    $behind = [int]((Invoke-Git rev-list --count "HEAD..origin/$ReleaseBranch") | Select-Object -First 1)
    $ahead = [int]((Invoke-Git rev-list --count "origin/$ReleaseBranch..HEAD") | Select-Object -First 1)
    if ($behind -ne 0) { throw "$ReleaseBranch is $behind commit(s) behind origin/$ReleaseBranch; pull first." }
    if ($ahead -ne 0) { throw "$ReleaseBranch has $ahead commit(s) that are not pushed; push or review them first." }
    if ($Resume) {
        # The tag must be the same commit here and on origin, and that commit
        # must carry the version being released.
        $local = (Invoke-Git rev-parse --verify --quiet "refs/tags/$Tag^{commit}") | Select-Object -First 1
        $remote = (Invoke-Git ls-remote origin "refs/tags/$Tag^{}") | Select-Object -First 1
        if (-not $remote) { $remote = (Invoke-Git ls-remote --tags origin "refs/tags/$Tag") | Select-Object -First 1 }
        if (-not $local -or -not $remote -or -not "$remote".StartsWith($local)) {
            throw "Resuming needs the tag $Tag at the same commit here and on origin."
        }
        $tagged = (Invoke-Git show "${local}:Cargo.toml") -join "`n"
        $tagVersion = [regex]::Match($tagged, '(?ms)^\[workspace\.package\]\s*$.*?^version\s*=\s*"(?<v>[^"]+)"').Groups['v'].Value
        if ($tagVersion -cne $Version) { throw "The tag $Tag carries version $tagVersion, not $Version." }
    } else {
        # Both channels share one numeric ordering. A Stable promotion must
        # also reach testers already running the previous Nightly.
        foreach ($publishedTag in (Invoke-Git tag --list 'v*')) {
            if ($publishedTag -cmatch '^v([0-9]+\.[0-9]+\.[0-9]+)(-nightly)?$' -and
                (ConvertTo-VersionKey $Version) -le (ConvertTo-VersionKey $Matches[1])) {
                throw "Version $Version must be newer than $publishedTag."
            }
        }
        if (Invoke-Git tag --list $Tag) { throw "The tag $Tag already exists." }
        if (Invoke-Git ls-remote --tags origin "refs/tags/$Tag") { throw "The tag $Tag already exists on origin." }
    }
} elseif ($status) {
    Write-Warning 'Dry run on a working tree with changes; Cargo.toml and Cargo.lock are restored afterwards.'
}

if (-not $OutDir) {
    $folder = if ($Nightly) { "dist\release-$Version-nightly" } else { "dist\release-$Version" }
    $OutDir = Join-Path $Root $folder
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

# ---------------------------------------------------------------- notes

$NotesPath = Join-Path $OutDir 'notes.txt'
if ($NotesFile) {
    $text = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $NotesFile).Path)
} elseif ($Notes) {
    $text = $Notes
} else {
    $pattern = if ($Nightly) { '^v[0-9]+\.[0-9]+\.[0-9]+-nightly$' } else { '^v[0-9]+\.[0-9]+\.[0-9]+$' }
    # A resumed release is already tagged: its notes end at that tag.
    $end = if ($Resume) { $Tag } else { 'HEAD' }
    $merged = Invoke-Git tag --merged $end --list 'v*' --sort=-v:refname | Where-Object { $_ -cne $Tag }
    $previous = $merged | Where-Object { $_ -cmatch $pattern } | Select-Object -First 1
    # The first Nightly lists what changed since the newest Stable.
    if (-not $previous) { $previous = $merged | Where-Object { $_ -cmatch '^v[0-9]+\.[0-9]+\.[0-9]+$' } | Select-Object -First 1 }
    $range = if ($previous) { "$previous..$end" } else { $end }
    $subjects = (Invoke-Git log $range --no-merges '--pretty=format:%s') | Where-Object { $_ -match '^(feat|fix)(\([^)]*\))?!?: ' }
    $text = ($subjects | ForEach-Object { '- ' + ($_ -replace '^[a-z]+(\([^)]*\))?!?: ', '') }) -join "`n"
}
$text = $text.Trim()
if ([Text.Encoding]::UTF8.GetByteCount($text) -gt $MaxNotesBytes) {
    Write-Warning "The notes are longer than $MaxNotesBytes bytes; cutting them."
    while ([Text.Encoding]::UTF8.GetByteCount($text) -gt ($MaxNotesBytes - 4)) { $text = $text.Substring(0, $text.Length - 50) }
    $text = $text.TrimEnd() + "`n..."
}
[IO.File]::WriteAllText($NotesPath, $text, [Text.UTF8Encoding]::new($false))
Say "Release notes:`n$text"

# ---------------------------------------------------------------- version bump

function Set-ReleaseVersion {
    $updated = [regex]::Replace(
        $manifestText,
        '(?ms)(^\[workspace\.package\]\s*$.*?^version\s*=\s*")[^"]+(")',
        { param($m) $m.Groups[1].Value + $Version + $m.Groups[2].Value },
        1)
    [IO.File]::WriteAllText($cargoToml, $updated, [Text.UTF8Encoding]::new($false))
    # Rewrites the version of every workspace crate in Cargo.lock.
    Run cargo update --workspace --offline --manifest-path $cargoToml
}

$backupToml = [IO.File]::ReadAllBytes($cargoToml)
$backupLock = [IO.File]::ReadAllBytes($cargoLock)
if ($Resume) {
    Say "Resuming ${Tag}: no version change"
} else {
    try {
        Say "Raising the version from $Current to $Version"
        Set-ReleaseVersion
        $changed = (Invoke-Git status --porcelain) | ForEach-Object { $_.Substring(3) }
        $unexpected = @($changed | Where-Object { $_ -notin @('Cargo.toml', 'Cargo.lock') })
        if (-not $DryRun -and $unexpected.Count -gt 0) { throw "The version bump touched unexpected files: $($unexpected -join ', ')" }
        if (-not $DryRun) {
            Invoke-Git add Cargo.toml Cargo.lock
            Invoke-Git commit --quiet -m "chore: release $Tag"
            Invoke-Git tag $Tag
            Say "Pushing $ReleaseBranch and $Tag"
            Invoke-Git push --atomic origin "refs/heads/$ReleaseBranch" "refs/tags/$Tag"
        }
    } finally {
        if ($DryRun) {
            [IO.File]::WriteAllBytes($cargoToml, $backupToml)
            [IO.File]::WriteAllBytes($cargoLock, $backupLock)
        }
    }
}

# ---------------------------------------------------------------- artifacts

$SetupPath = Join-Path $OutDir $SetupName
$ServerPath = Join-Path $OutDir $ServerName
$ServerArmPath = Join-Path $OutDir $ServerArmName
$LinuxPath = Join-Path $OutDir $LinuxName

if ($ArtifactsDir) {
    Say "Using the artifacts in $ArtifactsDir"
    foreach ($name in @($SetupName, $ServerName, $ServerArmName, $LinuxName)) {
        $source = Join-Path $ArtifactsDir $name
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "$source is missing." }
        Copy-Item -LiteralPath $source -Destination (Join-Path $OutDir $name) -Force
    }
} elseif ($DryRun) {
    Say 'Dry run: using placeholder artifacts (random bytes, not a real installer)'
    $random = [byte[]]::new(512KB)
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($random)
    [IO.File]::WriteAllBytes($SetupPath, $random)
    $stage = Join-Path $OutDir 'server-placeholder'
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Set-Content -LiteralPath (Join-Path $stage 'overlan-server') -Value 'placeholder'
    Copy-Item (Join-Path $Root 'packaging\linux\overlan-server.sh'), (Join-Path $Root 'packaging\linux\overlan-server.service') $stage
    # Windows' own bsdtar: a tar from Git for Windows reads "F:" as a remote host.
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
    if (-not (Test-Path -LiteralPath $tar)) { $tar = 'tar' }
    Run $tar -czf $ServerPath -C $stage .
    Copy-Item -LiteralPath $ServerPath -Destination $ServerArmPath -Force
    Remove-Item -Recurse -Force $stage
    $stage = Join-Path $OutDir 'linux-placeholder'
    $files = Join-Path $stage 'overlan'
    New-Item -ItemType Directory -Force -Path $files | Out-Null
    foreach ($name in 'overlan', 'overlan-service', 'overlan-play') { Set-Content -LiteralPath (Join-Path $files $name) -Value 'placeholder' }
    Copy-Item (Join-Path $Root 'packaging\linux\overlan.sh'), (Join-Path $Root 'packaging\linux\overlan.service'), (Join-Path $Root 'packaging\linux\overlan.desktop'), (Join-Path $Root 'assets\icon\overlan.png') $files
    Run $tar -czf $LinuxPath -C $stage overlan
    Remove-Item -Recurse -Force $stage
} else {
    Say 'Waiting for the Build workflow of the tag'
    $commit = (Invoke-Git rev-parse "refs/tags/$Tag^{commit}") | Select-Object -First 1
    $runId = $null
    for ($i = 0; $i -lt 30 -and -not $runId; $i++) {
        $runs = Run gh run list --workflow build.yml --event push --limit 20 --json 'databaseId,headBranch,headSha' | ConvertFrom-Json
        $match = @($runs | Where-Object { $_.headBranch -ceq $Tag -and $_.headSha -ceq $commit }) | Select-Object -First 1
        if ($match) { $runId = $match.databaseId } else { Start-Sleep -Seconds 4 }
    }
    if (-not $runId) { throw "No Build run appeared for $Tag. Look at the Actions tab; the tag is already pushed." }
    try {
        Run gh run watch $runId --exit-status | Out-Host
    } catch {
        throw "The Build workflow failed or could not be watched. Check run $runId first (gh run view $runId). If it failed for a reason outside the code (a network timeout), run it again (gh run rerun $runId --failed) and finish with -Resume. Only if the build failed, remove the tag with: git push origin :refs/tags/$Tag; git tag -d $Tag, then fix the problem on $ReleaseBranch and release the next version number ($Version is already used there)`n$_"
    }
    Say 'Downloading the build artifacts'
    $download = Join-Path $OutDir 'artifacts'
    if (Test-Path $download) { Remove-Item -Recurse -Force $download }
    Run gh run download $runId --name Overlan-Setup --dir (Join-Path $download 'setup')
    Run gh run download $runId --name overlan-server-tarball --dir (Join-Path $download 'server')
    Run gh run download $runId --name overlan-server-tarball-aarch64 --dir (Join-Path $download 'server-arm')
    Run gh run download $runId --name overlan-linux-tarball --dir (Join-Path $download 'linux')
    Copy-Item (Join-Path $download "setup\$SetupName") $SetupPath -Force
    Copy-Item (Join-Path $download "server\$ServerName") $ServerPath -Force
    Copy-Item (Join-Path $download "server-arm\$ServerArmName") $ServerArmPath -Force
    Copy-Item (Join-Path $download "linux\$LinuxName") $LinuxPath -Force
    # The symbols stay on this PC only: they turn members' crash reports
    # into files and lines.
    $symbols = Join-Path $env:USERPROFILE ".overlan\symbols\$Tag"
    try {
        Run gh run download $runId --name overlan-symbols-windows-x86_64 --dir $symbols
        Say "Symbols kept in $symbols"
    } catch {
        Write-Warning "The symbols of $Tag could not be downloaded: $_"
    }
}

# A wrong build here would be signed and shipped to every PC.
# Windows may pad the version with spaces or a fourth part.
$fileVersion = "$((Get-Item -LiteralPath $SetupPath).VersionInfo.FileVersion)".Trim() -creplace '^(\d+\.\d+\.\d+)\.0$', '$1'
if (-not $DryRun -and $fileVersion -cne $Version) {
    throw "$SetupName reports version $fileVersion, expected $Version."
}

# ---------------------------------------------------------------- manifest

Say 'Signing latest.json'
$ManifestPath = Join-Path $OutDir 'latest.json'
$sign = @('run', '--quiet', '--manifest-path', $cargoToml, '-p', 'overlan-sign', '--')
if ($Nightly) { $sign += '--nightly' }
Run cargo @sign manifest --version $Version --installer $SetupPath --notes-file $NotesPath --out $ManifestPath --key $KeyPath
Run cargo @sign verify $ManifestPath --installer $SetupPath

# `sha256sum -c` format, checked by the Linux scripts' `update` command.
function Write-Checksum([string]$Path) {
    $hash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    $name = Split-Path -Leaf $Path
    [IO.File]::WriteAllText("$Path.sha256", "$hash  $name`n", [Text.UTF8Encoding]::new($false))
    "$Path.sha256"
}
$ServerChecksum = Write-Checksum $ServerPath
$ServerArmChecksum = Write-Checksum $ServerArmPath
$LinuxChecksum = Write-Checksum $LinuxPath

$assets = @($SetupPath, $ManifestPath, $ServerPath, $ServerChecksum, $ServerArmPath, $ServerArmChecksum, $LinuxPath, $LinuxChecksum)
Say 'Release files:'
$assets | ForEach-Object { '    {0}  ({1:N0} bytes)' -f $_, (Get-Item -LiteralPath $_).Length } | Out-Host

# ---------------------------------------------------------------- release

$title = if ($Nightly) { "Overlan $Version Nightly" } else { "Overlan $Version" }
if ($DryRun) {
    Say "Dry run: local files for $Tag in $OutDir. Nothing pushed or released."
    return
}

function Assert-Prerelease([string]$Name) {
    $release = Run gh release view $Name --repo $ReleasesRepo --json 'tagName,isDraft,isPrerelease' | ConvertFrom-Json
    if ($release.tagName -cne $Name -or $release.isDraft -or -not $release.isPrerelease) {
        throw "Expected a published prerelease named $Name."
    }
}

Say "Publishing $Tag in $ReleasesRepo"
if ($Nightly) {
    Run gh release create $Tag --repo $ReleasesRepo --draft --prerelease --latest=false --title $title --notes-file $NotesPath @assets
    Run gh release edit $Tag --repo $ReleasesRepo --draft=false --prerelease --latest=false
    Assert-Prerelease $Tag
} else {
    Run gh release create $Tag --repo $ReleasesRepo --draft --title $title --notes-file $NotesPath @assets
    Run gh release edit $Tag --repo $ReleasesRepo --draft=false --latest
}

# Check the immutable assets before touching the rolling Nightly pointer.
$check = Join-Path $OutDir 'published'
New-Item -ItemType Directory -Force -Path $check | Out-Null
$publicManifest = Join-Path $check 'latest.json'
$publicInstaller = Join-Path $check $SetupName
$base = "https://github.com/$ReleasesRepo/releases"
Invoke-WebRequest -UseBasicParsing "$base/download/$Tag/$SetupName" -OutFile $publicInstaller
function Test-PublishedManifest([string]$Url) {
    Invoke-WebRequest -UseBasicParsing $Url -OutFile $publicManifest
    if ((Get-FileHash $publicManifest).Hash -cne (Get-FileHash $ManifestPath).Hash) {
        throw "The public manifest at $Url does not match the signed $Tag manifest."
    }
    Run cargo @sign verify $publicManifest --installer $publicInstaller
}

if ($Nightly) {
    Test-PublishedManifest "$base/download/$Tag/latest.json"
    # Listing must succeed: a permission or network error is not evidence
    # that this is the first publication.
    $tags = Run gh api --paginate "repos/$ReleasesRepo/releases" --jq '.[].tag_name'
    if ($tags -ccontains 'nightly') {
        Assert-Prerelease 'nightly'
        Run gh release upload nightly --repo $ReleasesRepo $ManifestPath --clobber
    } else {
        Run gh release create nightly --repo $ReleasesRepo --prerelease --latest=false --title 'Overlan Nightly feed' --notes 'Signed manifest for opt-in Nightly clients.' $ManifestPath
    }
    Assert-Prerelease 'nightly'
    Test-PublishedManifest "$base/download/nightly/latest.json"
    Say "Published $Tag to the Nightly feed."
} else {
    Test-PublishedManifest "$base/latest/download/latest.json"
    Say "Overlan $Version is published. Installed apps update themselves within hours."
    Say "To update the VPS: ./overlan-server.sh update  (it fetches $ServerName or $ServerArmName to match the machine)"
}

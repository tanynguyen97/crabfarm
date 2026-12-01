$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/release-versions.ps1"
$root = Split-Path $PSScriptRoot -Parent
$version = '1.2.3-rc.10'
$plan = Get-ReleaseManifestPlan $root $version
if ($plan.Count -ne 9) { throw "Expected nine manifests; got $($plan.Count)." }
foreach ($text in $plan.Values) {
    if ($text -notmatch ('(?m)^version = "' + [regex]::Escape($version) + '"$')) {
        throw 'A package version was not updated.'
    }
    foreach ($dependency in [regex]::Matches($text, '(?m)^crabfarm[^\r\n]*version = "([^"]+)"')) {
        if ($dependency.Groups[1].Value -ne "=$version") { throw 'An internal dependency was not updated.' }
    }
}
$ui = $plan[(Join-Path $root 'ui/Cargo.toml')]
if ($ui -notmatch ('package = "crabfarm-management", version = "=' + [regex]::Escape($version) + '"')) {
    throw 'The aliased UI management dependency was not updated.'
}
if ((Get-ReleaseManifestPlan $root $version | ConvertTo-Json -Compress) -ne ($plan | ConvertTo-Json -Compress)) {
    throw 'The plan must be deterministic and must not edit files.'
}
# Exercise Cargo's lockfile refresh in a disposable workspace, without compiling.
$temporaryRoot = if ($IsWindows) { Join-Path $env:LOCALAPPDATA 'Temp/opencode' } else { [IO.Path]::GetTempPath() }
$temporary = Join-Path $temporaryRoot "crabfarm-release-test-$([guid]::NewGuid())"
$null = New-Item -ItemType Directory -Path $temporary
try {
    foreach ($path in $plan.Keys) {
        $relative = [IO.Path]::GetRelativePath($root, $path)
        $destination = Join-Path $temporary $relative
        $directory = Split-Path $destination -Parent
        $null = New-Item -ItemType Directory -Force -Path (Join-Path $directory 'src')
        [IO.File]::WriteAllText($destination, $plan[$path])
        $source = if ($relative -in @('Cargo.toml', 'ui/Cargo.toml', 'ui\Cargo.toml')) { 'main.rs' } else { 'lib.rs' }
        [IO.File]::WriteAllText((Join-Path $directory "src/$source"), '')
    }
    $null = New-Item -ItemType Directory -Path (Join-Path $temporary 'src/bin')
    foreach ($binary in @('cargo-crabfarm.rs', 'crabfarmd.rs')) {
        [IO.File]::WriteAllText((Join-Path $temporary "src/bin/$binary"), '')
    }
    $originalLock = [IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'))
    [IO.File]::WriteAllText((Join-Path $temporary 'Cargo.lock'), $originalLock)
    Push-Location $temporary
    try {
        & cargo metadata --offline --format-version 1 | Out-Null
        if ($LASTEXITCODE) { throw 'Disposable lockfile refresh failed.' }
        & cargo metadata --offline --locked --format-version 1 | Out-Null
        if ($LASTEXITCODE) { throw 'Refreshed lockfile does not satisfy --locked.' }
    } finally { Pop-Location }
    $lock = [IO.File]::ReadAllText((Join-Path $temporary 'Cargo.lock'))
    $locals = [regex]::Matches($lock, '(?m)^name = "crabfarm(?:-[a-z-]+)?"\r?\nversion = "([^"]+)"')
    if ($locals.Count -ne 9) { throw 'Missing workspace lockfile entries.' }
    foreach ($entry in $locals) {
        if ($entry.Groups[1].Value -ne $version) { throw 'A workspace lockfile version was not updated.' }
    }
    $registryPattern = '(?ms)^\[\[package\]\]\r?\n(?:(?!^\[\[package\]\]).)*?^source = "registry\+.*?(?=^\[\[package\]\]|\z)'
    $before = @([regex]::Matches($originalLock, $registryPattern) | ForEach-Object { $_.Value })
    $after = @([regex]::Matches($lock, $registryPattern) | ForEach-Object { $_.Value })
    if (Compare-Object $before $after) { throw 'Lockfile refresh changed registry dependency entries.' }
} finally { Remove-Item -LiteralPath $temporary -Recurse -Force }
'Release version and lockfile tests passed (no repository files changed or compiled).'

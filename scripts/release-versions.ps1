function Get-ReleaseManifestPlan([string]$Root, [string]$Version) {
    if ($Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$') { throw 'Invalid release version.' }
    $paths = @((Join-Path $Root 'Cargo.toml'), (Join-Path $Root 'ui/Cargo.toml'))
    $paths += Get-ChildItem -LiteralPath (Join-Path $Root 'crates') -Directory |
        Sort-Object Name | ForEach-Object { Join-Path $_.FullName 'Cargo.toml' }
    $plan = [ordered]@{}
    foreach ($path in $paths) {
        $text = [IO.File]::ReadAllText($path)
        $pattern = '(?ms)(^\[package\]\s*\r?\n.*?^version = ")[^"]+(")'
        if (-not [regex]::IsMatch($text, $pattern)) { throw "No package version in $path." }
        $updated = [regex]::Replace($text, $pattern, "`${1}$Version`${2}", 1)
        # Includes the UI's aliased `crabfarm` dependency; external crates stay untouched.
        $updated = [regex]::Replace($updated, '(?m)(^crabfarm(?:-[a-z-]+)?\s*=\s*\{[^\r\n]*?version = ")[^"]+(")', "`${1}=$Version`${2}")
        $plan[$path] = $updated
    }
    return $plan
}

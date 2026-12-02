# AquaShell Compositor - a macOS-inspired shell layer for Windows 10 and 11.
# Copyright (C) 2026 Real3rr0r303YT
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program.  If not, see <https://www.gnu.org/licenses/>.

# Every release updates README.md and the website together with the code.
# This check fails when the version in Cargo.toml is missing from the
# README, the website, the changelog or the installer script, or when a
# screenshot they reference does not exist.
#
#   pwsh scripts/check-docs.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$cargo = Get-Content -Raw 'Cargo.toml'
if ($cargo -notmatch '(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"') {
    throw 'No workspace version in Cargo.toml'
}
$version = "$($Matches[1]).$($Matches[2]).$($Matches[3])"
$short = "$($Matches[1]).$($Matches[2])"

$readme = Get-Content -Raw 'README.md'
$site = Get-Content -Raw 'docs/index.html'
$changelog = Get-Content -Raw 'CHANGELOG.md'
$installer = Get-Content -Raw 'installer/aquashell.iss'

$checks = @(
    @('README.md', $readme, "Download v$version for Windows"),
    @('docs/index.html', $site, "Download v$version for Windows"),
    @('docs/index.html', $site, "Version $short "),
    @('CHANGELOG.md', $changelog, "## $version "),
    @('installer/aquashell.iss', $installer, "/DAppVersion=$version")
)
$failed = $false
foreach ($c in $checks) {
    if (-not $c[1].Contains($c[2])) {
        Write-Host "::error file=$($c[0])::'$($c[2])' is missing. Update $($c[0]) for version $version."
        $failed = $true
    }
}

# Screenshots referenced by the README and the website must exist.
$refs = @()
$refs += [regex]::Matches($readme, 'docs/assets/[\w\-]+\.png') | ForEach-Object { $_.Value }
$refs += [regex]::Matches($site, 'assets/[\w\-]+\.png') | ForEach-Object { 'docs/' + $_.Value }
foreach ($r in ($refs | Sort-Object -Unique)) {
    if (-not (Test-Path $r)) {
        Write-Host "::error::Screenshot $r is referenced but missing."
        $failed = $true
    }
}

if ($failed) { exit 1 }
Write-Host "README.md, docs/index.html, CHANGELOG.md and the installer name version $version."

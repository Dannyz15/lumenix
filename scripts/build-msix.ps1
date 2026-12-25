<#
.SYNOPSIS
Builds the unsigned Lumenix MSIX package for the Microsoft Store.

.DESCRIPTION
Reads the version from Cargo.toml, stages the release build, manifest, icons
and licence files under target\msix\stage, indexes the icons with makepri.exe
and packs everything with makeappx.exe from the newest installed Windows SDK. Microsoft signs the Store upload, so the
default package is unsigned.

.PARAMETER NoStoreFeature
Build without `--features store`. Use this on branches where the Store build
feature is not present yet.

.PARAMETER TestCertThumbprint
Optional thumbprint of a local test certificate. When given, the package is
also copied to dist\lumenix_<semver>_x64.test.msix and signed with signtool.exe.
Never commit the certificate or the signed test package.
#>
[CmdletBinding()]
param(
    [switch]$NoStoreFeature,
    [string]$TestCertThumbprint
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

function ConvertTo-MsixVersion {
    param(
        [Parameter(Mandatory = $true)]
        [string]$SemVer
    )

    $suffixIndex = $SemVer.IndexOfAny([char[]]@('-', '+'))
    if ($suffixIndex -ge 0) {
        if ($suffixIndex -eq $SemVer.Length - 1) {
            throw "Invalid version '$SemVer': the suffix after '-' or '+' is empty."
        }
        $core = $SemVer.Substring(0, $suffixIndex)
    } else {
        $core = $SemVer
    }
    $parts = @($core -split '\.')
    if ($parts.Count -ne 3) {
        throw "Invalid version '$SemVer': expected MAJOR.MINOR.PATCH with an optional suffix."
    }

    $numbers = @()
    foreach ($part in $parts) {
        if ($part -notmatch '^(0|[1-9][0-9]*)$') {
            throw "Invalid version '$SemVer': '$part' is not a valid number."
        }
        $value = 0
        if (-not [int]::TryParse($part, [ref]$value) -or $value -gt 65535) {
            throw "Invalid version '$SemVer': '$part' is outside the MSIX range 0-65535."
        }
        $numbers += $value
    }

    return '{0}.{1}.{2}.0' -f $numbers[0], $numbers[1], $numbers[2]
}

function Find-SdkTool {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ToolName
    )

    $kitsBin = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (-not (Test-Path -LiteralPath $kitsBin -PathType Container)) {
        throw "Windows SDK not found at '$kitsBin'. Install the Windows 10/11 SDK first."
    }

    $versions = Get-ChildItem -LiteralPath $kitsBin -Directory | Sort-Object {
        try {
            [version]$_.Name
        } catch {
            [version]'0.0'
        }
    } -Descending

    foreach ($version in $versions) {
        $toolPath = Join-Path (Join-Path $version.FullName 'x64') $ToolName
        if (Test-Path -LiteralPath $toolPath -PathType Leaf) {
            return $toolPath
        }
    }

    throw "Could not find $ToolName in the Windows SDK under '$kitsBin'. Install the Windows 10/11 SDK."
}

function Read-CargoVersion {
    param(
        [Parameter(Mandatory = $true)]
        [string]$CargoTomlPath
    )

    $lines = Get-Content -LiteralPath $CargoTomlPath
    $inPackage = $false
    foreach ($line in $lines) {
        if ($line -match '^\s*\[([^\]]+)\]\s*$') {
            $inPackage = $Matches[1] -eq 'package'
            continue
        }
        if ($inPackage -and $line -match '^\s*version\s*=\s*"([^"]+)"\s*$') {
            return $Matches[1]
        }
    }
    throw "Could not find [package] version in '$CargoTomlPath'."
}

$cargoToml = Join-Path $repoRoot 'Cargo.toml'
$semver = Read-CargoVersion -CargoTomlPath $cargoToml
$msixVersion = ConvertTo-MsixVersion -SemVer $semver

Push-Location -LiteralPath $repoRoot
try {
    $buildArgs = @('build', '--release', '--locked')
    if (-not $NoStoreFeature) {
        $buildArgs += @('--features', 'store')
    }
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE."
    }

    $stage = Join-Path $repoRoot 'target\msix\stage'
    if (Test-Path -LiteralPath $stage) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
    New-Item -ItemType Directory -Path $stage -Force | Out-Null

    $exe = Join-Path $repoRoot 'target\release\lumenix.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "Release executable not found at '$exe'."
    }
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'lumenix.exe') -Force

    $assetsSource = Join-Path $repoRoot 'packaging\msix\Assets'
    if (-not (Test-Path -LiteralPath $assetsSource -PathType Container)) {
        throw "MSIX assets not found at '$assetsSource'. Run 'cargo run --manifest-path tools/gen-icons/Cargo.toml' first."
    }
    Copy-Item -LiteralPath $assetsSource -Destination $stage -Recurse

    foreach ($licenseName in @('LICENSE-MIT', 'LICENSE-APACHE')) {
        $licensePath = Join-Path $repoRoot $licenseName
        if (-not (Test-Path -LiteralPath $licensePath -PathType Leaf)) {
            throw "Licence file not found at '$licensePath'."
        }
        Copy-Item -LiteralPath $licensePath -Destination (Join-Path $stage $licenseName) -Force
    }

    $manifestPath = Join-Path $repoRoot 'packaging\msix\AppxManifest.xml'
    $manifestTemplate = Get-Content -LiteralPath $manifestPath -Raw
    if (-not $manifestTemplate.Contains('{VERSION}')) {
        throw "Manifest template '$manifestPath' does not contain the {VERSION} placeholder."
    }
    $manifest = $manifestTemplate.Replace('{VERSION}', $msixVersion)
    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
    [System.IO.File]::WriteAllText(
        (Join-Path $stage 'AppxManifest.xml'),
        $manifest,
        $utf8NoBom
    )

    # The manifest names icons without a qualifier (Assets\StoreLogo.png) while the
    # files are StoreLogo.scale-100.png and so on. resources.pri maps one to the
    # other; without it makeappx rejects the manifest.
    $makepri = Find-SdkTool -ToolName 'makepri.exe'
    $priConfig = Join-Path $repoRoot 'target\msix\priconfig.xml'
    & $makepri createconfig /cf $priConfig /dq en-us /o | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "makepri createconfig failed with exit code $LASTEXITCODE."
    }
    # The default config splits scales into resources.scale-*.pri files, which only
    # work in a bundle. Drop that section so one resources.pri covers every size.
    $priXml = [xml](Get-Content -LiteralPath $priConfig -Raw)
    $packaging = $priXml.SelectSingleNode('/resources/packaging')
    if ($null -ne $packaging) {
        [void]$packaging.ParentNode.RemoveChild($packaging)
        $priXml.Save($priConfig)
    }
    & $makepri new /pr $stage /cf $priConfig /mn (Join-Path $stage 'AppxManifest.xml') /of (Join-Path $stage 'resources.pri') /o | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "makepri new failed with exit code $LASTEXITCODE."
    }
    $splitPri = @(Get-ChildItem -LiteralPath $stage -Filter 'resources.*.pri')
    if ($splitPri.Count -gt 0) {
        throw "makepri split the resources into $($splitPri.Count) extra files; expected one resources.pri."
    }

    $makeappx = Find-SdkTool -ToolName 'makeappx.exe'
    $distDir = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
    $packagePath = Join-Path $distDir "lumenix_${semver}_x64.msix"
    & $makeappx pack /o /d $stage /p $packagePath
    if ($LASTEXITCODE -ne 0) {
        throw "makeappx failed with exit code $LASTEXITCODE."
    }
    Write-Host "Built MSIX package: $packagePath"

    if ($PSBoundParameters.ContainsKey('TestCertThumbprint')) {
        if ([string]::IsNullOrWhiteSpace($TestCertThumbprint)) {
            throw '-TestCertThumbprint must be a certificate thumbprint.'
        }
        $testPackage = Join-Path $distDir "lumenix_${semver}_x64.test.msix"
        Copy-Item -LiteralPath $packagePath -Destination $testPackage -Force

        $signtool = Find-SdkTool -ToolName 'signtool.exe'
        & $signtool sign /fd SHA256 /sha1 $TestCertThumbprint $testPackage
        if ($LASTEXITCODE -ne 0) {
            throw "signtool failed with exit code $LASTEXITCODE."
        }
        Write-Host "Signed test package: $testPackage"
    }
} finally {
    Pop-Location
}

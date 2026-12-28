# Build first. The signing password goes only to apksigner via standard input.
[CmdletBinding()]
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
if (-not $env:JAVA_HOME -or -not $env:ANDROID_HOME) {
    throw 'Set JAVA_HOME (JDK 17) and ANDROID_HOME (Android SDK 35).'
}
$java = Join-Path $env:JAVA_HOME 'bin\java.exe'
$tools = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0'
$signer = Join-Path $tools 'lib\apksigner.jar'
$keys = Join-Path $HOME '.android\awok-release'
$store = Join-Path $keys 'awok-release.p12'
$credential = Join-Path $keys 'storepass.dpapi'
foreach ($file in @($java, $signer, $store, $credential)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing file: $file" }
}

$tasks = @(':app:assembleRelease', ':app:testReleaseUnitTest', ':app:lintRelease')
if ($Offline) { $tasks += '--offline' }
& "$PSScriptRoot\gradlew.bat" -p $PSScriptRoot @tasks
if ($LASTEXITCODE -ne 0) { throw 'Release build or checks failed.' }

$out = Join-Path $PSScriptRoot 'app\build\outputs\apk\release'
$metadata = Get-Content -LiteralPath (Join-Path $out 'output-metadata.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($metadata.variantName -cne 'release' -or $metadata.elements.Count -ne 1) {
    throw 'Expected a single release APK.'
}
$artifact = $metadata.elements[0]
if ($artifact.versionName -notmatch '^[0-9A-Za-z][0-9A-Za-z._+-]*$' -or
    $artifact.outputFile -notmatch '^[0-9A-Za-z._+-]+-unsigned\.apk$') {
    throw 'Unexpected release output metadata.'
}
$unsigned = Join-Path $out $artifact.outputFile
$manifest = & "$tools\aapt.exe" dump badging $unsigned
if ($LASTEXITCODE -ne 0 -or -not ($manifest -match "^package: name='cn\.awok\.mobile' ") -or
    ($manifest -match '^application-debuggable')) {
    throw 'Unexpected application ID or debuggable APK.'
}

$signed = Join-Path $out "AWok-Mobile-$($artifact.versionName)-release.apk"
$secret = ConvertTo-SecureString ([IO.File]::ReadAllText($credential))
try {
    [Net.NetworkCredential]::new('awok', $secret).Password |
        & $java -jar $signer sign --ks $store --ks-type PKCS12 --ks-key-alias awok --ks-pass stdin --v4-signing-enabled false --out $signed $unsigned
    if ($LASTEXITCODE -ne 0) { throw 'APK signing failed.' }
} finally {
    $secret.Dispose()
}

# Public certificate fingerprint of the first AWok Mobile release.
$expected = 'd1a3e1988eb4a35b06e24734e58466b60857095eb9e8b493fd8661cbf77110bd'
$cert = & $java -jar $signer verify --print-certs $signed
if ($LASTEXITCODE -ne 0 -or -not ($cert -match "^Signer #1 certificate SHA-256 digest: $expected$")) {
    throw 'APK failed verification or was signed by a different certificate.'
}
& "$tools\zipalign.exe" -c -P 16 4 $signed
if ($LASTEXITCODE -ne 0) { throw 'APK alignment check failed.' }
Write-Output "Verified AWok Mobile release: $signed"

[CmdletBinding()]
param(
    [string]$AppId = 'dev.keel.android',
    [string]$LabelEn,
    [string]$LabelAr,
    [string]$AssetsDir = "$PSScriptRoot/assets",
    [string]$JniLibsDir = "$PSScriptRoot/jniLibs",
    [string]$OutApk = "$PSScriptRoot/build/keel.apk",
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$BuildTools,
    [switch]$TestOnly
)
$ErrorActionPreference = 'Stop'
function Invoke-CheckedTool($tool, [string[]]$arguments) {
    & $tool @arguments
    if ($LASTEXITCODE -ne 0) { throw "$tool exited $LASTEXITCODE" }
}

function Set-AppLabel($path, $label) {
    if (!$label) { return }
    $xml = [xml](Get-Content -LiteralPath $path -Raw -Encoding UTF8)
    $xml.resources.string.InnerText = '"' + $label.Replace('\','\\').Replace('"','\"') + '"'
    $xml.Save($path)
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("keel-" + [guid]::NewGuid())
$src = "$PSScriptRoot/src/dev/keel/android"
$apk = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutApk)
New-Item -ItemType Directory -Path "$work/tests","$work/classes","$work/package/lib/arm64-v8a" | Out-Null
try {
    $tests = @(Get-ChildItem "$PSScriptRoot/test" -Filter '*Test.java' -Recurse)
    if (!$tests.Count) { throw 'No JVM tests found' }
    Invoke-CheckedTool javac (@('--release','11','-encoding','UTF-8','-d',"$work/tests",
        "$src/ButtonMapper.java","$src/CscPacketParser.java","$src/RattleOracle.java",
        "$src/ModelAssetExtractor.java") + $tests.FullName)
    foreach ($test in $tests) {
        Invoke-CheckedTool java @('-cp',"$work/tests","dev.keel.android.$($test.BaseName)")
    }
    if ($TestOnly) { return }
    if (!$Sdk) { $Sdk = $env:ANDROID_SDK_ROOT }
    if (!$Sdk) { throw 'Set ANDROID_HOME or ANDROID_SDK_ROOT, or pass -Sdk' }
    if (!$BuildTools) {
        $BuildTools = Get-ChildItem -LiteralPath "$Sdk/build-tools" -Directory |
            Where-Object { $_.Name -match '^\d+\.\d+\.\d+$' } |
            Sort-Object { [version]$_.Name } -Descending |
            Select-Object -First 1 -ExpandProperty Name
        if (!$BuildTools) { throw 'Install Android SDK Build Tools 35.0.0 or newer, or pass -BuildTools' }
        if ([version]$BuildTools -lt [version]'35.0.0') {
            Write-Warning "Using Build Tools $BuildTools. Install 35.0.0 or newer for JDK 21/25."
        }
    }
    $tools = "$Sdk/build-tools/$BuildTools"
    $platform = "$Sdk/platforms/android-34/android.jar"
    $aapt = "$tools/aapt2.exe"
    $abi = Join-Path $JniLibsDir 'arm64-v8a'
    if (!(Test-Path -LiteralPath "$abi/libkeel_android.so" -PathType Leaf)) {
        throw 'Expected arm64-v8a/libkeel_android.so under JniLibsDir'
    }
    Copy-Item -LiteralPath "$PSScriptRoot/res" -Destination "$work/res" -Recurse
    Set-AppLabel "$work/res/values/strings.xml" $LabelEn
    Set-AppLabel "$work/res/values-ar/strings.xml" $LabelAr
    Invoke-CheckedTool $aapt @('compile','--dir',"$work/res",'-o',"$work/res.zip")
    Invoke-CheckedTool $aapt @('link','-I',$platform,'--manifest',"$PSScriptRoot/AndroidManifest.xml",
        '--rename-manifest-package',$AppId,'-o',"$work/base.apk","$work/res.zip")
    $sources = Get-ChildItem -LiteralPath $src -Filter '*.java'
    Invoke-CheckedTool javac (@('--release','11','-encoding','UTF-8','-classpath',$platform,
        '-d',"$work/classes") + $sources.FullName)
    Invoke-CheckedTool jar @('cf',"$work/classes.jar",'-C',"$work/classes",'.')
    Invoke-CheckedTool java @('-cp',"$tools/lib/d8.jar",'com.android.tools.r8.D8','--min-api','26',
        '--lib',$platform,'--output',"$work/package","$work/classes.jar")
    if (Test-Path -LiteralPath $AssetsDir -PathType Container) {
        Copy-Item -LiteralPath $AssetsDir -Destination "$work/package/assets" -Recurse
    } elseif ($PSBoundParameters.ContainsKey('AssetsDir')) { throw 'AssetsDir missing' }
    $fonts = "$PSScriptRoot/../../crates/keel-render/assets/fonts"
    [IO.Directory]::CreateDirectory("$work/package/assets/keel-fonts") | Out-Null
    Copy-Item -LiteralPath "$fonts/Cairo-Bold.ttf","$fonts/Cairo-Black.ttf","$fonts/OFL.txt" -Destination "$work/package/assets/keel-fonts"
    Get-ChildItem -LiteralPath $abi -File -Filter '*.so' |
        Copy-Item -Destination "$work/package/lib/arm64-v8a"
    Invoke-CheckedTool jar @('uf0',"$work/base.apk",'-C',"$work/package",'.')
    Invoke-CheckedTool "$tools/zipalign.exe" @('-f','-p','4',"$work/base.apk","$work/aligned.apk")

    # Local test signing only. Keep the generated key out of the source tree.
    $passName = 'KEEL_' + [guid]::NewGuid().ToString('N')
    [Environment]::SetEnvironmentVariable($passName, [guid]::NewGuid().ToString('N'))
    Invoke-CheckedTool keytool @('-genkeypair','-keystore',"$work/local.p12",'-alias','local',
        '-storepass:env',$passName,'-keyalg','RSA','-keysize','2048','-validity','365',
        '-dname','CN=Keel Development')
    $signer = "$tools/lib/apksigner.jar"
    Invoke-CheckedTool java @('-jar',$signer,'sign','--ks',"$work/local.p12",'--ks-pass',
        "env:$passName",'--out',"$work/signed.apk","$work/aligned.apk")
    Invoke-CheckedTool java @('-jar',$signer,'verify','--verbose',"$work/signed.apk")
    Invoke-CheckedTool "$tools/zipalign.exe" @('-c','-p','4',"$work/signed.apk")
    $manifest = Invoke-CheckedTool $aapt @('dump','xmltree',"$work/signed.apk",'--file','AndroidManifest.xml')
    if (!($manifest -match 'extractNativeLibs.*(true|0xffffffff)')) { throw 'Native extraction disabled' }
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($apk)) | Out-Null
    Copy-Item -LiteralPath "$work/signed.apk" -Destination $apk -Force
    Write-Output "Verified $apk"
} finally {
    if ($passName) { [Environment]::SetEnvironmentVariable($passName, $null) }
    if ((Resolve-Path -LiteralPath $work).Path -eq [IO.Path]::GetFullPath($work)) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}

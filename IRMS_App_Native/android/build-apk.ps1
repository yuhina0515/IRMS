<#
.SYNOPSIS
Builds the Android APK (arm64-v8a and x86_64): debug-signed by default, release-signed with -Release.

.DESCRIPTION
1. cargo builds libirms_android.so for each ABI with the NDK toolchain.
2. The droidplug (btleplug) and jni-utils Java sources are copied from the exact crate versions in
   Cargo.lock; Peripheral.java gets the MTU request patch below.
3. Gradle packages the APK.

-Release builds the pre-release APK (application id com.irms.app.native, assembleRelease, minify off)
and copies it to build\release\IRMS_Android_<version>.apk with a .sha256 file. It needs
IRMS_ANDROID_KEYSTORE (path of the release .jks) and IRMS_ANDROID_KEYSTORE_PASSWORD in the
environment of this process, and fails before building when either is missing. Optional:
IRMS_ANDROID_KEY_ALIAS (default irms). The password is never written anywhere by this script.

versionCode (release) = ((major * 100 + minor) * 100 + patch) * 100 + slot, so it only grows with
the version. slot: no pre-release = 99, beta.N = N (1-49), rc.N = 50 + N (1-49). Example:
1.3.0-beta.20 -> 1030020; 1.3.0 -> 1030099. Other pre-release shapes are rejected.

Needs: Rust Android targets, Android SDK with NDK, JDK 17+. ANDROID_HOME, NDK_HOME and JAVA_HOME
override the defaults of this workstation.
#>
[CmdletBinding()]
param(
    [string[]]$Abi = @('arm64-v8a', 'x86_64'),
    [int]$MinSdk = 26,
    [switch]$Release
)
$ErrorActionPreference = 'Stop'

$android = $PSScriptRoot
if ($Release) {
    if (-not $env:IRMS_ANDROID_KEYSTORE -or -not (Test-Path -LiteralPath $env:IRMS_ANDROID_KEYSTORE -PathType Leaf)) {
        throw 'Release build: set IRMS_ANDROID_KEYSTORE to the release keystore (.jks) first.'
    }
    if (-not $env:IRMS_ANDROID_KEYSTORE_PASSWORD) {
        throw 'Release build: set IRMS_ANDROID_KEYSTORE_PASSWORD in this process first.'
    }
}
$crate = Split-Path $android -Parent
if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = 'E:\Android\Sdk' }
if (-not $env:NDK_HOME) { $env:NDK_HOME = Join-Path $env:ANDROID_HOME 'ndk\27.0.12077973' }
if (-not $env:JAVA_HOME) { $env:JAVA_HOME = 'C:\Program Files\Microsoft\jdk-21.0.10.7-hotspot' }
$env:ANDROID_NDK_HOME = $env:NDK_HOME
$env:ANDROID_NDK_ROOT = $env:NDK_HOME
$toolchain = Join-Path $env:NDK_HOME 'toolchains\llvm\prebuilt\windows-x86_64'
$bin = Join-Path $toolchain 'bin'
foreach ($path in $env:ANDROID_HOME, $bin, $env:JAVA_HOME) {
    if (-not (Test-Path $path)) { throw "Missing: $path" }
}

$targets = @{ 'arm64-v8a' = 'aarch64-linux-android'; 'x86_64' = 'x86_64-linux-android' }
$meta = cargo metadata --manifest-path (Join-Path $crate 'Cargo.toml') --locked --format-version 1 `
    --filter-platform aarch64-linux-android | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }

# skia-bindings downloads a prebuilt Skia without checking it. Fetch it here, compare it with the
# recorded hash and hand the verified file to its build script. The hashes are the asset digests of
# the rust-skia/skia-binaries release of this version; update both together with the version.
$skiaVersion = '0.153.3'
$skiaCommit = 'b7f043e0b1e2a850e702'
$skiaHashes = @{
    'aarch64-linux-android' = '0d917b608d03632fa8428e00ff715bbe5663f89618893a5e0265ffea3e6cf519'
    'x86_64-linux-android'  = 'a424123841ff47e99270ac836e892686a95f27c814cd026a5bafc2e80df794b1'
}
$locked = @($meta.packages | Where-Object { $_.name -eq 'skia-bindings' }).version
if ($locked -ne $skiaVersion) { throw "skia-bindings is $locked; record the hashes for it (recorded: $skiaVersion)" }
$skiaCache = Join-Path $crate "target\skia-prebuilt\$skiaVersion"
New-Item -ItemType Directory -Force $skiaCache | Out-Null
function Get-VerifiedSkia([string]$Triple) {
    $file = "skia-binaries-$skiaCommit-$Triple-ganesh-gl-jpegd-jpege-pdf-vulkan.tar.gz"
    $path = Join-Path $skiaCache $file
    if (-not (Test-Path $path)) {
        Invoke-WebRequest "https://github.com/rust-skia/skia-binaries/releases/download/$skiaVersion/$file" -OutFile $path
    }
    $hash = (Get-FileHash $path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -ne $skiaHashes[$Triple]) {
        Remove-Item $path
        throw "Skia prebuilt for $Triple has SHA-256 $hash, expected $($skiaHashes[$Triple])"
    }
    return 'file://' + $path.Replace('\', '/')
}

$jniLibs = Join-Path $android 'app\src\main\jniLibs'
if (Test-Path $jniLibs) { Remove-Item $jniLibs -Recurse -Force }
$skiaUrlBefore = $env:SKIA_BINARIES_URL

foreach ($name in $Abi) {
    $triple = $targets[$name]
    if (-not $triple) { throw "Unknown ABI $name" }
    $under = $triple.Replace('-', '_')
    $clang = Join-Path $bin "$triple$MinSdk-clang.cmd"
    Set-Item "env:CC_$under" $clang
    Set-Item "env:CXX_$under" (Join-Path $bin "$triple$MinSdk-clang++.cmd")
    Set-Item "env:AR_$under" (Join-Path $bin 'llvm-ar.exe')
    Set-Item "env:CARGO_TARGET_$($under.ToUpper())_LINKER" $clang
    # A changed URL makes the build script run again and unpack the verified file.
    $env:SKIA_BINARIES_URL = Get-VerifiedSkia $triple
    $env:FORCE_SKIA_BUILD = $null
    Write-Host "== cargo ($name)"
    # The shared object is the library target built as a cdylib; desktop builds keep it an rlib.
    cargo rustc --manifest-path (Join-Path $crate 'Cargo.toml') --locked --target $triple `
        --profile android-dev --lib --crate-type cdylib
    if ($LASTEXITCODE -ne 0) { throw "cargo failed for $name" }
    $out = Join-Path $jniLibs $name
    New-Item -ItemType Directory -Force $out | Out-Null
    $lib = Join-Path $crate "target\$triple\android-dev\libirms_app_native.so"
    Copy-Item $lib (Join-Path $out 'libirms_android.so')
    & (Join-Path $bin 'llvm-strip.exe') --strip-unneeded (Join-Path $out 'libirms_android.so')
    # The C++ runtime ships with the app when the library links it dynamically (Skia).
    $needed = & (Join-Path $bin 'llvm-readelf.exe') -d $lib
    if ($needed -match 'libc\+\+_shared\.so') {
        Copy-Item (Join-Path $toolchain "sysroot\usr\lib\$triple\libc++_shared.so") $out
    }
}

$env:SKIA_BINARIES_URL = $skiaUrlBefore

# Java glue, from the crate versions this build actually links.
$generated = Join-Path $android 'app\build\irms-generated'
if (Test-Path $generated) { Remove-Item $generated -Recurse -Force }
$java = Join-Path $generated 'java'
New-Item -ItemType Directory -Force $java, (Join-Path $generated 'res\drawable-nodpi') | Out-Null
foreach ($source in @(
        @{ Crate = 'btleplug'; Path = 'src\droidplug\java\src\main\java' },
        @{ Crate = 'jni-utils'; Path = 'java\src\main\java' })) {
    $package = @($meta.packages | Where-Object { $_.name -eq $source.Crate })
    if ($package.Count -ne 1) { throw "Expected one $($source.Crate) package, found $($package.Count)" }
    $from = Join-Path (Split-Path $package[0].manifest_path -Parent) $source.Path
    Copy-Item (Join-Path $from '*') $java -Recurse -Force
}
Copy-Item (Join-Path $crate 'ui\assets\icon.png') (Join-Path $generated 'res\drawable-nodpi\ic_launcher.png')

# btleplug 0.11 never asks for a larger ATT MTU, so Android would cut every notification to 20 bytes
# (the sensor packets are about 54). Request it right after connecting. Each anchor must match once.
$peripheral = Join-Path $java 'com\nonpolynomial\btleplug\android\impl\Peripheral.java'
$text = (Get-Content $peripheral -Raw) -replace "`r`n", "`n"
function Edit-Once([string]$Text, [string]$Pattern, [string]$Replacement) {
    $count = [regex]::Matches($Text, $Pattern).Count
    if ($count -ne 1) { throw "Peripheral.java patch: expected one match of '$Pattern', found $count" }
    return [regex]::Replace($Text, $Pattern, $Replacement)
}
$text = Edit-Once $text '(?m)^(\s*)if \(newState == BluetoothGatt\.STATE_CONNECTED\) \{\n\s*Peripheral\.this\.wakeCommand\(future, null\);\n\s*\}\n\s*\}\);\n\s*\}\n' @'
$1if (newState == BluetoothGatt.STATE_CONNECTED) {
$1    if (!gatt.requestMtu(517)) {
$1        Peripheral.this.wakeCommand(future, null);
$1    }
$1}
                            });
                        }

                        @Override
                        public void onMtuChanged(BluetoothGatt gatt, int mtu, int status) {
                            Peripheral.this.asyncWithFuture(future, () -> Peripheral.this.wakeCommand(future, null));
                        }

'@
$text = Edit-Once $text '(?m)^    private class Callback extends BluetoothGattCallback \{\n' @'
    private class Callback extends BluetoothGattCallback {
        @Override
        public void onMtuChanged(BluetoothGatt gatt, int mtu, int status) {
            android.util.Log.i("IRMS", "MTU " + mtu + " status " + status);
            synchronized (Peripheral.this) {
                if (Peripheral.this.commandCallback != null) {
                    // A command that does not wait for the MTU ignores it (BluetoothGattCallback default).
                    Peripheral.this.commandCallback.onMtuChanged(gatt, mtu, status);
                }
            }
        }


'@
Set-Content $peripheral $text -NoNewline

$version = ($meta.packages | Where-Object { $_.name -eq 'irms_app_native' }).version
function Get-VersionCode([string]$Version) {
    if ($Version -notmatch '^(\d{1,2})\.(\d{1,2})\.(\d{1,2})(?:-(beta|rc)\.(\d{1,2}))?$') {
        throw "Version '$Version' does not fit the versionCode scheme (major.minor.patch[-beta.N|-rc.N])"
    }
    $slot = 99
    if ($Matches[4] -eq 'beta') { $slot = [int]$Matches[5] }
    elseif ($Matches[4] -eq 'rc') { $slot = 50 + [int]$Matches[5] }
    if ($slot -lt 1 -or $slot -gt 99) { throw "Pre-release number out of range in '$Version'" }
    return ((([int]$Matches[1] * 100 + [int]$Matches[2]) * 100 + [int]$Matches[3]) * 100 + $slot)
}
Write-Host "== gradle"
Push-Location $android
try {
    if ($Release) {
        $code = Get-VersionCode $version
        & .\gradlew.bat --no-daemon "-PirmsVersion=$version" "-PirmsRelease=true" "-PirmsVersionCode=$code" :app:assembleRelease
    }
    else {
        & .\gradlew.bat --no-daemon "-PirmsVersion=$version" :app:assembleDebug
    }
    if ($LASTEXITCODE -ne 0) { throw 'gradle failed' }
}
finally { Pop-Location }
if ($Release) {
    $built = Join-Path $android 'app\build\outputs\apk\release\app-release.apk'
    $outDir = Join-Path $android 'build\release'
    New-Item -ItemType Directory -Force $outDir | Out-Null
    $apk = Join-Path $outDir "IRMS_Android_$version.apk"
    Copy-Item $built $apk -Force
    $hash = (Get-FileHash $apk -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$apk.sha256", "$hash  $(Split-Path $apk -Leaf)`n")
    Write-Host "SHA-256: $hash  versionCode: $code"
}
else {
    $apk = Join-Path $android 'app\build\outputs\apk\debug\app-debug.apk'
}
Write-Host "APK: $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"
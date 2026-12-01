<#
.SYNOPSIS
Builds the debug-signed Android APK (arm64-v8a and x86_64).

.DESCRIPTION
1. cargo builds libirms_android.so for each ABI with the NDK toolchain.
2. The droidplug (btleplug) and jni-utils Java sources are copied from the exact crate versions in
   Cargo.lock; Peripheral.java gets the MTU request patch below.
3. Gradle packages the APK.

Needs: Rust Android targets, Android SDK with NDK, JDK 17+. ANDROID_HOME, NDK_HOME and JAVA_HOME
override the defaults of this workstation.
#>
[CmdletBinding()]
param(
    [string[]]$Abi = @('arm64-v8a', 'x86_64'),
    [int]$MinSdk = 26
)
$ErrorActionPreference = 'Stop'

$android = $PSScriptRoot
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
$jniLibs = Join-Path $android 'app\src\main\jniLibs'
if (Test-Path $jniLibs) { Remove-Item $jniLibs -Recurse -Force }

foreach ($name in $Abi) {
    $triple = $targets[$name]
    if (-not $triple) { throw "Unknown ABI $name" }
    $under = $triple.Replace('-', '_')
    $clang = Join-Path $bin "$triple$MinSdk-clang.cmd"
    Set-Item "env:CC_$under" $clang
    Set-Item "env:CXX_$under" (Join-Path $bin "$triple$MinSdk-clang++.cmd")
    Set-Item "env:AR_$under" (Join-Path $bin 'llvm-ar.exe')
    Set-Item "env:CARGO_TARGET_$($under.ToUpper())_LINKER" $clang
    Write-Host "== cargo ($name)"
    cargo build --manifest-path (Join-Path $crate 'Cargo.toml') --locked --target $triple `
        --profile android-dev --features android-app --example irms_android
    if ($LASTEXITCODE -ne 0) { throw "cargo failed for $name" }
    $out = Join-Path $jniLibs $name
    New-Item -ItemType Directory -Force $out | Out-Null
    $lib = Join-Path $crate "target\$triple\android-dev\examples\libirms_android.so"
    Copy-Item $lib (Join-Path $out 'libirms_android.so')
    & (Join-Path $bin 'llvm-strip.exe') --strip-unneeded (Join-Path $out 'libirms_android.so')
    # The C++ runtime ships with the app when the library links it dynamically (Skia).
    $needed = & (Join-Path $bin 'llvm-readelf.exe') -d $lib
    if ($needed -match 'libc\+\+_shared\.so') {
        Copy-Item (Join-Path $toolchain "sysroot\usr\lib\$triple\libc++_shared.so") $out
    }
}

# Java glue, from the crate versions this build actually links.
$meta = cargo metadata --manifest-path (Join-Path $crate 'Cargo.toml') --locked --format-version 1 `
    --filter-platform aarch64-linux-android | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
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
Write-Host "== gradle"
Push-Location $android
try {
    & .\gradlew.bat --no-daemon "-PirmsVersion=$version" :app:assembleDebug
    if ($LASTEXITCODE -ne 0) { throw 'gradle failed' }
}
finally { Pop-Location }
$apk = Join-Path $android 'app\build\outputs\apk\debug\app-debug.apk'
Write-Host "APK: $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"

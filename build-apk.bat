@echo off
rem Builds a debug-signed APK into android\app\build\outputs\apk\debug\.
rem   build-apk.bat           -> arm64-v8a only (phone)
rem   build-apk.bat x86_64    -> x86_64 only (Android emulator on this PC)
setlocal
cd /d "%~dp0"

set "ABI=arm64-v8a"
if /i "%~1"=="x86_64" set "ABI=x86_64"

set "JAVA_HOME=C:\Program Files\Android\Android Studio\jbr"
set "ANDROID_HOME=%LOCALAPPDATA%\Android\Sdk"
set "ANDROID_SDK_ROOT=%ANDROID_HOME%"
set "ANDROID_NDK_HOME=%ANDROID_HOME%\ndk\28.2.13676358"
set "ANDROID_NDK_ROOT=%ANDROID_NDK_HOME%"
set "CARGO_TARGET_DIR=%~dp0target\android"
set "PATH=%JAVA_HOME%\bin;%PATH%"

echo [1/2] Building libx_police.so for %ABI%...
cargo ndk -t %ABI% -P 31 -o android\app\src\main\jniLibs build --release --lib
if errorlevel 1 goto fail

echo [2/2] Packaging debug APK for %ABI%...
call "%~dp0android\gradlew.bat" -p "%~dp0android" -PxpoliceAbis=%ABI% assembleDebug
if errorlevel 1 goto fail

echo.
echo APK: %~dp0android\app\build\outputs\apk\debug\app-debug.apk
exit /b 0

:fail
echo BUILD FAILED.
exit /b 1

@echo off
cd /d "%~dp0"
echo start > build.log
cargo build --release >> build.log 2>&1 || goto end
target\release\bobina.exe --quit
copy /y target\release\bobina.exe bobina.exe >> build.log
bobina.exe --check check.txt
start "" bobina.exe
:end
echo done >> build.log

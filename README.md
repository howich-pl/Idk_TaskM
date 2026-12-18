# Rust Task Manager

A Windows x64 process and performance monitor written in Rust with egui/eframe.

## Build on GitHub (no Rust installation required on your PC)

1. Create a GitHub repository and upload the **contents** of this folder (so `Cargo.toml` is at the repository root).
2. Open the **Actions** tab. If prompted, enable GitHub Actions for the repository.
3. The workflow `Build Windows EXE` runs on every push to `main`/`master`. You can also start it manually with **Run workflow**.
4. Open the completed workflow run and download the artifact `Rust-Task-Manager-Windows-x64`.
5. Extract the downloaded ZIP and run `rust-task-manager.exe` on Windows 10/11 x64.

To publish a GitHub Release, push a version tag such as `v1.0.0`. The workflow attaches the executable to that release.

## Optional integrations

- NVIDIA telemetry uses NVML and therefore requires a compatible NVIDIA driver/runtime.
- Storage temperatures are read through the Windows Storage Temperature API, with NVMe SMART as a fallback. NVIDIA GPU temperature is read through NVML. Windows WMI/ACPI thermal zones are queried natively for sensors exposed by the firmware. No HWiNFO process or Shared Memory service is used. Sensor availability depends on the storage driver, GPU driver, and motherboard firmware; an unavailable reading is reported as a device/driver status rather than automatically being labelled as an administrator-permission issue.
- FPS collection depends on the external PresentMon executable being available as described in the in-app help. It is not bundled here.
- Some process operations and low-level device requests can still be denied by Windows or a device driver. Running as Administrator does not guarantee that every device exposes a temperature sensor.

## Important

The first GitHub Actions build is the compile check. If it fails, open the failed run and copy the first Rust compiler error (the first `error[E...]` and its following lines) for diagnosis. A successful build confirms compilation, not that every hardware sensor or overlay works on every PC; those need runtime testing.

## Исправления управления процессами и окна (2026-12)
- Команды завершения, приостановки, возобновления, приоритета и CPU affinity теперь возвращают и показывают реальные ошибки Win32/NTSTATUS вместо общего сообщения.
- Завершение дерева больше не зависит от ProcCache (который может не иметь метрик защищённых процессов); дерево строится по снимку PID/PPID.
- Массовое переключение заморозки корректно обрабатывает смешанное выделение: уже замороженные процессы возобновляются, остальные приостанавливаются.
- Таблица процессов поддерживает горизонтальную и вертикальную прокрутку; окно остаётся изменяемым по размеру и имеет меньший минимальный размер.

Примечание: сборка и проверка действий на Windows требуют Windows + Rust toolchain. Иконки приложений в этом наборе исходников всё ещё используют текстовые заглушки; полноценное извлечение и кэширование shell-иконок требует отдельной реализации и проверки на Windows.

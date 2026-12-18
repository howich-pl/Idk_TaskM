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
- CPU/motherboard sensor readings use HWiNFO Shared Memory when HWiNFO is installed, running, and Shared Memory Support is enabled.
- FPS collection depends on the external PresentMon executable being available as described in the in-app help. It is not bundled here.
- Some process operations and NVMe access may require running the app as Administrator. Access can still be denied for protected/system processes.

## Important

The first GitHub Actions build is the compile check. If it fails, open the failed run and copy the first Rust compiler error (the first `error[E...]` and its following lines) for diagnosis. A successful build confirms compilation, not that every hardware sensor or overlay works on every PC; those need runtime testing.

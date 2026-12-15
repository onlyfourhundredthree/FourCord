# FourCord

Windows client modification and plugin runtime for **Discord Phoenix** (Desktop).

## Usage

1. Download the latest `FourCord-windows-x86_64` artifact from **GitHub Actions** (`build-desktop`).
2. Extract `FourCord.exe` and `FourCord.dll` into the same folder.
3. Run `FourCord.exe` — it detects the adjacent `FourCord.dll` and injects it directly into Discord Phoenix on Windows.

## Building (GitHub Actions)

Builds and unit tests run automatically on `windows-latest` via [`.github/workflows/build-desktop.yml`](.github/workflows/build-desktop.yml):

```sh
cargo test -p phoenix-hook -p phoenix-sigs -p phoenix-themes -p phoenix-ui-desktop
cargo build --release -p phoenix-loader -p phoenix-inject -p sigscan
```

Outputs:
- `FourCord.exe` — Windows launcher and injector
- `FourCord.dll` — Injected runtime library
- `sigscan.exe` — Binary signature scanner for Discord Phoenix

## License

Licensed under [EUPL-1.2](LICENSE). Not affiliated with Discord.

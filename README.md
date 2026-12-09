# Zenflow

Профили производительности Linux с терминальной панелью, мониторингом CPU/GPU и автоматическим выбором режима по нагрузке и температуре.

[English ↓](#english)

## Возможности

| Режим | Поведение |
| --- | --- |
| Chill | Экономичные настройки CPU и пониженный лимит мощности GPU |
| Active | Баланс энергопотребления и производительности |
| Turbo | Производительные настройки CPU и повышенный лимит мощности GPU |
| Auto | Выбор профиля по нагрузке, активным процессам и нагреву |

Поддерживаются CPU с Linux cpufreq, NVIDIA и AMD Radeon. Для AMD доступны мониторинг и лимит мощности через `amdgpu`; разгон AMD и управление вентиляторами не реализованы. Есть интеграции с Waybar/Hyprland и карточка для DarkShadow.

В текущем коде Auto ограничивает режим до Active при GPU ≥75°C или CPU ≥85°C, до Chill — при ≥83°C / ≥95°C. Возврат к Turbo разрешён после охлаждения до ≤68°C / ≤78°C. Пропавшие показания не считаются охлаждением.

## Установка

Готовая **предварительная версия v0.1.0-dev.2** для Linux x86_64:

```sh
curl -fsSL https://github.com/erskrayy/zenflow/releases/download/v0.1.0-dev.2/install.sh | bash
```

Нужны Bash, curl, tar, sha256sum, Python 3.11+, polkit (`pkexec`) и util-linux (`flock`); для NVIDIA — драйвер и `nvidia-smi`. Установщик проверяет SHA-256, запрашивает права администратора и сохраняет существующие профили. Настройки железа при установке не применяются.

**Ветка `master` новее этого релиза:** поддержка AMD, авторизация на сеанс, температурные ограничения Auto и смещение частоты NVIDIA добавлены после его публикации. Команда выше устанавливает именно опубликованный релиз. Сборка текущего кода описана ниже.

## Использование

```sh
zenflow status       # показатели и выбранный режим
zenflow tui          # терминальная панель
zenflow chill        # также: active, turbo
zenflow auto-panel   # включить Auto и оставить панель открытой
zenflow unlock       # разрешить переключения до выхода из сеанса
```

В TUI: **1 — Chill, 2 — Active, 3 — Turbo, 4 / пробел — Auto**, `r` — обновить, `q` / Esc — выйти. Нажимай цифры **без Ctrl**: терминал может передавать Ctrl+3 как Esc.

`zenflow auto` применяет одну рекомендацию. Для непрерывного переключения оставь привилегированную панель Auto открытой. Обычный пользовательский daemon/service только наблюдает. После закрытия панели последние настройки сохраняются.

## Настройки

Системные профили: `/etc/zenflow/config.toml`. Пользовательские настройки мониторинга: `~/.config/zenflow/config.toml`. Команда `zenflow generate-config` выводит профили для обнаруженного железа.

Для совместимых NVIDIA доступно необязательное смещение ядра **0…+30 МГц** через NVML. Чтобы включить его, добавь `gpu_core_offset_mhz = 30` в `[turbo]` и `gpu_core_offset_mhz = 0` в `[active]` и `[chill]`. Память и напряжение не меняются; в новых профилях разгон по умолчанию не включён. Active/Chill с нулевым смещением снимают разгон. При GPU ≥75°C положительное смещение отклоняется.

Разгон не гарантирует стабильность или прирост FPS. Ручной Turbo не регулирует температуру непрерывно; это делает работающий Auto. Ошибка применения может оставить часть настроек изменённой — автоматического отката нет. AMD проверен на программных фикстурах, без физической Radeon.

## Сборка и интеграции

Нужен Rust с поддержкой edition 2024 и зависимостей из `Cargo.lock`.

```sh
git clone https://github.com/erskrayy/zenflow.git
cd zenflow
cargo build --release --locked
./target/release/zenflow status

# Проверки без изменения настроек железа
cargo test --locked
python3 -I -B -m unittest discover -s tests -p 'test_*.py'
```

Сборка не устанавливает программу. Для привилегированного управления используется защищённая системная копия; не выдавай права root бинарнику в изменяемом пользователем каталоге проекта.

`zenflow hyprland` выводит примеры интеграции, `zenflow waybar --watch` — поток JSON для Waybar. Дополнительные компоненты: [DarkShadow](integrations/darkshadow/), [виджет рабочего стола](scripts/zenflow-desktop-widget.py), [сборка релизного пакета](scripts/package-release.py).

---

## English

Linux performance profiles with a terminal dashboard, CPU/GPU monitoring and workload-aware Auto mode.

- **Chill:** power-saving CPU settings and a lower GPU power cap.
- **Active:** balanced settings. **Turbo:** performance settings and a higher GPU power cap.
- **Auto:** selects a profile using load, active processes and temperature. In current source, it limits the mode to Active at GPU 75°C / CPU 85°C and Chill at 83°C / 95°C; Turbo becomes available again after cooling to 68°C / 78°C.
- Supports Linux cpufreq, NVIDIA and AMD Radeon. AMD provides telemetry and power caps via `amdgpu`; AMD overclocking and fan control are unavailable. Waybar/Hyprland and DarkShadow integrations are included.

### Install and run

```sh
curl -fsSL https://github.com/erskrayy/zenflow/releases/download/v0.1.0-dev.2/install.sh | bash
zenflow tui
```

This installs the **v0.1.0-dev.2 prerelease**, which predates AMD support, session authorization, thermal Auto limits and NVIDIA offsets. Current source is on `master`; build it with `cargo build --release --locked` after cloning this repository. Building does not install it.

The release requires Linux x86_64, Bash, curl, tar, sha256sum, Python 3.11+, polkit and util-linux. NVIDIA also requires its driver and `nvidia-smi`. Installation verifies SHA-256 and preserves existing profiles without applying hardware settings.

TUI keys: **1 Chill, 2 Active, 3 Turbo, 4 / Space Auto**, `r` refresh, `q` / Esc quit. Use digits **without Ctrl**; Ctrl+3 may be received as Esc.

Use `zenflow status` for readings, `zenflow chill|active|turbo` to apply a profile, `zenflow auto-panel` for continuous Auto, and `zenflow unlock` to authorize changes until logout. `zenflow auto` applies one recommendation; an unprivileged daemon/service only monitors. Closing the panel leaves the last settings in place.

System profiles live in `/etc/zenflow/config.toml`; user monitoring settings in `~/.config/zenflow/config.toml`. Optional NVIDIA NVML core offsets are restricted to **0…+30 MHz**: set `gpu_core_offset_mhz = 30` in `[turbo]` and `0` in both `[active]` and `[chill]`. Generated profiles leave offsets unset; voltage and memory clocks are untouched. Positive offsets are rejected at GPU ≥75°C.

Overclocking does not guarantee stability or better performance. Continuous thermal downshifts require running privileged Auto; manual Turbo has no continuous thermal regulation. Failed applications may leave partial changes, with no automatic rollback. AMD support has fixture tests, not physical Radeon validation. Never authorize a user-writable project binary to run as root.

Run `cargo test --locked` and `python3 -I -B -m unittest discover -s tests -p 'test_*.py'` for local checks. Use `zenflow hyprland` for integration examples and `zenflow waybar --watch` for streaming Waybar JSON.

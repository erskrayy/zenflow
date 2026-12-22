# Zenflow

Профили производительности Linux с терминальной панелью, мониторингом CPU/GPU и автоматическим выбором режима по нагрузке и температуре.

[English ↓](#english)

## Возможности

| Режим | Поведение |
| --- | --- |
| Chill | Экономичные настройки CPU и пониженный лимит мощности GPU |
| Active | Штатная динамическая производительность без ограничений Chill; GPU power — vendor default |
| Turbo | Заданный профиль с подтверждённым выигрышем на выбранной нагрузке; закрыт до успешной калибровки |
| Auto | Выбор профиля по нагрузке, активным процессам и нагреву |

Поддерживаются CPU с Linux cpufreq, NVIDIA и AMD Radeon. Для AMD доступны мониторинг и лимит мощности через `amdgpu`; разгон AMD и управление вентиляторами не реализованы. Есть интеграции с Waybar/Hyprland и карточка для DarkShadow.

В текущем коде Auto учитывает общую и устойчивую поядерную загрузку CPU, GPU и активные задачи. Повышение по метрикам требует 5 секунд, по подтверждённому процессу — 600 мс; снижение ждёт не менее 20 секунд. Turbo доступен только с подходящими результатами калибровки. При GPU ≥75°C или CPU ≥85°C действует ограничение до Active, при ≥83°C / ≥95°C — до Chill. Возврат после охлаждения до ≤68°C / ≤78°C; пропавшие показания не считаются охлаждением.

## Установка

**Linux x86_64 / ARM64.** Для установки готовой сборки Rust не нужен. Запускай от обычного пользователя. Окружение рабочего стола не важно: Waybar, Hyprland и DarkShadow необязательны.

**Без интернета:** перенеси на другой ПК `install.sh`, `SHA256SUMS` и `zenflow-<архитектура>-unknown-linux-musl.tar.gz` из одного выпуска. Архив не распаковывай. В папке с этими файлами выполни:

```bash
bash install.sh --offline .
```

**Установка и обновление одной командой** (после публикации нового `install.sh` в `master` и соответствующего выпуска):

```bash
curl -fsSL https://raw.githubusercontent.com/erskrayy/zenflow/master/install.sh | bash
```

Полная установка автоматически создаёт профиль Auto и запускает встроенную калибровку Turbo в терминале. Подключи питание и закрой игры: тест занимает несколько минут и временно нагружает CPU/GPU. При подтверждённом приросте Turbo становится доступен. Действующий результат повторно не измеряется. Для установки только мониторинга передай `--monitor`; настройки обновлений доступны через `zenflow setup`.

При открытии панели ZenFlow проверяет GitHub не чаще раза в сутки, если проверка включена. Под горячими клавишами появятся версия и команда обновления. Если доступен `notify-send`, при обнаружении новой версии появится и системное уведомление. Без сети остаётся последний известный результат. Для обновления закрой панель и повтори команду выше: настройки сохранятся, действующая калибровка будет использована повторно. Выбирается наибольшая версия среди последних 30 выпусков с архивом для твоей архитектуры и SHA256SUMS, включая `-dev.N`. Для фиксированной версии есть `--version vX.Y.Z`.

Установщик сам выбирает архив, проверяет SHA-256 и его содержимое, затем определяет доступные возможности CPU и GPU. Старый выпуск `v0.1.0-dev.2` не содержит этих доработок. Если нужного выпуска ещё нет, используй локальный комплект или [сборку из исходников](#сборка-и-интеграции).

- **Мониторинг:** Bash, стандартные утилиты Linux и Python 3.8+; для загрузки из сети ещё нужен curl. Добавь `--monitor` к локальной команде, чтобы не запрашивать права администратора. Файл устанавливается в `~/.local/share/zenflow/monitor/zenflow`, ссылка в `~/.local/bin/zenflow` создаётся только на свободном месте. Используй путь, который напечатает установщик. Не запускай пользовательскую копию через sudo.
- **Управление профилями:** нужны общие для CPU режимы cpufreq, системный Python 3.11+, polkit (`pkexec`) и util-linux (`flock`). Установщик запросит авторизацию и поставит `/usr/local/bin/zenflow`. Если нет подходящих CPU-политик или системных зависимостей, автоматически установится только мониторинг. Отмена авторизации или ошибка архива прерывает установку. Подсказки по пакетам не запускают пакетный менеджер.
- **Видеокарта необязательна.** NVIDIA требует драйвер и `nvidia-smi`, Radeon — `amdgpu`. Если штатный лимит мощности нельзя точно задать, новые профили управляют только CPU. Когда нет другой активной видеокарты, `status` и `tui` показывают доступные частоту и температуру первой Intel Graphics через DRM, без управления GPU.

При обновлении существующие профили сохраняются. Если допуск Turbo отсутствует или устарел, установщик повторяет калибровку. При ошибке или отсутствии терминала приложение остаётся установленным; тест можно повторить клавишей 3 в системной панели. AI-ключ не требуется.

## Использование

```sh
zenflow status       # показатели и выбранный режим
zenflow tui          # терминальная панель
zenflow chill        # также: active, turbo
zenflow auto-panel   # включить Auto и оставить панель открытой
zenflow unlock       # разрешить переключения до выхода из сеанса
zenflow calibrate --status --json  # только системный допуск Turbo и причина
```

В TUI: **1 — Chill, 2 — Active, 3 — Turbo, 4 / пробел — Auto**, `r` — обновить, `q` / Esc — выйти. Нажимай цифры **без Ctrl**: терминал может передавать Ctrl+3 как Esc.

`zenflow auto` применяет одну рекомендацию. Для непрерывного переключения оставь привилегированную панель Auto открытой. Обычный пользовательский daemon/service только наблюдает. После закрытия панели последние настройки сохраняются.

## Настройки

Системные профили: `/etc/zenflow/config.toml`. Пользовательские настройки мониторинга: `~/.config/zenflow/config.toml`. Команда `zenflow generate-config` выводит профили для обнаруженного железа. Новые профили используют для Active `power.default_limit` NVIDIA или `power1_cap_default` AMD, а не середину диапазона или разрешённый максимум. Существующий конфиг автоматически не переписывается.

Для совместимых NVIDIA доступно необязательное смещение ядра **0…+30 МГц** через NVML. Чтобы включить его, добавь `gpu_core_offset_mhz = 30` в `[turbo]` и `gpu_core_offset_mhz = 0` в `[active]` и `[chill]`. Память и напряжение не меняются; в новых профилях разгон по умолчанию не включён. Active/Chill с нулевым смещением снимают разгон. При GPU ≥75°C положительное смещение отклоняется.

Разгон не гарантирует стабильность или прирост FPS. За температурой непрерывно следит работающий Auto. В ручном Turbo такого контроля нет. AMD проверен на программных моделях, без физической Radeon.

Перед переключением Zenflow сохраняет настройки CPU и запрошенные параметры GPU (лимит мощности, persistence и смещение ядра). Если их нельзя точно сохранить, переключение отменяется до записи. После записи Zenflow сверяет значения с профилем. При ошибке он пытается восстановить исходные значения и сообщает результат проверки. Блокировку частот GPU и очистку кэша отменить нельзя. Положительное смещение не восстанавливается при температуре GPU от 75 °C или без показаний датчика.

## Калибровка Turbo

В системной панели `zenflow tui` нажми **3**. Если допуска нет, подтверди тест клавишей **д** или **y** (Esc — отмена). Только после подтверждения ZenFlow закроет панель на время проверки и запустит встроенную нагрузку от имени пользователя, который открыл её через polkit. Закрой игры и подключи питание перед нажатием. Проверка занимает несколько минут, Ctrl+C отменяет её. При подтверждённом выигрыше ZenFlow попробует включить Turbo и вернётся в панель. Если проверка не прошла, Turbo не включится. Подробный вывод остаётся в терминале после выхода из панели.

**3** без модификаторов при подсказке «Тест» открывает подтверждение. При загрузке GPU до 10% и температуре до 65°C вместо возврата к исходной температуре +2°C допускается стабильность в пределах 1°C за 10 секунд. Если стартовые температуры GPU в паре различаются более чем на 2°C, один раз за калибровку допускается дополнительный прогрев: первый результат отбрасывается. При повторном расхождении тест прекращается. После отмены для нового теста снова нужно подтверждение. Клавиша `t` только включает уже доступный Turbo. Если допуск изменился между отрисовкой панели и нажатием, ZenFlow обновит подсказку и дождётся нового нажатия.

Обычное открытие панели, Auto и пользовательский монитор не запускают нагрузку; полная установка запускает калибровку в терминале. Если допуск уже есть, клавиша 3 включает Turbo без повторного теста. Для ручной калибровки сначала закрой панель. В статической сборке смещение NVIDIA проверяется и применяется через системный Python и NVML драйвера.

Для готового встроенного теста CPU/NVIDIA из обычного терминала выполни:

```sh
sudo /usr/local/libexec/zenflow calibrate --builtin --as-user "$(id -u)"
```

Закрой игры и другие тяжёлые задачи, подключи питание. Будет три пары Active/Turbo: по 20 секунд нагрузки в каждом запуске, плюс подготовка и охлаждение (обычно несколько минут). Прогресс выводится в терминал; Ctrl-C отменяет проверку с восстановлением настроек. Затем проверь `zenflow calibrate --status --json`. Не запускай команду из root-shell: `$(id -u)` должен вернуть твой обычный UID.

Встроенный тест использует Python 3 без сторонних Python-пакетов, проверяет SHA-256 на одном CPU-потоке, а при различиях настроек GPU — матричные вычисления NVIDIA через CUDA/cuBLAS (драйвер и библиотека cuBLAS должны быть установлены). При CPU-only различиях GPU не нагружается. Оценка — скорость CPU либо геометрическое среднее скоростей CPU/GPU; неправильный результат вычислений отклоняется. Это синтетическая нагрузка, её результат не гарантирует прирост FPS. Для AMD и репрезентативных прикладных задач используй свою команду ниже. Если выигрыш недостаточен, Turbo останется закрытым. Тест не подбирает разгон и не исправляет старый конфиг автоматически.

Калибровка сравнивает **уже заданные** `[active]` и `[turbo]` на выбранной тобой реальной benchmark-команде. Автоматического поиска частоты/offset нет. Команда должна завершаться успешно и печатать в stdout ровно один JSON-объект, например `{"score":123.5,"unit":"items/s"}`: score положительный, больше — лучше, unit одинаковый во всех повторах. Логи направляй в stderr. Команда и исходные данные должны быть одинаковыми для обоих профилей; проверка корректности результата — часть benchmark.

Перед запуском явно приведи системный Active к штатному baseline: без CPU frequency cap, экономичного EPP, GPU clock lock или ненулевого offset, с GPU power ровно vendor default. `powersave` допустим как динамический режим на `intel_pstate`/`amd-pstate-epp`; на классических драйверах `powersave` и `conservative` отклоняются. Выбери поддерживаемый динамический governor либо `performance`. Старые профили редактируются пользователем явно; поднятие искусственного Active cap не считается выигрышем Turbo. При использовании EPP или GPU power/offset/persistence задавай значение в обоих профилях, чтобы следующий прогон не наследовал настройки предыдущего.

`trim_memory` и GPU clock locks/reset в Active/Turbo не поддерживаются калибровкой: точный откат этих операций не подтверждается. В старом конфиге с `gpu_persistence` явно укажи `gpu_reset_clocks = false` в обоих профилях. Если stock baseline, телеметрия или точное восстановление недоступны, калибровка отказывает с объяснением.

Запускать следует **установленный защищённый root-owned бинарник**. Из обычного пользовательского терминала, после выбора benchmark и профилей:

```sh
zenflow calibrate --status --json

# Пример: замени путь/аргументы своей репрезентативной benchmark-командой.
# $(id -u) вычисляется обычным пользователем до sudo.
sudo /usr/local/libexec/zenflow calibrate \
  --as-user "$(id -u)" --repeats 3 --timeout-secs 60 \
  -- /absolute/path/to/benchmark --duration-secs 20
```

Root нужен координатору для настроек и блокировок. Benchmark запускается только от явно указанного существующего UID ≠0 со сброшенными группами/GID/UID, очищенным окружением и запретом получения новых привилегий. Он работает из домашнего каталога этого пользователя. Параметр `--timeout-secs` задаёт верхнюю границу одного запуска (10…300 секунд); benchmark сам должен завершиться раньше, но работать не менее 10 секунд. Доступно 3…5 пар с чередованием порядка Active/Turbo и охлаждением между запусками. Суммарный stdout/stderr каждого запуска ограничен 64 KiB.

Каждая пара должна дать >3% выигрыша; средний выигрыш — больше max(3%, удвоенный разброс), разброс — ≤3%. В каждом прогоне нужны ≥20 измерений, CPU <85°C, GPU <75°C и рост температуры между последними четвертями ≤2°C. Для каждого компонента, настройки которого отличаются, нужна собственная нагрузка хотя бы в 25% измерений: CPU — ≥50% на одном ядре, GPU — ≥30%. CPU-only benchmark допускает только CPU-only отличие; GPU offset/лимиты без GPU-нагрузки не подтверждаются.

На время проверки заняты общие блокировки регулятора и применения; уже открытая привилегированная панель/daemon не даст начать калибровку. При успехе, ошибке, timeout, Ctrl-C или SIGTERM процессная группа benchmark останавливается, затем исходные CPU/GPU настройки восстанавливаются и проверяются. Если GPU перегрет или температура потеряна, прежний положительный offset не включается обратно: сообщается ошибка восстановления, Turbo остаётся закрытым. SIGKILL, отключение питания и зависание драйвера не позволяют гарантировать откат.

Допуск хранится в защищённом `/etc/zenflow/calibration.json` и привязан к железу, драйверу/ядру и полным Active/Turbo профилям. Изменения делают старый результат недействительным. Повторный запуск доступен всегда; после начала измерений старый допуск отзывается. CLI, Auto, TUI и shell используют этот допуск. `calibrate --status --json` (также `status --json`) всегда читает защищённый `/etc/zenflow/config.toml` и возвращает `turbo_available` и непустой `turbo_reason`, без benchmark, GPU-команд или сети. Для повторного запуска NIM не нужен; без GPU допустима проверка CPU-only профилей.

Необязательный `--ai` добавь **перед `--`**. Для NVIDIA NIM используется `nvidia/nemotron-3.5-lightning-30b-a3b`; ключ `NVIDIA_API_KEY` храни вне репозитория. Чтобы передать уже настроенную переменную при `sudo`, используй `sudo --preserve-env=NVIDIA_API_KEY /usr/local/libexec/zenflow calibrate ... --ai -- /absolute/path/to/benchmark ...`, если это разрешает локальная политика sudo. AI вызывается только после восстановления и интерпретирует агрегированные score, максимальные температуры и локальный результат; команды, пути, процессы и ключ не отправляются как данные benchmark. Нет ключа/сети или ответ некорректен — решение остаётся локальным. AI не выдаёт допуск, не ищет разгон и не гарантирует стабильность. Успешная калибровка подтверждает измеренный выигрыш только на выбранной нагрузке.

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
- **Active:** stock dynamic performance with vendor-default GPU power. **Turbo:** an explicitly configured profile, unavailable until calibration demonstrates a repeatable gain on the selected workload.
- **Auto:** uses sustained per-core/global CPU demand, GPU load, active processes and temperature. It needs 5 seconds of metric demand or 600 ms of confirmed process demand before upgrading, and at least 20 seconds before downscaling. It limits the mode to Active at GPU 75°C / CPU 85°C and Chill at 83°C / 95°C; measured Turbo can return after cooling to 68°C / 78°C.
- Supports Linux cpufreq, NVIDIA and AMD Radeon. AMD provides telemetry and power caps via `amdgpu`; AMD overclocking and fan control are unavailable. Waybar/Hyprland and DarkShadow integrations are included.

### Install and run

Linux x86_64 and ARM64. Run as a regular user. For offline installation, put `install.sh`, `SHA256SUMS` and the matching `.tar.gz` from the same release in one directory and run this there:

```bash
bash install.sh --offline .
```

**Install or update** once the new installer is on `master` and a matching release is published. Interactive full installation defaults to Auto and runs built-in Turbo calibration when valid evidence is missing. Connect external power and close heavy applications before installing. Repeat the same command to keep your profiles and update. The panel checks GitHub at most daily on launch, including dev releases. Use `zenflow setup` to disable or re-enable checks.

```bash
curl -fsSL https://raw.githubusercontent.com/erskrayy/zenflow/master/install.sh | bash
```

Bash, standard Linux utilities, Python 3.8+ and, for online installs, curl are required. The installer verifies the archive and SHA-256 before probing hardware. Full controls require compatible CPU frequency policies, system Python 3.11+, polkit (`pkexec`) and util-linux (`flock`). Otherwise the installer falls back to a user-only monitor. To explicitly choose it, add `--monitor` to the offline command. Use the printed executable path without sudo, especially if another launcher already exists. Interactive full installation temporarily applies profiles during calibration; failed calibration leaves Turbo unavailable. Noninteractive installation skips calibration. Existing profiles are preserved.

NVIDIA needs the driver and `nvidia-smi`. CPU controls can work independently of GPU power limits. When no primary NVIDIA/AMD backend is present, `status` and `tui` report available Intel Graphics frequency and temperature sensors (read-only).

TUI keys: **1 Chill, 2 Active, 3 Turbo, 4 / Space Auto**, `r` refresh, `q` / Esc quit. Use digits **without Ctrl**; Ctrl+3 may be received as Esc.

Use `zenflow status` for readings, `zenflow chill|active|turbo` to apply a profile, `zenflow auto-panel` for continuous Auto, and `zenflow unlock` to authorize changes until logout. `zenflow auto` applies one recommendation; an unprivileged daemon/service only monitors. Closing the panel leaves the last settings in place.

System profiles live in `/etc/zenflow/config.toml`; user monitoring settings in `~/.config/zenflow/config.toml`. Optional NVIDIA NVML core offsets are restricted to **0…+30 MHz**: set `gpu_core_offset_mhz = 30` in `[turbo]` and `0` in both `[active]` and `[chill]`. Generated profiles leave offsets unset; voltage and memory clocks are untouched. Positive offsets are rejected at GPU ≥75°C.

Overclocking does not guarantee stability or better performance. Continuous thermal downshifts require running privileged Auto. AMD support has fixture tests and awaits physical Radeon validation. Never authorize a user-writable project binary to run as root.

Before switching, Zenflow saves CPU settings and requested GPU power, persistence and core offset values. If it cannot save them exactly, it stops before writing. It reads back the applied settings and attempts a verified rollback on failure. The error includes the recovery outcome. GPU clock locks and cache operations cannot be undone. A positive offset is never restored when the GPU is at or above 75 °C or its temperature is unavailable.

### Calibrate an explicit workload

For the included synthetic CPU/NVIDIA test, run this from an ordinary user terminal:

```sh
sudo /usr/local/libexec/zenflow calibrate --builtin --as-user "$(id -u)"
```

In the installed system panel, press **3** without modifiers when the test is offered, then confirm with **y** or cancel with Esc. The `t` shortcut only selects an already available Turbo profile. If eligibility changes before the key is handled, check the updated prompt and press again. On success the helper requests Turbo, then reopens the panel. Monitoring and Auto never start a benchmark. Close the panel before manual calibration.

Close other heavy applications and connect external power. Three pairs run for 20 seconds per measurement, plus initialization and cooldown; allow several minutes. Ctrl-C cancels and restores settings. Check the result with `zenflow calibrate --status --json`. The built-in workload uses Python 3's standard library for one CPU hashing thread and, when GPU settings differ, NVIDIA CUDA/cuBLAS matrix multiplication. Incorrect computation results discard the score. CPU-only differences do not load the GPU. No extra Python packages are needed; the NVIDIA driver and cuBLAS runtime must already be available for GPU work. The score is CPU throughput or the geometric mean of CPU/GPU throughputs. This synthetic result does not guarantee higher game FPS. AMD and application-specific calibration require a custom benchmark. Interactive full installation runs this workload automatically when valid calibration evidence is missing; existing profiles are preserved.

Edit old system profiles explicitly: Active must have no CPU cap, power-saving EPP, nonzero GPU offset or clock lock, and must use vendor-default GPU power, not an artificial cap or the allowed maximum. Classic `powersave`/`conservative` baselines are rejected; dynamic `powersave` on `intel_pstate`/`amd-pstate-epp` remains valid. EPP/GPU controls must be explicit in both tested profiles. Disable `trim_memory`, GPU clock locks and `gpu_reset_clocks` in both. Profiles are never silently rewritten.

From an ordinary user terminal, after selecting a representative benchmark:

```sh
zenflow calibrate --status --json
sudo /usr/local/libexec/zenflow calibrate \
  --as-user "$(id -u)" --repeats 3 --timeout-secs 60 \
  -- /absolute/path/to/benchmark --duration-secs 20
```

The protected installed coordinator runs as root; the benchmark always drops to the explicit non-root UID with a clean environment and no new privileges, in that user's home. Supply a command that exits successfully after at least 10 seconds and before its 10…300-second timeout. Its only stdout must be `{"score":123.5,"unit":"items/s"}` (higher is better); stderr can contain diagnostics, with a combined 64 KiB limit. The benchmark is responsible for result correctness. Installation uses only the built-in benchmark.

Calibration alternates 3…5 Active/Turbo pairs with cooldown. At ≤10% GPU load and ≤65°C, a 10-second plateau within 1°C can replace cooling to the initial GPU temperature +2°C. GPU starts within a pair must match within 2°C; at most one extra warm-up measurement is allowed per calibration. Each pair needs >3% gain, average gain must exceed max(3%, twice the relative spread), and spread must stay ≤3%. Each run requires ≥20 thermal samples, CPU <85°C, GPU <75°C and ≤2°C rise between its last two quarters. Every changed component needs its own load coverage in ≥25% of samples: ≥50% on one CPU core and/or ≥30% GPU utilization. CPU-only work cannot validate GPU offsets or power changes.

The regulator/application locks exclude competing writes. Workload process groups are stopped and original settings restored and verified on completion, error, timeout, SIGINT or SIGTERM. A hot GPU or missing temperature prevents restoring a positive offset and reports rollback failure with Turbo unavailable. SIGKILL, power loss or a stuck driver cannot guarantee rollback. Evidence in protected `/etc/zenflow/calibration.json` becomes invalid when hardware or profiles change. Recalibration is always available and needs no NIM; CPU-only profiles can run without a GPU. `calibrate --status --json`/`status --json` read protected system configuration and return `turbo_available` plus `turbo_reason` without workload, GPU commands or network access.

Optionally add `--ai` before `--`. NIM uses `nvidia/nemotron-3.5-lightning-30b-a3b`; keep `NVIDIA_API_KEY` outside the repository and, if needed, pass the already-set variable with `sudo --preserve-env=NVIDIA_API_KEY`. After restoration AI receives only aggregate scores, maximum temperatures and the local outcome. It cannot grant Turbo eligibility or search for overclocks. Missing credentials, network failures and invalid replies leave the local result authoritative. Calibration validates the configured profile on the chosen workload; it does not guarantee universal stability.

Run `cargo test --locked` and `python3 -I -B -m unittest discover -s tests -p 'test_*.py'` for local checks. Use `zenflow hyprland` for integration examples and `zenflow waybar --watch` for streaming Waybar JSON.

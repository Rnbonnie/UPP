# UPP — Universal Proton Platform

UPP — эксперимент по запуску UWP-приложений на Linux x86-64.
Цель проекта — выяснить, какую часть Windows Runtime (WinRT) нужно реализовать,
чтобы обычное приложение из Microsoft Store смогло запуститься и открыть окно в Linux.

UPP загружает исполняемые файлы PE64 и библиотеки DLL, связывает их с реализациями
функций Win32, CRT и WinRT и выполняет код приложения на процессоре x86-64.
Для текущих тестов Wine и Valve Proton не требуются.

[Основной репозиторий на git.tatar](https://git.tatar/rnoobb/UPP) · [Зеркало на GitHub](https://github.com/Rnbonnie/UPP)

## Что уже работает

Тестовая Windows-программа запускается на Linux, запрашивает
`Windows.ApplicationModel.Core.CoreApplication` через `RoGetActivationFactory`
и читает свой `Id` из `AppxManifest.xml`. Если поменять идентификатор в манифесте,
программа увидит новое значение. Отдельный тест проверяет загрузку DLL и вызов `DllMain`.

| Приложение | Что удалось проверить |
| --- | --- |
| [Тест WinRT](tests/probe/probe.c) | Получает `ProbeApp` через `CoreApplication.Id` и завершается с кодом 0 |
| Калькулятор Windows 11.2607.0.0 | Запускает среду .NET Native, создаёт XAML `Application`, проходит сборку мусора с остановкой потоков и обработку управляемых исключений. Дальше выполняет управляемый код без выхода к окну |
| [Тест окна Win32](tests/window/window.c) | Открывает окно Wayland, рисует через `StretchDIBits`, получает клавиатуру, мышь и `WM_CLOSE` |
| Minecraft for Windows 1.26.7101.0 | Загружается до главного меню (Ore UI на V8, рендеринг через vkd3d-proton), звук идёт через FMOD и WASAPI. Работает без сети: вход в Xbox Live и запросы HTTPS пока недоступны |

Калькулятору нужен движок `Windows.UI.Xaml`, который входит в Windows и отсутствует
в пакете приложения, поэтому его интерфейс пока не появляется.

### Окна

Окна верхнего уровня Win32 открываются как обычные окна рабочего стола. UPP переводит
события клавиатуры, мыши, изменение размера и закрытие в сообщения `WM_KEYDOWN`, `WM_CHAR`,
`WM_MOUSEMOVE`, `WM_SIZE` и `WM_CLOSE`. Очереди сообщений, `WndProc`, таймеры и
`SendMessage` между потоками работают как в Windows. Изображение выводится через
`StretchDIBits`. Окна UWP на `CoreWindow` пока не поддерживаются.

| Окружение | Как открывается окно |
| --- | --- |
| KDE Plasma, wlroots-композиторы с `xdg-decoration` | Wayland, рамку рисует композитор |
| GNOME, weston и другие без `xdg-decoration` | Wayland, UPP рисует заголовок с кнопками и рамку для изменения размера |
| sway, Hyprland, niri, i3 и другие тайловые | Wayland без заголовка |
| Xfce, Cinnamon, MATE и другие сеансы X11 | X11, рамку рисует оконный менеджер |
| Без графического сеанса | Окна существуют без отображения |

Курсор берётся из `wp_cursor_shape_v1` или из темы `XCURSOR_THEME`.
`ShowCursor(FALSE)` скрывает его над окном.

| Переменная | Значение |
| --- | --- |
| `UPP_BACKEND=wayland\|x11\|headless` | Выбрать способ вывода вместо автоматического |
| `UPP_HEADLESS=1` | Не открывать окна |
| `UPP_CSD=0\|1` | Отключить или включить заголовок UPP |
| `UPP_LIBX11=/путь/libX11.so.6` | Указать libX11, если её не найти обычным способом |

Чтобы попробовать ввод, запустите тестовое окно в интерактивном режиме.

```bash
touch target/window/interactive.txt
./upp run target/window
```

Приложение работает, пока его не закроют. `--timeout N` останавливает его через N секунд
(нужно для автоматических проверок).

Набранный текст появляется в заголовке, клик и колёсико меняют цвет, `Esc` закрывает окно.

### Графика: DirectX → Vulkan

D3D11 и D3D12 работают через Windows-сборки DXVK (d3d11, dxgi) и vkd3d-proton (d3d12).
Их загружает загрузчик PE в UPP. Собственный `vulkan-1.dll` из UPP передаёт вызовы
системному Vulkan (`libvulkan.so.1`), а окно Win32 становится поверхностью Wayland
или X11. Библиотеки скачиваются отдельно и проверяются по sha256:

```bash
./tools/fetch-dxvk.sh     # внутри nix develop или через nix-run.sh
```

DLL кладутся в `~/.cache/upp/{dxvk,vkd3d-proton}/x64` и ищутся после DLL пакета.
Последним UPP ищет DLL в `~/.local/share/upp/c_drive/Windows/System32`, гостевом
`C:\Windows\System32`. Туда кладутся общесистемные библиотеки, которых нет в пакете,
например среда выполнения Visual C++ (`vcruntime140.dll`, `msvcp140.dll`), нужная Minecraft.

| Переменная | Значение |
| --- | --- |
| `UPP_D3D12=0` | Скрыть d3d12.dll, игры перейдут на D3D11 |
| `UPP_D3D=0` | Отключить DXVK и vkd3d-proton |
| `UPP_DXVK_DIR`, `UPP_VKD3D_DIR` | Свои каталоги с DLL |
| `UPP_TRACE_VULKAN=1` | Показывать запрошенные, но недоступные функции Vulkan |
| `DXVK_*`, `VKD3D_*` | Передаются игре как есть, например `DXVK_HUD=fps` |

`python3 tests/test_graphics.py` проверяет Vulkan, D3D11 и D3D12 на weston без экрана,
в том числе без видеокарты через lavapipe.

### Звук

PC-игры выводят звук через WASAPI. Minecraft делает это через `fmod.dll`.
UPP предоставляет `MMDeviceEnumerator`, `IMMDevice` и свойства устройства (`src/audio.rs`).
Поток воспроизводит эмуляция `IAudioClient` из TuxCity: событийный режим shared mode,
период 10 мс, вывод в PulseAudio, PipeWire или ALSA. Бэкенд выбирается переменной
`TUX_AUDIO=pulse|alsa|null`, трассировка включается через `TUX_TRACE_AUDIO=1`.
`python3 tests/test_audio.py` воспроизводит тихую синусоиду через WASAPI, а при наличии
пакета Minecraft — осциллятор из его `fmod.dll`.

### GameInput

UPP реализует GameInput API v2. Файлы `GameInputRedist.dll` и `GameInput.dll` не нужны:
загрузка перехватывается, а в System32 гостя создаются пустые заглушки.
Устройства — клавиатура и мышь окна UPP в фокусе и контроллеры Linux evdev
(`/dev/input/event*`): Xbox, PlayStation и обычные HID-геймпады, с горячим подключением
и простой вибрацией. Для доступа к контроллерам пользователь должен входить в группу
`input`, или udev должен выдавать устройствам `uaccess`.

| Переменная | Значение |
| --- | --- |
| `UPP_TRACE_GAMEINPUT=1` | Подробный журнал вызовов |
| `UPP_GAMEINPUT_EVDEV=0` | Отключить контроллеры |
| `UPP_GAMEINPUT_SWAP_XY=0\|1` | Поменять местами X и Y у Xbox-подобных драйверов |

Пока не поддерживаются API v0, v1 и v3+, `CreateDispatcher` и эффекты силовой обратной
связи. Движение мыши берётся из позиции курсора и упирается в край окна.

### Отладка

| Переменная | Что выводит |
| --- | --- |
| `UPP_SAMPLE=<сек>` | Адрес выполнения главного потока и адреса возврата в виде `модуль+смещение` |
| `UPP_TRACE_REGISTRY=1` | Отсутствующие ключи и значения реестра |
| `UPP_TRACE_WAIT=1` | Вызовы `WaitForMultipleObjectsEx` |
| `UPP_TRACE_CALLS=1` | Каждые 5 с — самые частые вызовы функций UPP и TuxCity из гостя, а также `GetProcAddress` |
| `UPP_TRACE_THROW=1` | Число управляемых исключений .NET Native по местам `throw` |
| `UPP_TRACE_WINRT=1` | Каждый запрос фабрики WinRT: класс и интерфейс |
| `UPP_TRACE_SUSPEND=1` | Частота `SuspendThread` (остановки потоков сборщиком мусора) |
| `UPP_TRACE_VALLOC=1` | Первые вызовы `VirtualAlloc` и все неудачные |
| `UPP_TRACE_FILES=1` или `all` | Неудачные (или все) `CreateFile` и `fopen` |
| `UPP_SAMPLE_ALL=1` | Вместе с `UPP_SAMPLE`: снимок всех гостевых потоков, а не только главного |
| `UPP_LENIENT_STUBS=1` | Отсутствующая функция возвращает 0 и пишется в журнал, а не завершает процесс |
| `UPP_TRACE_GDK=1` | Каждый вызов объектов GDK: GUID интерфейса, слот, аргументы, адрес возврата |
| `UPP_TRACE_WAITS=1` | Каждые 10 с — потоки, которые дольше 5 с ждут в `WaitFor…`/`SleepConditionVariable…`, и откуда |
| `UPP_TRACE_FUNCS=Имя,Имя` | Каждый вызов перечисленных импортов с аргументами и адресом возврата |
| `UPP_TRACE_WS2=1` | Вызовы Winsock (в том числе по ординалам) и `GetAdaptersAddresses` |
| `UPP_PROBE=0x…,dll!Export` | Одноразовые точки останова на адресах гостя: поток, адрес возврата, `rcx`, `rdx` |
| `UPP_NETWORK=none\|local\|internet` | Уровень связи для `XNetworkingGetConnectivityHint` вместо определённого по маршрутам |
| `UPP_TRACE_INPUT=1` | События ввода от Wayland: вход и выход указателя, движение, кнопки, клавиши |
| `UPP_INJECT="20:move 960 560;21:click"` | Сценарий ввода для тестов без экрана: `move X Y`, `click`, `down`/`up`, `wheel D`, `key КОД` в секундах от появления окна |

Настоящий ввод от композитора проверяет `tests/input/vpointer.c`: виртуальная мышь
для sway (`zwlr_virtual_pointer_v1`), которая читает команды `move X Y`, `click`,
`wheel N`, `sleep MS` из stdin и живёт всё время теста, как настоящее устройство.

### GDK на PC

TuxCity моделирует консоль, а на PC у части интерфейсов GDK другие слоты и
ответы. UPP дополняет их в обёртке `QueryApiImpl` (`src/gdk_query.rs`):

- `XGameRuntimeIsFeatureAvailable` отвечает «да» для реализованных интерфейсов.
  Ответ «нет» для всего уводил Minecraft в ветку без пользователей и пакетов,
  и загрузка вставала на 39 %.
- `XStore` — интерфейс PC с 84 слотами вместо консольного с 48. Магазин работает
  без сети: игра считается купленной с полной лицензией, так как UPP запускает
  пакеты, выгруженные из своей установки Windows.
- `XNetworkingGetConnectivityHint` сообщает связь хоста.
- `XSpeechSynthesizer` — один голос и тихий звук для экранного диктора.
- `XGameActivation` и `XError` — объекты регистрации вместо `E_NOINTERFACE`.

Слоты взяты из обёрток в `xgameruntime.lib` открытого GDK: функция → GUID → слот.

WinHTTP пока без сети: запросы завершаются с `ERROR_WINHTTP_CANNOT_CONNECT`,
и libHttpClient сообщает игре, что сервер недоступен.

## Почему здесь Minecraft

У современной версии Minecraft для Windows сохранилось имя
пакета `Microsoft.MinecraftUWP`, но [с версии 1.21.120 игра использует GDK](https://www.minecraft.net/en-us/article/minecraft--bedrock-edition-1-21-120).
В проверенной сборке указана платформа `PC`, а приложение объявлено как
`Windows.FullTrustApplication`.

Поэтому Minecraft служит отдельным тестом для PC GDK. Для проверки UWP
используем Калькулятор Windows и собственные небольшие программы.

## Быстрый старт

Для сборки нужны Linux x86-64, Git, Python 3.10+ и Rust 1.88+.
Для окон нужны заголовки `wayland-client`, `wayland-cursor` и `xkbcommon`:
`libwayland-dev libxkbcommon-dev` в Debian и Ubuntu, `wayland-devel libxkbcommon-devel`
в Fedora, `wayland libxkbcommon` в Arch. Библиотека `libX11` нужна только в сеансах X11
и загружается при запуске.
Для тестовых EXE и DLL понадобятся MinGW-w64 и lld-link.
На NixOS инструменты сборки доступны через Nix.

Скрипт `tools/setup-deps.sh` загружает исходники зависимостей в родительский
каталог и оставляет существующие файлы без изменений.

```bash
git clone https://github.com/Rnbonnie/UPP.git
cd UPP
./tools/setup-deps.sh
python3 tests/test_upp.py -v
./upp inspect target/probe
./upp run target/probe
```

Команда тестирования собирает примеры в `target/`. При успешном запуске
последняя команда выводит `WinRT probe passed`. Для этого не нужна установка Windows.

### Nix

Flake собирает UPP вместе с закреплённой ревизией TuxCity, локальная копия
`../furry_femboy` для этого не нужна.

```bash
nix run git+https://git.tatar/rnoobb/UPP -- run путь/к/приложению
nix run git+https://git.tatar/rnoobb/UPP -- run 9WZDNCRFHVN5    # из Store
nix build .#upp          # результат в ./result/bin/upp
```

winget4tux тоже входит во flake как зависимость с закреплённой ревизией. Пакет UPP
устанавливает вместе с `upp` и команду `w4t`, а `nix build .#winget4tux` собирает её отдельно.
Чтобы перейти на новую ревизию TuxCity или winget4tux, поменяйте `rev` во `flake.nix`
и выполните `nix flake lock`.

`nix develop` даёт окружение для разработки: Rust, MinGW, lld-link, weston и Xvfb.
Ему нужна копия `../furry_femboy` из `./tools/setup-deps.sh`, а `upp` и тесты внутри
не используют `nix-run.sh`. Запускайте `nix develop` из git-репозитория, а не через `path:.`,
иначе Nix скопирует в хранилище каталог `target/`.
Чтобы собрать пакет с локальными изменениями TuxCity, добавьте
`--override-input furry-femboy path:../furry_femboy`.

## Проверка своего приложения

На Windows запустите PowerShell под пользователем, установившим приложение.
Перейдите в папку со [скриптом экспорта](tools/Export-StoreApp.ps1).
Например, для Калькулятора выполните

```powershell
.\Export-StoreApp.ps1 -Name Microsoft.WindowsCalculator -IncludeBinaries
```

По умолчанию скрипт сохраняет метаданные в новом каталоге `UPP-export`.
Для передачи приложению имени пакета и семейства сохраните `package.json` рядом с манифестом.
Флаг `-IncludeBinaries` добавляет доступные EXE, DLL и WinMD верхнего уровня.
Флаг `-IncludeContent` копирует всю папку пакета с подкаталогами. Он нужен играм вроде
Minecraft, которые загружают данные из подпапок (`data\resource_packs`, `data\behavior_packs`).
Без полной копии данных Minecraft останавливается на экране загрузки.
Чтобы указать каталог с `MicrosoftGame.config` вручную, используйте `-GameDirectory`.
Ресурсы из подкаталогов и отдельные пакеты зависимостей нужно учитывать отдельно.

Скопируйте папку с манифестом в `packages/` на Linux и проверьте импорты.

```bash
./upp inspect packages/Microsoft.WindowsCalculator_*
```

### Microsoft Store

UPP скачивает бесплатные приложения из Store сам, через
[winget4tux](https://git.tatar/rnoobb/winget4tux). Вместе с приложением скачиваются его
framework-пакеты, например VCLibs, UI.Xaml и .NET Native. Аккаунт Microsoft не нужен.

```bash
./upp search calculator
./upp install 9WZDNCRFHVN5                    # ProductId из search
./upp run 9WZDNCRFHVN5                        # скачает, если ещё не установлено
./upp run Microsoft.WindowsCalculator_8wekyb3d8bbwe
```

`run` и `inspect` принимают ProductId или PackageFamilyName вместо пути. Установленное
приложение находится без сети, по `.w4t-source.json` или `package.json`.
Платные продукты UPP не скачивает.

| Переменная или флаг | Значение |
| --- | --- |
| `UPP_PACKAGES` | Каталог пакетов. По умолчанию `packages/` в checkout, для пакета Nix — `~/.local/share/upp/packages` |
| `UPP_WINGET4TUX` | Каталог с winget4tux. Иначе берётся `../winget4tux` рядом с UPP или команда `w4t` |
| `--market`, `UPP_MARKET` | Рынок Store, по умолчанию `US` |
| `--no-download` | Не обращаться к Store |
| `--force` | `install`: скачать заново |

Системные DLL Windows в Store не публикуются. Например, Калькулятор из Store
останавливается на `mrt100.dll!GetManagedRuntimeService`, пока UPP их не эмулирует.

### Зависимости

Для каждого `PackageDependency` из манифеста UPP ищет в том же каталоге `packages/`
папку с именем `Name_Version_Arch__PublisherId` подходящей версии, архитектуры и издателя.
Найденные папки выводятся строкой `Package graph`. Как и в Windows, в них ищутся DLL,
а их манифесты регистрируют WinRT-классы. При совпадении имён побеждает класс основного пакета.

`inspect` читает манифест и таблицу импортов без запуска приложения.
Также поддерживаются отдельные файлы APPX, MSIX и ZIP с манифестом в корне.
Для архива проверяется только выбранный EXE. Если в пакете несколько точек входа,
добавьте `--app-id` с идентификатором из манифеста.

**Запускайте только доверенные файлы в изолированном окружении.**
UPP не проверяет подписи и не воспроизводит изоляцию AppContainer.
EXE и соседние DLL выполняются с правами текущего пользователя Linux.

```bash
./upp run packages/Microsoft.WindowsCalculator_* --timeout 15
```

Для AppX запуск останавливается при неразрешённых прямых импортах EXE.
При загрузке DLL и запуске PC GDK первый вызов отсутствующей функции завершает
процесс с кодом 101. Список разрешённых импортов сам по себе не подтверждает
совместимость приложения.

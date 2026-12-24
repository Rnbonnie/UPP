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
| Калькулятор Windows 11.2607.0.0 | Загружает библиотеки .NET Native. При инициализации `mrt100_app.dll` возникает ошибка доступа к памяти |
| Minecraft for Windows 1.26.7101.0 | Загружает 17 DLL и доходит до кода `Minecraft.Windows.exe`. Затем возникает ошибка доступа к памяти в `msvcp140.dll` |

**Графические приложения пока не доходят до окна.** Предстоит реализовать цикл
`CoreApplication.Run`, обработку событий `CoreWindow` и графический вывод.
Приложения на .NET Native и XAML требуют дополнительной поддержки.

## Почему здесь Minecraft

У современной версии Minecraft для Windows сохранилось имя
пакета `Microsoft.MinecraftUWP`, но [с версии 1.21.120 игра использует GDK](https://www.minecraft.net/en-us/article/minecraft--bedrock-edition-1-21-120).
В проверенной сборке указана платформа `PC`, а приложение объявлено как
`Windows.FullTrustApplication`.

Поэтому Minecraft служит отдельным тестом для PC GDK. Для проверки UWP
используем Калькулятор Windows и собственные небольшие программы.

## Быстрый старт

Для сборки нужны Linux x86-64, Git, Python 3.10+ и Rust 1.88+.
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
Чтобы указать каталог с `MicrosoftGame.config` вручную, используйте `-GameDirectory`.
Ресурсы из подкаталогов и отдельные пакеты зависимостей нужно учитывать отдельно.

Скопируйте папку с манифестом в `packages/` на Linux и проверьте импорты.

```bash
./upp inspect packages/Microsoft.WindowsCalculator_*
```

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

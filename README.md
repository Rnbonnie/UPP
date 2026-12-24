# UPP

Эксперимент с запуском нативного PE64 для Windows на Linux x86-64.
[Основной репозиторий](https://git.tatar/rnoobb/UPP) · [Зеркало GitHub](https://github.com/Rnbonnie/UPP)

UPP читает манифесты, проверяет импорты и запускает доверенные программы через
[TuxCity](https://git.tatar/marwy/furry_femboy). Это ранний прототип.
Пример WinRT выполняется без Wine. Полноценный графический запуск игр и UWP пока не поддерживается.

## Сборка

Нужны Python 3.10+, Rust 1.88+ и окружение TuxCity. Для тестов нужны MinGW-w64 и lld-link.
На NixOS команды используют `linux/scripts/nix-run.sh` из TuxCity.
Проекты располагаются рядом. Проверенная ревизия TuxCity указана ниже.

```bash
git clone --branch v2-arch https://git.tatar/marwy/furry_femboy.git
git -C furry_femboy checkout 56a8ed30cdc462e36ddc7320ea57d51863a1fac1
git clone https://git.tatar/rnoobb/UPP.git
cd UPP
../furry_femboy/linux/scripts/nix-run.sh cargo build --locked
```

UPP использует пять Rust-крейтов по относительным путям и модуль загрузки DLL
из `tux-cli`. Обновления интерфейса этого модуля могут потребовать изменений в UPP.
Файлы приложений, SDK и закрытые ключи в репозиторий не входят.

## Проверка без игры

```bash
python3 tests/test_upp.py -v
./upp inspect target/probe
./upp run target/probe
```

Первая команда собирает с помощью MinGW и lld-link маленький Windows EXE с флагом
AppContainer и запускает интеграционные тесты. Тест использует минимальный фрагмент
манифеста. Он не предназначен для установки в Windows. Программа запрашивает
`ICoreApplication` через `RoGetActivationFactory` и сверяет
[`CoreApplication.Id`](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.core.coreapplication.id)
с ожидаемым значением `ProbeApp`. Успешный результат содержит `WinRT probe passed`.

## Получение файлов с Windows

1. Войдите в Microsoft Store с аккаунтом покупки и проверьте
   [наличие PC-версии](https://help.minecraft.net/hc/en-us/articles/6657208607501-Find-Out-Which-PC-Editions-of-Minecraft-You-Own).
   Установите Minecraft for Windows. Для сохранённой старой сборки сначала запишите версию.
2. Скопируйте `tools/Export-StoreApp.ps1` на Windows. В Windows PowerShell под пользователем,
   установившим игру, перейдите в каталог скрипта. Просмотрите сведения о пакетах.

```powershell
Get-AppxPackage -Name '*Minecraft*' | Select-Object Name,Version,Architecture,InstallLocation
.\Export-StoreApp.ps1
```

Скрипт сохраняет только метаданные в новом каталоге `UPP-export`.
Используются стандартные команды [Get-AppxPackage](https://learn.microsoft.com/en-us/powershell/module/appx/get-appxpackage)
и [Get-AppxPackageManifest](https://learn.microsoft.com/en-us/powershell/module/appx/get-appxpackagemanifest).
Выберите подпапку игры, а не лаунчера. Для анализа импортов можно отдельно скопировать
доступные EXE, DLL и WinMD верхнего уровня. Укажите точное имя из вывода первой команды.
Пример для старой установки и пример для GDK с явно указанным каталогом игры приведены ниже.
Подставьте свой путь к каталогу, где лежит MicrosoftGame.config.

```powershell
.\Export-StoreApp.ps1 -Name 'Microsoft.MinecraftUWP' -IncludeBinaries -Destination .\UPP-old
.\Export-StoreApp.ps1 -GameDirectory 'D:\XboxGames\Minecraft for Windows\Content' -IncludeBinaries -Destination .\UPP-pc
```

Для другого тестового приложения можно указать `-Name 'Microsoft.WindowsCalculator'`.
Скрипт не копирует вложенные папки, данные пользователя, миры, токены и лицензии.
Это диагностический набор. Для запуска могут понадобиться и другие файлы установки.
Если доступа к файлам нет, оставьте только метаданные. Права WindowsApps менять не требуется.

## Анализ на Linux

Скопируйте выбранную папку пакета в `packages/` и укажите её в команде.

```bash
./upp inspect packages/UPP-pc
./upp inspect ../Minecraft
./upp inspect packages/test.msix
./upp inspect packages/example --app-id App
```

* `inspect` читает манифест и таблицу импортов без запуска кода приложения. При наличии только манифеста выводятся метаданные.
  Для обычного ZIP, APPX или MSIX с манифестом в корне анализируется один EXE без соседних DLL.
  Для bundle нужен отдельный пакет приложения x64. Зашифрованные контейнеры не поддерживаются.
* `MicrosoftGame.config` имеет приоритет. При `TargetDeviceFamily="PC"` UPP использует
  исполняемый файл игры из этого конфига. Для Xbox нужен соседний `scarlett`.
  Если он ещё не собран, выполните
  `(cd ../furry_femboy/linux && ./scripts/nix-run.sh cargo build --release --locked -p tux-cli)`.
* Для `AppxManifest.xml` утилита показывает EntryPoint, зависимости и флаг AppContainer из PE.
  Сам формат APPX/MSIX не гарантирует UWP. Внутри может быть и desktop-программа.
* `./upp run КАТАЛОГ --timeout 15` исполняет **только доверенный код** с правами текущего пользователя.
  Изоляции AppContainer и проверки подписи нет. Код соседних DLL может выполняться до входа в EXE.
  При тестировании сторонних программ используйте отдельное изолированное окружение.
* `inspect` учитывает прямые импорты EXE и экспортируемые символы соседних DLL.
  Импорт может разрешаться в адрес функции с ограниченной реализацией. Вложенные
  зависимости и динамически запрашиваемые функции проверяются во время запуска.
  Для AppX нерешённые прямые импорты останавливают запуск до входа в EXE.
  На PC GDK первая попытка вызова отсутствующего импорта завершает процесс с кодом 101.

## Состояние совместимости

Проверена часть WinRT для теста без окна. Есть минимальная обработка RoInitialize,
HSTRING и получение Id через ICoreApplication. CoreApplication.Run, CoreWindow, XAML,
графика Windows, службы Store и вход Xbox в UPP не реализованы.

В [MicrosoftGame.config](https://learn.microsoft.com/en-us/gaming/gdk/docs/reference/system/microsoftgameconfig/elements/microsoftgameconfig-element-executable)
признак `Scarlett` обозначает целевую платформу Xbox Series.
[Начиная с 1.21.120](https://www.minecraft.net/en-us/article/minecraft--bedrock-edition-1-21-120)
Minecraft для Windows тоже использует GDK. Для теста UWP интересна более ранняя Windows-сборка.
Проверенные сборки Minecraft для PC и Калькулятора Windows пока не доходят до окна.

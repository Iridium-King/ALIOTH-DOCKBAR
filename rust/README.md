# Alioth Dockbar — Prototipo en Rust (v2.8.0+)

Prototipo nativo para Windows 11 usando **Win32 + Direct3D 11 + Direct2D + DirectWrite + WIC + DirectComposition** sobre la rama `rust-port` (basada en `v2.8.0`, `e47dc34`) con el toolchain `x86_64-pc-windows-msvc`.

## Requisitos

- Rust estable (`x86_64-pc-windows-msvc`) con `clippy` y `rustfmt`.
- Visual Studio 2022 Build Tools (Workload `VCTools` + Windows SDK) en el equipo de compilación.
- El binario resultante no requiere MSVC ni permisos de administrador en los equipos destino y soporta rutas escribibles en `%LOCALAPPDATA%\AliothDockbar` cuando corre empaquetado como MSIX (`WindowsApps`).

## Comandos

Desde `rust/`:

```powershell
# Verificar formato, lints y tests unitarios
C:\Users\aliot\.cargo\bin\cargo.exe fmt --check
C:\Users\aliot\.cargo\bin\cargo.exe clippy --release
C:\Users\aliot\.cargo\bin\cargo.exe test

# Compilar binario release
C:\Users\aliot\.cargo\bin\cargo.exe build --release
```

## Ejecutar el prototipo

Por defecto busca `config.json` en el directorio de datos (`%LOCALAPPDATA%\AliothDockbar` en MSIX o junto al `.exe` en modo portable). Para probarlo junto a la versión Python actual sin encimarse:

```powershell
.\target\release\alioth-dock.exe --config "..\config.json" --y-offset 320
```

- **Clic izquierdo** sobre un ítem `app`: lanza la aplicación con `ShellExecuteW`.
- **Clic izquierdo** sobre **Ajustes Dock** (`dock_settings`) o **clic derecho → Configuración de Alioth Dockbar...**: abre el modal web [settings.html](../settings.html) servido localmente (puerto `49223+`, recarga en vivo automática al guardar cambios).
- **Clic derecho** sobre el dock: muestra menú contextual (abrir app, cambiar icono, configuración y salir).

Flags opcionales de depuración/prueba: `--start-settings-server`, `--open-settings`.

## Medición de recursos

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\measure.ps1 -Match "alioth-dock\.exe" -Seconds 20 -Out .\bench\rust-idle.json
powershell -ExecutionPolicy Bypass -File .\tools\measure.ps1 -Match "alioth-dock\.exe" -Seconds 20 -Sweep -SweepY <Y> -Out .\bench\rust-sweep.json
```

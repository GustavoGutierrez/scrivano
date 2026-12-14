# PRP: Scrivano para Windows 11 (x86_64) con instalador

Scrivano hoy compila para Linux (completo) y macOS Apple Silicon (experimental). Este PRP define lo
necesario para una versión **nativa de Windows 11 x86_64**, compilada en GitHub Actions, empaquetada
con un instalador MSI y descargable desde el release y la web, con las mismas capacidades que Linux:
captura de micrófono **y** audio del sistema, transcripción local con Whisper (CPU y Vulkan) e IA
integrada mediante el sidecar `scrivano-llm`.

Mapa de partida: relevamiento del código en la versión 2.0.1 (commit `b6f7a90`). Las referencias
`archivo:línea` corresponden a ese commit.

## 1. Project Overview

- **Proyecto:** port nativo a Windows 11 + instalador MSI + publicación en release y web.
- **Patrón:** C — cambio multiplataforma con un backend de audio nuevo, abstracciones de sistema
  operativo y pipeline de distribución.
- **Usuarios:** personas en Windows 10 22H2+/11 que graban reuniones (Teams, Zoom, Meet) y quieren
  notas locales sin nube.
- **Estimación:** 5–8 días de desarrollo (captura WASAPI ≈ 3–5; resto ≈ 2–3), más firma de código
  si se decide.
- **Principio:** Linux no puede degradarse. Todo cambio va detrás de `cfg(target_os = ...)` o de una
  abstracción probada en las tres plataformas.

## 2. Problem Statement

El código no compila en Windows. Bloqueadores duros:

1. `libpulse-binding` es dependencia incondicional (`Cargo.toml:15`); no existe en Windows.
2. `keyring` se usa sin condición en `src/credentials.rs:326-356`, pero solo se declara para Linux y
   macOS; falta la sección Windows con `windows-native`.
3. `src/single_instance.rs:13` usa `std::os::unix::net::{UnixListener, UnixStream}` y
   `PermissionsExt` (:182) sin gate.
4. `src/folder_picker.rs:107` usa `std::os::unix::ffi::OsStringExt` sin gate.

Además hay comportamiento Linux que compila pero no funciona en Windows (rutas, `xdg-open`,
`/proc`, `df`, `snapctl`, nombres de fuente de PulseAudio). Ver §5.

## 3. Success Criteria

- `cargo build --release --target x86_64-pc-windows-msvc` con las features publicadas termina sin
  errores ni warnings de clippy en `windows-latest`.
- `cargo test --workspace` pasa en Windows (tests Unix-only correctamente gateados).
- Grabación de 60 min con micrófono + audio del sistema (loopback) sin cortes, con ambas pistas
  alineadas igual que en Linux (desfase < 50 ms).
- El MSI instala en `Program Files\Scrivano`, crea acceso en el menú Inicio, registra
  desinstalación en "Aplicaciones instaladas" y no deja archivos de programa al desinstalar (los
  datos del usuario se conservan).
- El sidecar de IA se lanza sin abrir ventanas de consola.
- La web ofrece "Descargar para Windows" apuntando al MSI del último release.
- Cero regresiones en Linux: mismos tests, clippy y snap verde.

## 4. User Stories (JTBD)

- Cuando tengo una reunión en Teams, quiero grabar mi voz y la de los demás en Windows, para obtener
  la transcripción y las notas sin subir el audio a la nube.
- Cuando descargo Scrivano, quiero un instalador normal de Windows, para instalarlo y desinstalarlo
  como cualquier aplicación.
- Cuando configuro un proveedor externo, quiero que la clave quede en el Administrador de
  credenciales de Windows, no en un archivo.

## 5. Functional Requirements

### FR-1 Backend de captura WASAPI (núcleo del trabajo)

Hoy el motor solo tiene un punto de inyección: el puntero
`CaptureSpawner = fn(TrackRequest, Arc<EngineShared>, StatusCell, TrackChannels) -> JoinHandle<()>`
(`src/capture/engine.rs:289-290`). `CaptureEngine::open` lo fija en `pulse::spawn_track_capture`
(:306), y `open_with` (:310) ya permite inyectar otro (los tests usan `fake_spawner`, :928).

1. Crear `src/capture/wasapi.rs` (`#[cfg(windows)]`) con la misma API pública que `pulse.rs`:
   `discover_devices() -> Result<AudioProbe, String>`, `source_volume`, `raise_source_volume` y
   `spawn_track_capture`.
2. Crear `src/capture/backend.rs` que reexporte el backend de la plataforma (`pulse` en
   Linux/macOS, `wasapi` en Windows), y hacer que `engine.rs:306`, `audio_devices.rs:301` y
   `ui/capture.rs:1290/1311` llamen a `backend::*` en vez de a `pulse::*`.
3. Contrato que debe cumplir el backend (idéntico al de Pulse):
   - Mono `f32` a 48 kHz (`SAMPLE_RATE`, `src/capture/mod.rs:52`), bloques de 960 muestras.
   - Buffers tomados de `channels.pool`; `AudioBlock { track, seq, position, samples }` enviado con
     `try_send` por `channels.blocks`; `VizFrame` por `channels.viz`.
   - Actualizar `StatusCell` (fase, formato negociado, latencia, reconexiones).
   - Respetar el `UsefulClock` de `EngineShared` en pausa y detención.
   - Reconexión con backoff si el dispositivo desaparece (mismo comportamiento que Pulse: estancado
     10 s → reconectar).
4. **Micrófono:** captura WASAPI compartida del endpoint `eCapture` elegido (o el predeterminado).
5. **Audio del sistema:** WASAPI **loopback** sobre el endpoint `eRender` (predeterminado o
   elegido). Debe manejar silencio (en loopback no llegan paquetes cuando nada suena) y rellenar con
   ceros para que la pista no se desalinee del reloj.
6. Conversión: downmix a mono y remuestreo a 48 kHz si el formato de mezcla del dispositivo es otro
   (reutilizar `src/capture/resample.rs`).
7. **Crate:** evaluar `wasapi` (bajo nivel, soporta loopback explícito) frente a `cpal` (ya entra
   transitivamente con `rodio`; el loopback en Windows se obtiene abriendo un dispositivo de salida
   como entrada). Decisión registrada en §12.
8. **Nombres de dispositivo:** quitar los nombres propios de PulseAudio del código común. Hoy están
   en:
   - `@DEFAULT_MONITOR@` / `@DEFAULT_SINK@`: `ui/capture.rs:55, 510-527`; `audio_devices.rs:345-346`
   - `@DEFAULT_SOURCE@`: `mic_gain.rs:64`
   - el filtro por sufijo `.monitor`: `audio_devices.rs:137, 357`

   Introducir alias de dominio (`DeviceRef::DefaultMic`, `DeviceRef::DefaultSystem`, `DeviceRef::Id`)
   que cada backend traduce. Los ajustes guardados en Linux deben seguir leyéndose igual.
9. **Ganancia del micrófono:** `source_volume` / `raise_source_volume` con
   `IAudioEndpointVolume` (o devolver "no disponible" en la primera iteración, con la UI ocultando el
   botón).

### FR-2 Dependencias por plataforma (`Cargo.toml`)

- Mover `libpulse-binding` a `[target.'cfg(not(windows))'.dependencies]` (Linux y macOS lo usan).
- Mover `x11rb` a la sección Linux (solo lo usa `window_bridge.rs`).
- Añadir `[target.'cfg(windows)'.dependencies]`:
  - `keyring = { version = "3.6", default-features = false, features = ["windows-native"] }`
  - el crate de audio elegido en FR-1
  - `windows` o `windows-sys` con las features mínimas (Media_Audio, Win32_System_Com,
    Win32_System_Threading)
- La feature `tray-icon` no debe activarse en Windows (sus dependencias son solo Linux); o bien,
  en una fase posterior, usar el backend nativo de `tray-icon` para Windows.

### FR-3 Instancia única

`src/single_instance.rs` usa un socket Unix en `$XDG_RUNTIME_DIR/scrivano` (:52-60). En Windows:
named pipe `\\.\pipe\scrivano-<usuario>` o mutex con nombre + mensaje para traer la ventana al
frente. Misma API pública. Los tests actuales (:206) se gatean a `unix` y se añaden equivalentes
Windows.

### FR-4 Rutas de datos

- `AppSettings::config_path` (`audio_devices.rs:710-713`) usa `$HOME/.config/Scrivano/settings.toml`.
  En Windows `HOME` normalmente no existe y cae en un `settings.toml` **relativo**, lo que es un bug.
  Usar `dirs::config_dir()` (`%APPDATA%\Scrivano`) en todas las plataformas, sin cambiar la ruta
  resultante en Linux.
- La carpeta de grabaciones por defecto (`audio_devices.rs:519`, `$HOME/Scrivano/recordings`) pasa a
  `dirs::document_dir()` o `dirs::home_dir()` + `Scrivano\recordings`.
- La base de datos ya usa `dirs::config_dir()` (`ui.rs:433`, `ui/capture.rs:59`); unificar con los
  ajustes.
- Modelos: `models/store.rs:150-180` ya resuelve `data_local_dir()` (`%LOCALAPPDATA%\Scrivano`);
  solo verificar.

### FR-5 Abrir archivos, carpetas y URLs

Reemplazar `xdg-open` (`system_open.rs:94, 134, 146, 161`; `ui/actions.rs:146, 178`;
`ui/player.rs:443`; `ui/detail.rs:722`) por un helper único `system_open::open_path/open_url` que
use `xdg-open` en Linux, `open` en macOS y `ShellExecuteW` / `explorer` en Windows (o el crate
`open`). Las páginas de permisos del snap (`gnome-control-center`, `snap://`) quedan solo en Linux.

### FR-6 Selector de carpetas

`folder_picker.rs`: gatear `file_uri_to_path` (:107) a `unix`. En Windows usar el diálogo nativo
(`rfd` con el backend de Windows, sin GTK) o devolver `Unavailable` como en macOS. Preferible `rfd`.

### FR-7 Sidecar de IA

- Ya resuelve `scrivano-llm.exe` (`EXE_SUFFIX`, `crates/scrivano-llm-protocol/src/lib.rs:29`) y lo
  busca junto a `current_exe()` (`notebook/embedded.rs:100-136`). La IPC es stdin/stdout con JSON
  por líneas, portable. La lista blanca de entorno ya incluye `SYSTEMROOT`, `WINDIR`, `TEMP`,
  `LOCALAPPDATA`, etc.
- Añadir `CREATE_NO_WINDOW` (`std::os::windows::process::CommandExt::creation_flags(0x08000000)`)
  al lanzar el sidecar y cualquier proceso hijo (`process_util.rs`).
- Compilarlo en CI con la feature `vulkan` e incluirlo en el instalador junto a `scrivano.exe`.

### FR-8 Subsistema de ventana

Añadir `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]` en
`src/main.rs` para que no se abra una consola con la app.

### FR-9 Detección de hardware y salud

- `models/machine.rs:50, 122` lee `/proc/meminfo` y `/sys/class/drm`. En Windows hoy daría 0 GB de
  RAM y sin GPU, lo que rompe la recomendación de modelos. Usar `GlobalMemoryStatusEx` (o
  `sysinfo`) y la enumeración de adaptadores DXGI/Vulkan.
- `health.rs`:
  - `free_space` usa `df -Pk` (:447-453): en Windows usar `GetDiskFreeSpaceExW`.
  - Los chequeos de plugs de snap (:212-216, :271-388) y el texto sobre `pactl info` (:717-750) son
    solo Linux.
  - El texto de Secret Service (:1236-1280) debe mencionar el Administrador de credenciales en
    Windows.
  - En Windows se añade un chequeo de permiso de micrófono: Configuración → Privacidad →
    Micrófono, "Permitir que las aplicaciones de escritorio accedan".
- `appearance.rs:88` (`gsettings`): leer el tema del registro
  (`AppsUseLightTheme`) o dejar que eframe lo detecte.

### FR-10 Credenciales

Con FR-2 `credentials.rs` compila sin cambios (`keyring::Entry` es multiplataforma). La rama
`cfg(unix)` de permisos `0600` (:241-279) ya tiene su no-op. Verificar que el nombre de servicio sea
estable y añadir un test gateado a `windows`, como el de Linux (:671).

### FR-11 Instalador MSI

- Herramienta: **`cargo-wix`** (WiX Toolset v3/v4). Alternativa: Inno Setup (.exe) si se prefiere un
  asistente más vistoso; MSI es lo estándar para despliegue y desinstalación limpia.
- Contenido: `scrivano.exe`, `scrivano-llm.exe`, licencia MIT, ícono (`assets/`), acceso directo en
  el menú Inicio, entrada en "Aplicaciones instaladas" con versión, editor y enlace a la web.
- Instalación por máquina en `%ProgramFiles%\Scrivano`; `UpgradeCode` fijo para que las versiones
  nuevas reemplacen a las viejas.
- **No** incluye modelos: se descargan bajo demanda, como en Linux.
- Runtime: compilar con `-C target-feature=+crt-static` o incluir el VC++ Redistributable.
- Vulkan: el loader `vulkan-1.dll` viene con los controladores de GPU. Si falta, la app debe caer a
  CPU sin fallar.

### FR-12 CI y release (`.github/workflows/build-release.yml`)

- Nueva entrada en la matriz: `target: x86_64-pc-windows-msvc`, `os: windows-latest`,
  `artifact: scrivano-x86_64-pc-windows-msvc`. El paso de empaquetado ya tiene la rama
  `windows-latest` → `scrivano.exe` (:91-92).
- Instalar LLVM/clang (bindgen), CMake y el Vulkan SDK (por ejemplo con
  `humbletim/setup-vulkan-sdk`).
- Compilar la app y el sidecar: `cargo build --release --workspace --features "audio-playback vulkan"`.
- `cargo wix --no-build` para generar `scrivano-<versión>-x86_64.msi`.
- Subir el MSI al release con un paso `softprops/action-gh-release`, como los de Linux y macOS.
- Opcional: firma (FR-13) antes de subir.

### FR-13 Firma de código (decisión abierta)

Sin firma, SmartScreen muestra "Windows protegió su PC" hasta acumular reputación. Opciones:
- Azure Trusted Signing: ≈ 10 USD/mes, se integra con GitHub Actions.
- Certificado OV/EV: ≈ 100–400 USD/año.
- Sin firma: documentar en la web "Más información → Ejecutar de todas formas".

### FR-14 Web

- `site/src/lib/site.ts`: añadir
  `LINKS.windows = ".../releases/latest/download/scrivano-x86_64.msi"`. Usar un nombre de asset
  **sin versión** para que el enlace `latest` sea estable.
- `sections.tsx` (`Download`): bloque "Windows 10/11 (x86_64)" con botón de descarga y nota (firma o
  aviso de SmartScreen).
- FAQ en `es.ts` / `en.ts`: actualizar "¿Hay versión para Windows o macOS?".
- Requisitos: Windows 10 22H2 u 11, x86_64; Vulkan opcional.
- Mantener los 64 tests de Playwright (los enlaces externos se validan contra `ALLOWED_EXTERNAL_URLS`).

## 6. Non-Functional Requirements

- Sin `unwrap`/`panic` nuevos; todo `unsafe` (COM/WASAPI) aislado en `wasapi.rs` y documentado con su
  invariante de seguridad.
- La UI cumple `.agents/rules/design-system.md`; los textos nuevos usan `tr!`/`trf!`
  (`tests/i18n_audit.rs`).
- TDD estricto: la lógica pura (conversión de formatos, relleno de silencio de loopback, traducción
  de `DeviceRef`, rutas) se prueba en todas las plataformas; lo que toca hardware va con `#[ignore]`
  y se valida a mano.
- Rendimiento de captura igual que en Linux: CPU de la captura < 3 %, latencia del medidor < 100 ms.

## 7. Technical Constraints

- eframe/egui 0.27, whisper-rs 0.15, llama-cpp-2 =0.1.161: compilan en MSVC con CMake + clang.
- `SOURCE_DATE_EPOCH=0` ya está en CI (apaga `GGML_NATIVE`). Mantenerlo para Windows para no atar el
  binario a la CPU del runner.
- El snap y el build de macOS no deben cambiar de comportamiento.

## 8. Data Requirements

- Ajustes: `%APPDATA%\Scrivano\settings.toml`. Base de datos: `%APPDATA%\Scrivano\`. Modelos:
  `%LOCALAPPDATA%\Scrivano\models`. Grabaciones: `Documentos\Scrivano\recordings` (configurable).
- Los identificadores de dispositivo de WASAPI (cadenas de endpoint ID) se guardan en los mismos
  campos de ajustes que los nombres de fuente de Pulse.

## 9. UI/UX Requirements

- Ajustes → Audio: listar micrófonos y salidas ("Audio del sistema" = loopback de la salida
  elegida) con nombres amigables (`PKEY_Device_FriendlyName`).
- Estado y ayuda: ocultar los chequeos de snap/Pulse; mostrar el de privacidad del micrófono con
  botón para abrir `ms-settings:privacy-microphone`.
- Sin bandeja del sistema en la primera versión, salvo que se aborde en FR-2.

## 10. Risks & Assumptions

- **Loopback y silencio:** WASAPI no entrega paquetes cuando no suena nada. Si no se rellena con
  ceros contra el reloj, la pista del sistema se desalinea (riesgo alto, cubrir con tests de
  `assemble`/`align`).
- **Cambio de dispositivo predeterminado** a mitad de grabación (auriculares Bluetooth): requiere
  `IMMNotificationClient` o reconexión por polling.
- **Modo exclusivo** de otras apps puede bloquear la captura; reportarlo en `StatusCell`.
- **Antivirus/SmartScreen** pueden marcar un binario sin firma.
- Supuesto: los runners `windows-latest` tienen MSVC; el Vulkan SDK se instala en cada run
  (≈ 1–2 min).

## 11. Out of Scope

- Windows ARM64.
- Microsoft Store / winget (posible fase siguiente: el MSI ya sirve para un manifiesto de winget).
- Actualización automática dentro de la app.
- CUDA en Windows.

## 12. Open Questions

1. ¿`wasapi` o `cpal` para la captura? Recomendación: `wasapi` por su loopback explícito y el
   control del formato de mezcla.
2. ¿Se firma el instalador? ¿Con qué opción de FR-13?
3. ¿Bandeja del sistema en Windows desde la primera versión?
4. ¿MSI (cargo-wix) o Inno Setup?

## Plan de implementación (orden sugerido, PRs encadenados)

1. **Compilar en Windows:** FR-2, FR-3, FR-6 (gates), FR-8, más la entrada de CI que solo compila y
   testea. Sin captura todavía (el backend devuelve "no disponible").
2. **Rutas y sistema:** FR-4, FR-5, FR-9, FR-10.
3. **Captura WASAPI:** FR-1 completo, con tests de la lógica pura.
4. **Distribución:** FR-7, FR-11, FR-12 (MSI en el release) y, si se decide, FR-13.
5. **Web:** FR-14.

Cada PR pasa `cargo fmt --check`, clippy y `cargo test --workspace` en Linux **y** Windows, y el
security gate antes de publicar.

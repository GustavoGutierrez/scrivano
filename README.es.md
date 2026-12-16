<p align="center">
  <img src="assets/banner/scrivano-hero.png" alt="Scrivano: tú hablas, Scrivano toma notas." width="100%">
</p>

<p align="center">
  <a href="https://snapcraft.io/scrivano"><img src="https://snapcraft.io/es/dark/install.svg" alt="Disponible en la Snap Store"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Español</b>
</p>

# Scrivano

Scrivano graba tus reuniones, clases y notas de voz en Linux, las pasa a texto y escribe
las notas por ti: un resumen, las tareas con responsable y fecha, y las decisiones. Todo
ocurre en tu equipo; el audio nunca sale de él.

- **Graba las dos partes de una llamada**: tu micrófono y el sonido del equipo, en dos
  pistas separadas.
- **Transcribe sin internet** con Whisper (Large v3 Turbo por defecto), usando la
  tarjeta gráfica mediante Vulkan si la hay.
- **Escribe las notas** con un modelo de IA local: resumen ejecutivo, tareas, decisiones
  y borradores para Jira. Cada punto enlaza al segundo de la grabación del que sale.
- **Responde preguntas** sobre una reunión o un proyecto entero, citando las fuentes.
- **Habla tu idioma**: interfaz en español o inglés, y notas en el idioma de cada
  grabación.

## Capturas

| | |
|---|---|
| ![Biblioteca y resumen ejecutivo](screenshots/es/light/01-library-summary.png) | ![Grabación en curso](screenshots/es/light/02-recording.png) |
| Biblioteca y resumen ejecutivo | Grabación con micrófono y sistema por separado |
| ![Tareas](screenshots/es/light/04-tasks.png) | ![Pregunta a esta reunión](screenshots/es/light/05-ask-this-meeting.png) |
| Tareas con responsable, fecha y cita | Pregunta a esta reunión, con fuentes |

Todas las vistas, en español e inglés y en tema claro y oscuro, están en
[`screenshots/`](screenshots). Los datos son ficticios.

## Instalación

```bash
sudo snap install scrivano
```

Si el snap no oye el micrófono o el sonido del equipo:

```bash
sudo snap connect scrivano:audio-record
sudo snap connect scrivano:pulseaudio
```

Al abrirlo por primera vez, un asistente comprueba el sonido y descarga el modelo de
transcripción recomendado.

**Requisitos**: Linux x86_64 con PulseAudio o PipeWire. Opcional: tarjeta gráfica con
Vulkan. La IA integrada necesita un procesador con AVX2 (casi todos desde 2013).

## Compilar desde el código

```bash
sudo apt install build-essential cmake pkg-config libclang-dev libpulse-dev libasound2-dev
cargo build --release                      # la app
cargo build --release -p scrivano-llm      # la IA integrada (proceso aparte)
```

Para usar la GPU, instala el [Vulkan SDK](https://vulkan.lunarg.com/) (o en Ubuntu
`libvulkan-dev` y `glslc`) y añade `--features vulkan` a los dos comandos. Los dos
ejecutables deben quedar en la misma carpeta.

## Privacidad

El audio, el texto y las notas se quedan en tu equipo. Solo se descargan los modelos
que eliges, desde Hugging Face y comprobados con SHA-256. Sin telemetría.

Los proveedores remotos opcionales (un servidor compatible con OpenAI por https,
OpenRouter o tu plan de ChatGPT) envían el texto de la reunión fuera del equipo: cada
servidor se confirma una vez y antes de cada envío ves el proveedor, el modelo y el
texto exacto. Las claves se guardan en el llavero del sistema; en el snap hace falta
`sudo snap connect scrivano:password-manager-service` (si no, van a un archivo que solo
tú puedes leer, sin cifrar).

## Uso responsable

Quien usa Scrivano es responsable de informar a todos los participantes, de forma oportuna
y antes de empezar, que la reunión se está grabando y transcribiendo, de obtener su
consentimiento cuando la ley lo exija y de cumplir las leyes de su país. Scrivano es una
herramienta: sus autores no se hacen responsables del uso que se dé a las grabaciones ni de
sus consecuencias legales. El asistente inicial te pide aceptar los
[Términos de uso](https://gustavogutierrez.github.io/scrivano/es/terms/) antes de la
primera grabación; consulta también la
[Política de privacidad](https://gustavogutierrez.github.io/scrivano/es/privacy/).

## Más información

Funciones, rendimiento medido, arquitectura y cómo contribuir: ver el
[README en inglés](README.md) y la guía de contribución
[`CONTRIBUTING.md`](CONTRIBUTING.md). Si Scrivano te ahorra tiempo, puedes
[invitarme a un café en Ko-fi](https://ko-fi.com/gustavogutierrezmercado).

Licencia [MIT](LICENSE).

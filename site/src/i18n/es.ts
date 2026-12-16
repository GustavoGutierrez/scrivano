/**
 * Spanish copy. This file is the source of truth for the dictionary shape: `en.ts` must
 * provide exactly the same keys (enforced by the `Dictionary` type).
 *
 * Every claim here must be backed by README.md / README.es.md / snap/snapcraft.yaml.
 */
import legal from "./legal-es";

/** One section of a legal page: paragraphs, an optional list, and paragraphs after it. */
export interface PolicySection {
  id: string;
  title: string;
  body: readonly string[];
  /** List items; `code` is shown as a literal token (a permission, an address) before `text`. */
  items?: readonly { code?: string; text: string }[];
  after?: readonly string[];
  /** Links after the text: a path inside the locale ("/cookies/") or an allowed external URL. */
  links?: readonly { href: string; label: string }[];
  /** Shows the Responsable del Tratamiento (name, city, contact channels) after `body`. */
  controller?: boolean;
}

const es = {
  meta: {
    title: "Scrivano — Tú conversa. Scrivano toma nota.",
    description:
      "Graba tus reuniones en Linux, transcríbelas con Whisper y obtén resumen, tareas y decisiones con su momento exacto. Todo en tu equipo. Código abierto (MIT).",
    ogAlt: "Scrivano: tú conversa, Scrivano toma nota. Grabación y notas de reuniones en Linux.",
  },
  a11y: {
    skip: "Saltar al contenido",
    openMenu: "Abrir menú",
    closeMenu: "Cerrar menú",
    mainNav: "Principal",
    footerNav: "Pie de página",
    themeToLight: "Cambiar a tema claro",
    themeToDark: "Cambiar a tema oscuro",
    themeToSystem: "Usar el tema del sistema",
    langSwitch: "English",
    externalSuffix: "(se abre en una pestaña nueva)",
    logoAlt: "Logotipo de Scrivano",
    backToTop: "Volver arriba",
  },
  nav: {
    demo: "Demo",
    features: "Funciones",
    privacy: "Privacidad",
    gallery: "Capturas",
    download: "Descargar",
    faq: "Preguntas",
    extension: "Extensión",
    install: "Instalar",
  },
  hero: {
    eyebrow: "Scrivano 2.0 · Linux · Código abierto",
    titleA: "Tú conversa.",
    titleB: "Scrivano toma nota.",
    lead: "Graba tus reuniones, clases y notas de voz, las pasa a texto y escribe las notas por ti: un resumen, las tareas con responsable y fecha, y las decisiones. Todo ocurre en tu equipo; el audio nunca sale de él.",
    ctaPrimary: "Instalar desde Snap Store",
    ctaSecondary: "Ver el código en GitHub",
    facts: ["Gratis y MIT", "Sin cuentas ni telemetría", "Español e inglés"],
    shotAlt:
      "Scrivano mostrando la biblioteca de grabaciones y el resumen ejecutivo de la reunión «Plan de lanzamiento v1.4», con puntos principales, acuerdos y riesgos enlazados a su minuto.",
  },
  demo: {
    kicker: "Demo",
    title: "Del audio a las notas, en cuatro pasos",
    lead: "Un recorrido simulado con capturas reales de la app. No es la app en vivo: es para que veas qué hace antes de instalarla.",
    badge: "Demo simulada · capturas reales",
    play: "Reproducir recorrido",
    pause: "Pausar recorrido",
    stepOf: "Paso {n} de {total}",
    tabsLabel: "Pasos de la demo",
    steps: [
      {
        label: "Grabar",
        title: "Graba las dos partes de la llamada",
        body: "Tu micrófono y el sonido del equipo se guardan en dos pistas, con forma de onda o espectro en vivo y un aviso de «señal detectada» en cada una.",
      },
      {
        label: "Transcribir",
        title: "Whisper lo pasa a texto en tu equipo",
        body: "Busca en la transcripción, corrige un segmento o haz clic en cualquier línea para escucharla.",
      },
      {
        label: "Resumir",
        title: "Las notas se escriben solas",
        body: "Tareas con responsable y fecha, decisiones y resumen. Cada punto conserva la cita y el segundo del que sale; tú confirmas, editas o descartas.",
      },
      {
        label: "Preguntar",
        title: "Pregunta a esta reunión",
        body: "Haz preguntas sobre una grabación o sobre todas las de una categoría. La respuesta trae enlaces a los momentos que la respaldan.",
      },
    ],
  },
  features: {
    kicker: "Funciones",
    title: "Todo lo que necesitas después de colgar",
    lead: "Lo que incluye Scrivano 2.0, sin letra pequeña.",
    items: {
      dual: {
        title: "Dos pistas, sin mezclar",
        body: "Micrófono y audio del sistema por separado, con medidores de nivel, pausa, marcadores y la opción de silenciar tu pista.",
      },
      whisper: {
        title: "Whisper local, con GPU o CPU",
        body: "Large v3 Turbo por defecto. Usa la tarjeta gráfica mediante Vulkan (NVIDIA, AMD, Intel) y, si no hay, la CPU.",
        stat: "51,6 s de audio en español transcritos en 0,78 s",
        statNote: "Una única medición, en una RTX 4070 Laptop con Vulkan. Tus tiempos dependerán de tu equipo y del modelo.",
      },
      models: {
        title: "Modelos bajo demanda, verificados",
        body: "Descargas solo los modelos que eliges, desde un commit fijo de Hugging Face, comprobados con SHA-256.",
      },
      ai: {
        title: "IA local, a tu manera",
        body: "IA integrada con llama.cpp (Qwen 3.5 4B por defecto), Ollama con tus modelos o cualquier servidor compatible con OpenAI en tu equipo.",
      },
      evidence: {
        title: "Notas con pruebas",
        body: "Resumen, tareas, decisiones y borradores para Jira. Cada punto enlaza al segundo de la grabación y la app comprueba que la cita está en la transcripción.",
      },
      ask: {
        title: "Pregunta a esta reunión",
        body: "Respuestas con fuentes citadas, sobre una reunión o un proyecto entero.",
      },
      search: {
        title: "Busca y nombra voces",
        body: "Busca en la transcripción, «Yo» para tu micrófono y los nombres que elijas para los demás.",
      },
      export: {
        title: "Exporta a lo que uses",
        body: "Markdown, TXT, SRT, WebVTT y JSON; tareas y borradores de Jira en CSV o JSON.",
      },
      comfort: {
        title: "Hecha para el día a día",
        body: "Icono en la bandeja mientras grabas, atajos de teclado configurables, tema claro y oscuro, interfaz en español e inglés y ecualizador «Voz más clara» para micrófonos bajos.",
      },
    },
  },
  flow: {
    kicker: "Cómo funciona",
    title: "Una reunión, de principio a fin",
    steps: [
      {
        title: "Antes: elige tu modelo una vez",
        body: "Un asistente revisa tus dispositivos de sonido y descarga el modelo de transcripción recomendado. Lo eliges tú y queda en tu equipo.",
        shot: "08-onboarding-model",
      },
      {
        title: "Durante: graba sin pensar en ello",
        body: "Puedes cerrar la ventana mientras graba. Si el equipo se apaga o la app falla, la grabación se recupera al volver a abrirla.",
        shot: "02-recording",
      },
      {
        title: "Después: revisa, no transcribas",
        body: "Lee la transcripción, salta a cualquier línea y deja que la IA local proponga las tareas con su responsable, su fecha y la cita de la que salen.",
        shot: "04-tasks",
      },
      {
        title: "Más tarde: pregunta y exporta",
        body: "¿Cuándo sale la beta? Pregúntalo y escucha el momento exacto. Luego exporta las notas o los subtítulos.",
        shot: "05-ask-this-meeting",
      },
    ],
  },
  calculator: {
    kicker: "Productividad",
    title: "¿Cuánto tiempo pasas tomando notas?",
    lead: "Haz tu propia cuenta. No es una promesa: es tu estimación con tus números.",
    meetings: "Reuniones por semana",
    minutes: "Minutos tomando y pasando a limpio notas por reunión",
    weeks: "Semanas de trabajo al año",
    resultWeek: "Por semana",
    resultYear: "Al año",
    hours: "horas",
    estimateLabel: "Tu estimación",
    disclaimer:
      "Es el tiempo que hoy dedicas a escribir notas, calculado solo con los datos que has puesto. Scrivano redacta un borrador, pero seguirás revisándolo, así que tu ahorro real será menor y depende de ti.",
    formula: "Fórmula: reuniones × minutos × semanas ÷ 60.",
  },
  privacy: {
    kicker: "Privacidad",
    title: "Tus conversaciones te pertenecen.",
    lead: "Scrivano es privado por defecto. Nada sale de tu equipo salvo que tú lo configures.",
    points: [
      {
        title: "Todo se queda en tu equipo",
        body: "Audio, transcripciones y notas se guardan en tu disco: las grabaciones en la carpeta que elijas y la biblioteca en una base de datos SQLite local.",
      },
      {
        title: "Solo descarga lo que eliges",
        body: "Las únicas descargas son los modelos que seleccionas, desde Hugging Face y verificados por suma de comprobación.",
      },
      {
        title: "Tú decides adónde va la IA",
        body: "Las peticiones de IA van al modelo integrado o a la dirección de Ollama o del servidor compatible con OpenAI que configures. Si apuntas a otra máquina, el texto viaja allí; por defecto, no sale de tu equipo.",
      },
      {
        title: "Sin cuentas, sin telemetría",
        body: "No hay registro ni seguimiento. Y el código es abierto (MIT): puedes leerlo y comprobarlo.",
      },
    ],
  },
  gallery: {
    kicker: "Capturas",
    title: "Así se ve Scrivano",
    lead: "Capturas reales de la versión 2.0. Los datos que aparecen son ficticios.",
    themeLabel: "Tema de las capturas",
    light: "Claro",
    dark: "Oscuro",
    open: "Ampliar: {caption}",
    close: "Cerrar",
    prev: "Captura anterior",
    next: "Captura siguiente",
    counter: "{n} de {total}",
  },
  shots: {
    "01-library-summary": {
      caption: "Biblioteca y resumen ejecutivo",
      alt: "Biblioteca de grabaciones agrupadas por fecha y resumen ejecutivo de una reunión con puntos principales, acuerdos y riesgos, cada uno con su minuto.",
    },
    "02-recording": {
      caption: "Grabación con micrófono y sistema por separado",
      alt: "Grabación en curso con dos pistas, micrófono y audio del sistema, cada una con su espectro, su medidor de nivel y el aviso «señal detectada».",
    },
    "03-transcript-search": {
      caption: "Búsqueda en la transcripción",
      alt: "Transcripción de una reunión con una búsqueda activa y las coincidencias resaltadas en sus segmentos con marca de tiempo.",
    },
    "04-tasks": {
      caption: "Tareas con responsable, fecha y cita",
      alt: "Tareas sugeridas por la IA a partir de una reunión, cada una con responsable, fecha, minuto y la cita de la que sale, y botones para confirmar, descartar o editar.",
    },
    "05-ask-this-meeting": {
      caption: "Pregunta a esta reunión, con fuentes",
      alt: "Decisiones de la reunión y una pregunta sobre cuándo sale la beta, respondida con enlaces a los minutos que la respaldan.",
    },
    "06-settings-transcription": {
      caption: "Ajustes de transcripción",
      alt: "Ajustes de transcripción con los modelos Whisper disponibles, su tamaño y un botón para descargar cada uno.",
    },
    "07-settings-ai": {
      caption: "IA integrada: elige un modelo y descárgalo una vez",
      alt: "Ajustes de IA con la IA integrada seleccionada y la lista de modelos locales para descargar.",
    },
    "08-onboarding-model": {
      caption: "Asistente de primer inicio",
      alt: "Asistente de primer inicio que recomienda y descarga el modelo de transcripción.",
    },
  },
  download: {
    kicker: "Descargar",
    title: "Empieza a recordar más y escribir menos.",
    lead: "Scrivano es gratis y de código abierto. Instálalo desde la Snap Store o descarga una versión publicada en GitHub.",
    snap: "Instalar desde Snap Store",
    releases: "Versiones en GitHub",
    commandLabel: "Instalar desde la terminal",
    copy: "Copiar",
    copied: "Copiado",
    copyFailed: "No se pudo copiar",
    copyLabel: "Copiar el comando {command}",
    connectNote: "Si el snap no oye tu micrófono o el sonido del equipo, conecta sus interfaces de audio:",
    macTitle: "macOS con Apple Silicon (experimental)",
    macNote:
      "Hay un binario para Mac con chip M1 o posterior. Es experimental: graba el micrófono mediante PulseAudio de Homebrew, no incluye la IA integrada (puedes usar Ollama u otro servidor) y no está firmado por Apple. Descárgalo y ejecútalo desde la Terminal:",
    macButton: "Descargar para macOS",
    version: "Versión {version}",
    releaseNotes: "Novedades",
    requirementsTitle: "Requisitos",
    requirements: [
      "Linux en x86_64 con PulseAudio o PipeWire (con su capa de PulseAudio).",
      "Opcional: una tarjeta gráfica con controlador Vulkan para transcribir y generar notas más rápido.",
      "La IA integrada necesita una CPU con AVX2 (la mayoría desde 2013).",
      "Disco: unos 0,6 GB para el modelo de transcripción recomendado, más entre 1,3 y 5 GB si quieres un modelo de IA para las notas.",
    ],
  },
  extension: {
    kicker: "Extensión para Google Meet",
    title: "Tus reuniones de Meet, con nombre y apellidos.",
    lead: "Scrivano para Google Meet es una extensión opcional que completa tus grabaciones de Meet con el título de la reunión, los participantes y quién habló. Scrivano funciona igual sin ella.",
    points: [
      {
        title: "Título y participantes",
        body: "Las reuniones de Meet se guardan con su título y con los nombres de los participantes.",
      },
      {
        title: "Quién habló",
        body: "La transcripción muestra qué participante estaba hablando en cada momento.",
      },
      {
        title: "Graba con la llamada, si quieres",
        body: "Opcionalmente, Scrivano empieza a grabar al empezar la llamada de Meet y termina al acabar. Viene desactivado.",
      },
      {
        title: "No graba ni usa internet",
        body: "La extensión no graba audio: eso lo hace Scrivano. Solo habla con la aplicación Scrivano de tu equipo y no hace peticiones de red.",
      },
    ],
    stepsTitle: "Cómo instalarla",
    steps: [
      "Instala Scrivano o actualízalo a la última versión.",
      "Instala la extensión desde la Chrome Web Store en Google Chrome, Chromium, Brave o Microsoft Edge.",
      "En Scrivano, abre Ajustes → Sistema y, en «Integración con el navegador», marca «Conectar con la extensión del navegador» y guarda los cambios. Después pulsa «Instalar en mis navegadores» para instalar el conector y reinicia el navegador si estaba abierto. En el snap, Scrivano te muestra un comando para pegar en una terminal.",
    ],
    platform: "El conector está disponible en Linux, para Google Chrome, Chromium, Brave y Microsoft Edge.",
    store: "Instalar desde Chrome Web Store",
    soon: "Próximamente en Chrome Web Store",
    consent: "Avisa siempre a los participantes antes de grabar una reunión.",
    privacyLink: "Privacidad de la extensión",
    shotAlt:
      "Ajustes de Scrivano, sección Sistema (interfaz en inglés): la tarjeta Integración con el navegador con la casilla Conectar con la extensión del navegador marcada, la grabación automática en las llamadas de Meet y el botón Instalar en mis navegadores.",
  },
  faq: {
    kicker: "Preguntas",
    title: "Preguntas frecuentes",
    items: [
      {
        q: "¿Cuánto cuesta?",
        a: "Nada. Scrivano es gratis y de código abierto con licencia MIT. Si te ahorra tiempo, puedes invitarme a un café en Ko-fi, pero no es obligatorio.",
      },
      {
        q: "¿Mi audio sale de mi equipo?",
        a: "No. La grabación, la transcripción y las notas se procesan en tu equipo. Solo si configuras Ollama o un servidor compatible con OpenAI en otra máquina, el texto se envía a esa dirección.",
      },
      {
        q: "¿Funciona sin internet?",
        a: "Sí, una vez descargados los modelos. Internet solo hace falta para descargar los modelos que elijas.",
      },
      {
        q: "¿Necesito una tarjeta gráfica?",
        a: "No. Con una GPU compatible con Vulkan (NVIDIA, AMD o Intel) transcribe más rápido; sin ella usa la CPU. La IA integrada necesita una CPU con AVX2.",
      },
      {
        q: "¿Hay versión para Windows o macOS?",
        a: "Para Windows, no. Para macOS con Apple Silicon hay un binario experimental en la sección Descargar: graba el micrófono, no incluye la IA integrada y no está firmado. La versión completa es la de Linux en x86_64.",
      },
      {
        q: "¿En qué idiomas funciona?",
        a: "La interfaz está en español e inglés y se cambia en vivo desde Ajustes. Las notas se escriben en el idioma de cada grabación.",
      },
      {
        q: "¿Las notas de la IA son siempre correctas?",
        a: "No siempre: la IA sugiere y tú confirmas, editas o descartas. Por eso cada punto guarda la cita y el segundo del que sale, y la app comprueba que la cita está en la transcripción.",
      },
      {
        q: "¿Puedo grabar a otras personas?",
        a: "Depende de las leyes de tu país y de las normas de tu organización. Pide siempre permiso antes de grabar una conversación.",
      },
      {
        q: "¿Puedo compilarlo yo?",
        a: "Sí. El código y las instrucciones para compilarlo, con o sin GPU, están en el repositorio de GitHub.",
      },
    ],
  },
  footer: {
    tagline: "Graba, transcribe y escribe las notas de tus reuniones. En tu equipo.",
    license: "Licencia MIT",
    github: "GitHub",
    snap: "Snap Store",
    releases: "Versiones",
    kofi: "Apoyar en Ko-fi",
    data: "Los datos de las capturas son ficticios.",
    copyright: "© 2026 Gustavo Gutierrez",
    extensionPrivacy: "Privacidad de la extensión para Google Meet",
  },
  legal,
  extensionPrivacy: {
    meta: {
      title: "Política de privacidad — Scrivano para Google Meet",
      description:
        "Política de privacidad de la extensión Scrivano para Google Meet. Ningún dato sale del equipo: la extensión solo se comunica con la aplicación Scrivano en el mismo ordenador.",
    },
    kicker: "Extensión para Chrome",
    title: "Política de privacidad",
    product: "Scrivano para Google Meet: extensión del navegador.",
    effective: "Fecha de entrada en vigor y última actualización:",
    effectiveDate: "15 de diciembre de 2026",
    summaryTitle: "Ningún dato sale del equipo.",
    summary:
      "La extensión no recopila, envía, vende ni comparte datos personales. No realiza peticiones de red, no tiene analítica, no carga código remoto y no requiere cuenta. Solo se comunica con la aplicación de escritorio Scrivano instalada en el mismo ordenador.",
    sections: [
      {
        id: "reads",
        title: "Qué lee la extensión",
        body: [
          "La extensión solo se ejecuta en Google Meet (meet.google.com), en las páginas de llamada y mientras hay una llamada en curso. Allí lee únicamente:",
        ],
        items: [
          { text: "El código de la reunión (tomado de la dirección) y el título de la reunión que muestra la página." },
          { text: "Los nombres de los demás participantes que muestra la página." },
          { text: "Qué participante está hablando y en qué momento." },
        ],
        after: [
          "Nunca lee ni graba audio, vídeo, mensajes del chat, correos electrónicos ni otros sitios web.",
        ],
      },
      {
        id: "where",
        title: "Adónde van los datos",
        body: [
          "Esta información va únicamente a la aplicación Scrivano del mismo ordenador, mediante Chrome Native Messaging: el navegador inicia el programa auxiliar local de Scrivano, que la entrega a la aplicación a través de una conexión privada que solo puede abrir la cuenta de usuario del propio equipo.",
          "La extensión no realiza ninguna petición de red, no incluye analítica ni rastreo, no carga código remoto y no utiliza cuentas. Ningún dato llega al desarrollador ni a terceros.",
          "Si más adelante el usuario decide enviar una transcripción a un proveedor de IA desde Scrivano, los nombres de los participantes que contiene se envían con ella; Scrivano lo indica antes de cada envío.",
        ],
      },
      {
        id: "stored",
        title: "Qué se guarda y dónde",
        body: [
          "La aplicación Scrivano guarda los datos de la reunión junto con la grabación, en su base de datos local del propio equipo. Desde Scrivano se pueden consultar y eliminar.",
          "La extensión, por su parte, solo usa el almacenamiento de sesión del navegador (chrome.storage.session), que se mantiene en memoria y se borra al cerrar el navegador. Allí guarda únicamente el estado de la conexión con la aplicación Scrivano (si está en funcionamiento y si está grabando) y si la lectura de la página de Meet funciona correctamente, para mostrarlo en su ventana emergente. No guarda datos personales.",
        ],
      },
      {
        id: "permissions",
        title: "Permisos",
        body: [],
        items: [
          { code: "nativeMessaging", text: "para comunicarse con la aplicación Scrivano del mismo ordenador." },
          { code: "storage", text: "para conservar durante la sesión el estado de conexión que muestra la ventana emergente." },
          { code: "https://meet.google.com/*", text: "acceso a las páginas de Google Meet para leer los datos de la llamada descritos arriba." },
        ],
      },
      {
        id: "sharing",
        title: "Venta y cesión de datos",
        body: [
          "Los datos no se venden, no se ceden ni se comparten con terceros, y no se utilizan para publicidad ni para ningún fin ajeno a la función de la extensión.",
        ],
      },
      {
        id: "recording",
        title: "Grabación y consentimiento",
        body: [
          "La grabación la realiza la aplicación Scrivano, nunca la extensión. La grabación automática está desactivada de forma predeterminada. Mientras Scrivano graba, la extensión muestra en Meet un recordatorio para avisar a los participantes. Obtener su consentimiento cuando la ley lo exija es responsabilidad del usuario.",
        ],
      },
      {
        id: "deletion",
        title: "Eliminación de los datos",
        body: [
          "Al eliminar definitivamente una grabación en Scrivano se eliminan también sus datos de la reunión y los nombres de los participantes. Al desinstalar la extensión se eliminan sus datos de sesión.",
        ],
      },
    ] as PolicySection[],
    contactTitle: "Contacto",
    contact: "Las preguntas sobre esta política pueden plantearse abriendo una incidencia en el repositorio de GitHub:",
    backHome: "Volver a la página de Scrivano",
  },
  notFound: {
    title: "Página no encontrada",
    body: "Esta página no existe.",
    home: "Ir al inicio",
  },
};

export default es;

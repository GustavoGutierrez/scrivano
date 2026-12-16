/**
 * Spanish copy of the legal pages (source of truth for their shape; `legal-en.ts` mirrors
 * it). Every factual statement must match the code: the site (src/), the desktop app
 * (../src: models/online.rs, notebook/llm.rs, notebook/remote.rs, notebook/chatgpt.rs,
 * oauth.rs, credentials.rs) and the extension's own privacy page.
 */
import type { PolicySection } from "./es";
import { EXTENSION_PRIVACY_PATH, LEGAL_PATHS, SUPPORT_LINKS } from "../lib/site";

const EFFECTIVE = "Fecha de entrada en vigor y última actualización:";
const EFFECTIVE_DATE = "15 de diciembre de 2026";
const TERMS_DATE = "16 de diciembre de 2026";
const BACK = "Volver a la página de Scrivano";

const legal = {
  nav: "Información legal",
  links: {
    privacy: "Privacidad",
    dataProcessing: "Tratamiento de datos",
    cookies: "Cookies",
    terms: "Términos de uso",
  },
  controller: {
    name: "Responsable",
    nature: "persona natural",
    city: "Domicilio",
    issues: "Preguntas generales (públicas)",
    linkedin: "Mensaje directo (privado)",
  },
  pages: {
    privacy: {
      meta: {
        title: "Política de privacidad — Scrivano",
        description:
          "Qué datos intervienen al usar el sitio web, la aplicación de escritorio y la extensión de Scrivano. Scrivano funciona en tu equipo: sin cuentas, analítica ni telemetría.",
      },
      kicker: "Legal",
      title: "Política de privacidad",
      product: "Sitio web de Scrivano, aplicación de escritorio Scrivano y extensión Scrivano para Google Meet.",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "Scrivano funciona en tu equipo.",
      summary:
        "Las grabaciones, las transcripciones y las notas se crean y se guardan en tu propio equipo, y el responsable del proyecto no las recibe. Scrivano no tiene cuentas, analítica ni telemetría. La aplicación solo se conecta a internet para descargar los modelos que eliges o, si tú lo activas, para enviar texto al proveedor de IA que configures.",
      sections: [
        {
          id: "scope",
          title: "Alcance",
          body: [
            "Esta política explica qué datos intervienen al usar el sitio web de Scrivano (gustavogutierrez.github.io/scrivano), la aplicación de escritorio Scrivano y la extensión Scrivano para Google Meet, quién los trata y qué control tienes sobre ellos.",
            "El responsable del proyecto se identifica en la sección «Contacto». La forma en que trata datos personales, tus derechos y cómo ejercerlos se detallan en la Política de tratamiento de datos personales, adoptada conforme a la Ley 1581 de 2012.",
          ],
          links: [{ href: LEGAL_PATHS.dataProcessing, label: "Política de tratamiento de datos personales" }],
        },
        {
          id: "receives",
          title: "Qué recibe el responsable",
          body: [
            "En el funcionamiento normal del sitio, la aplicación y la extensión, el responsable no recibe datos personales: no hay cuentas de usuario, formularios, analítica, telemetría ni envío automático de informes de errores.",
            "El responsable solo recibe lo que tú decidas enviarle: lo que publiques en una incidencia de GitHub (junto con tu nombre de usuario, que GitHub muestra públicamente) o lo que le escribas por mensaje directo en LinkedIn (junto con los datos de tu perfil que LinkedIn le muestre).",
          ],
        },
        {
          id: "website",
          title: "Sitio web",
          body: [
            "El sitio es una página estática alojada en GitHub Pages. No usa cookies, analítica, publicidad ni recursos de terceros: las fuentes, las imágenes y los scripts se sirven desde el propio sitio.",
            "Solo guarda en el almacenamiento local de tu navegador tu preferencia de tema y de idioma, que no salen de tu navegador. Los detalles están en la Política de cookies.",
            "GitHub, como proveedor de alojamiento, recibe datos técnicos de cada visita, como tu dirección IP, y los trata según su propia declaración de privacidad. El responsable no tiene acceso a esos registros.",
          ],
          links: [
            { href: LEGAL_PATHS.cookies, label: "Política de cookies" },
            { href: SUPPORT_LINKS.githubPrivacy, label: "Declaración general de privacidad de GitHub (en inglés)" },
          ],
        },
        {
          id: "app",
          title: "Aplicación de escritorio",
          body: [
            "La grabación, la transcripción con Whisper y la redacción de notas con la IA integrada se hacen en tu equipo. Las grabaciones, las transcripciones, las notas, los nombres que des a las voces y a los participantes, y los ajustes se guardan en tu equipo, en carpetas que tú controlas. Puedes consultarlos, exportarlos y eliminarlos desde Scrivano.",
            "La aplicación solo se conecta a otros equipos en estos casos:",
          ],
          items: [
            {
              text: "Descarga de modelos: cuando eliges descargar un modelo de transcripción o de IA, se descarga por HTTPS desde Hugging Face (huggingface.co) y se comprueba con SHA-256. La petición solo indica el archivo y un identificador genérico de la aplicación (Scrivano y su versión), sin datos sobre ti; como en cualquier descarga, Hugging Face recibe tu dirección IP.",
            },
            {
              text: "Servidores de IA que tú configures: si eliges Ollama o un servidor compatible con la API de OpenAI, Scrivano se conecta a la dirección que indiques, que por defecto es tu propio equipo. Una dirección de otro equipo solo se acepta si lo permites expresamente en los ajustes, y entonces el texto viaja a ese equipo.",
            },
            {
              text: "Proveedores de IA remotos, opcionales: un servidor remoto compatible con OpenAI, OpenRouter o tu plan de ChatGPT. Solo si eliges uno, el texto de la reunión que se procesa sale de tu equipo hacia ese proveedor. Cada servidor se confirma una vez y, antes de cada envío, Scrivano te muestra el proveedor, el modelo y el texto exacto. Ese proveedor trata los datos según sus propias condiciones, en una relación directa contigo; el texto nunca pasa por el responsable.",
            },
            {
              text: "Inicio de sesión con OpenRouter o con ChatGPT: si lo usas, Scrivano abre tu navegador para que inicies sesión en ese servicio y recibe la autorización en una dirección local de tu propio equipo.",
            },
          ],
          after: [
            "Las claves de API y las sesiones se guardan en el llavero del sistema. Si no está disponible, se guardan sin cifrar en un archivo de tu carpeta de configuración que solo tu usuario puede leer, y la aplicación lo indica.",
            "La aplicación no envía telemetría ni comprueba actualizaciones por su cuenta. Si la instalaste desde la Snap Store, las actualizaciones las gestiona el sistema Snap de tu equipo.",
          ],
        },
        {
          id: "extension",
          title: "Extensión Scrivano para Google Meet",
          body: [
            "La extensión lee en Google Meet el código y el título de la reunión, los nombres de los participantes (incluido el tuyo), quién está hablando, quién está presentando y los momentos que marcas, y lo entrega solo a la aplicación Scrivano del mismo equipo. Solo mira el chat para confirmar que enviaste su propio aviso de grabación, e ignora todos los demás mensajes. No realiza peticiones de red ni envía datos al responsable ni a terceros. Los detalles están en su política de privacidad.",
          ],
          links: [{ href: EXTENSION_PRIVACY_PATH, label: "Política de privacidad de la extensión para Google Meet" }],
        },
        {
          id: "recordings",
          title: "Grabaciones de otras personas",
          body: [
            "Cuando grabas una reunión, tú decides qué se graba, dónde se guarda y con quién se comparte. Las voces y lo que dicen los participantes pueden ser datos personales, e incluso datos sensibles. Eres tú quien debe informarles y obtener su consentimiento cuando la ley lo exija, como explican los Términos de uso.",
          ],
          links: [{ href: LEGAL_PATHS.terms, label: "Términos de uso" }],
        },
        {
          id: "third-parties",
          title: "Servicios de terceros",
          body: [
            "Al descargar Scrivano desde la Snap Store o desde GitHub, al abrir una incidencia en GitHub, al escribir por LinkedIn o al hacer una donación en Ko-fi, esos servicios tratan tus datos según sus propias políticas. Si haces una donación, el responsable puede ver los datos que Ko-fi le muestre sobre ella, como el nombre o el mensaje que indiques.",
          ],
        },
        {
          id: "rights",
          title: "Tus derechos",
          body: [
            "Puedes conocer, actualizar, rectificar y suprimir los datos personales que trate el responsable, y revocar tu autorización, como se explica en la Política de tratamiento de datos personales. Los datos que están solo en tu equipo los controlas tú directamente: el responsable no tiene acceso a ellos.",
          ],
        },
        {
          id: "changes",
          title: "Cambios en esta política",
          body: [
            "Si esta política cambia, la nueva versión se publicará en esta página, con su fecha, antes de entrar en vigor. Los cambios importantes también se anunciarán en el repositorio de Scrivano en GitHub.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contacto",
      contact:
        "Las preguntas generales pueden plantearse en una incidencia de GitHub, que es pública: no incluyas en ella datos personales. Para cualquier asunto personal, escribe por mensaje directo en LinkedIn.",
      backHome: BACK,
    },
    dataProcessing: {
      meta: {
        title: "Política de tratamiento de datos personales — Scrivano",
        description:
          "Política de tratamiento de datos personales del proyecto Scrivano conforme a la Ley 1581 de 2012 y el Decreto 1377 de 2013: responsable, finalidades, derechos y procedimiento de consultas y reclamos.",
      },
      kicker: "Legal",
      title: "Política de tratamiento de datos personales",
      product: "Ley Estatutaria 1581 de 2012 y Decreto 1377 de 2013, compilado en el Decreto Único Reglamentario 1074 de 2015.",
      effective: EFFECTIVE,
      effectiveDate: EFFECTIVE_DATE,
      summaryTitle: "El responsable trata muy pocos datos personales.",
      summary:
        "Scrivano funciona en el equipo de cada usuario: las grabaciones, las transcripciones y las notas nunca llegan al responsable. El responsable solo trata los datos que una persona le envía voluntariamente al contactarlo, y únicamente para atenderla.",
      sections: [
        {
          id: "controller",
          title: "1. Responsable del Tratamiento",
          body: [
            "El Responsable del Tratamiento de los datos personales a que se refiere esta política es:",
          ],
          controller: true,
        },
        {
          id: "scope",
          title: "2. Marco legal y ámbito",
          body: [
            "Esta política se adopta en cumplimiento de la Ley Estatutaria 1581 de 2012 y del Decreto 1377 de 2013, compilado en el Decreto Único Reglamentario 1074 de 2015 (Libro 2, Parte 2, Título 2, Capítulo 25). Se aplica a los datos personales que el Responsable trata en relación con el proyecto Scrivano: el sitio web, la aplicación de escritorio y la extensión para Google Meet.",
            "Scrivano es software libre que funciona en el equipo de cada usuario. Por eso esta política distingue entre los datos que el Responsable recibe y trata, que son muy pocos, y los que cada usuario trata en su propio equipo, a los que el Responsable no tiene acceso.",
          ],
        },
        {
          id: "purposes",
          title: "3. Datos que trata el Responsable y finalidades",
          body: ["El Responsable solo trata los siguientes datos, y solo cuando el Titular se los facilita voluntariamente:"],
          items: [
            {
              text: "Comunicaciones por GitHub: el nombre de usuario y el contenido que el Titular publique al abrir una incidencia o participar en el repositorio. Finalidad: atender preguntas, reportes de errores y contribuciones. Estas publicaciones son públicas y GitHub las trata según sus propias condiciones.",
            },
            {
              text: "Mensajes directos por LinkedIn: los datos del perfil que LinkedIn muestre y el contenido del mensaje. Finalidad: atender la consulta o la solicitud, incluidas las consultas y los reclamos sobre datos personales, y llevar registro de su atención.",
            },
            {
              text: "Donaciones en Ko-fi: los datos que Ko-fi muestre al Responsable sobre la donación, como el nombre o el mensaje que el donante indique. Finalidad: recibir y agradecer el apoyo al proyecto.",
            },
          ],
          after: [
            "El Responsable no recopila datos personales mediante el sitio web, la aplicación ni la extensión: no hay cuentas, formularios, cookies, analítica ni telemetría. No vende, cede ni comparte datos personales con terceros, y no los usa con fines publicitarios.",
            "Las comunicaciones se conservan en los servicios de GitHub, LinkedIn y Ko-fi, que pueden almacenarlas fuera de Colombia según sus propias condiciones.",
          ],
        },
        {
          id: "local",
          title: "4. Datos que cada usuario trata en su propio equipo",
          body: [
            "La aplicación Scrivano graba audio, lo transcribe y genera notas en el equipo del usuario. Las grabaciones, las transcripciones, las notas, los nombres de los participantes y los demás contenidos se guardan solo en ese equipo, en carpetas que el usuario elige y controla. El Responsable no tiene acceso a ellos, no los recibe y no los trata.",
            "Respecto de esa información, el Responsable no actúa como Responsable ni como Encargado del Tratamiento. Es el usuario quien decide qué graba, con qué finalidad, cuánto tiempo lo conserva y con quién lo comparte. Cuando el uso es exclusivamente personal o doméstico, la Ley 1581 de 2012 no se aplica a esas bases de datos (artículo 2, literal a); cuando no lo es, por ejemplo en una empresa, el usuario es quien debe cumplir las obligaciones que correspondan, incluida la de informar a las personas grabadas y obtener su autorización.",
            "Si el usuario elige un proveedor de IA remoto, el texto se envía directamente desde su equipo a ese proveedor, nunca al Responsable.",
          ],
        },
        {
          id: "sensitive",
          title: "5. Datos sensibles y datos de menores",
          body: [
            "Las grabaciones de voz y lo que en ellas se dice pueden contener datos sensibles, por ejemplo sobre la salud, las opiniones políticas o las convicciones religiosas de quienes hablan. El Responsable no trata datos sensibles: esas grabaciones las procesa únicamente el usuario, en su propio equipo.",
            "El Responsable no solicita datos sensibles en sus canales de contacto, y el Titular no está obligado a facilitarlos (artículo 6 de la Ley 1581 de 2012). Si los incluye por iniciativa propia, solo se usarán para atender su solicitud.",
            "El Responsable no trata de forma intencionada datos personales de niños, niñas y adolescentes.",
          ],
        },
        {
          id: "authorization",
          title: "6. Autorización",
          body: [
            "Al escribir al Responsable o publicar en el repositorio, el Titular facilita sus datos de forma libre y voluntaria para la finalidad indicada en la sección 3. Esa conducta inequívoca constituye su autorización (artículo 7 del Decreto 1377 de 2013), y el propio mensaje recibido sirve como prueba de ella.",
            "El Titular puede revocar la autorización y pedir la supresión de sus datos en cualquier momento, salvo que exista un deber legal o contractual de conservarlos (artículo 9 del Decreto 1377 de 2013).",
          ],
        },
        {
          id: "rights",
          title: "7. Derechos del Titular",
          body: ["Conforme al artículo 8 de la Ley 1581 de 2012, el Titular de los datos personales tiene derecho a:"],
          items: [
            {
              text: "Conocer, actualizar y rectificar sus datos personales frente al Responsable, en particular frente a datos parciales, inexactos, incompletos, fraccionados, que induzcan a error, o cuyo Tratamiento esté prohibido o no haya sido autorizado.",
            },
            { text: "Solicitar prueba de la autorización otorgada, salvo cuando no sea necesaria según el artículo 10 de la Ley 1581 de 2012." },
            { text: "Ser informado por el Responsable, previa solicitud, del uso que ha dado a sus datos personales." },
            {
              text: "Presentar ante la Superintendencia de Industria y Comercio quejas por infracciones a la Ley 1581 de 2012 y a las normas que la modifiquen, adicionen o complementen, una vez agotado el trámite de consulta o reclamo ante el Responsable.",
            },
            {
              text: "Revocar la autorización y solicitar la supresión de sus datos cuando en el Tratamiento no se respeten los principios, derechos y garantías constitucionales y legales, y en cualquier momento cuando no exista un deber legal o contractual de conservarlos.",
            },
            { text: "Acceder en forma gratuita a sus datos personales objeto de Tratamiento." },
          ],
          after: [
            "Estos derechos pueden ejercerlos el Titular, sus causahabientes, su representante o apoderado, y quien actúe por estipulación a favor de otro o para otro (artículo 20 del Decreto 1377 de 2013).",
          ],
        },
        {
          id: "attention",
          title: "8. Persona encargada de atender consultas y reclamos",
          body: [
            "Las consultas, los reclamos y las solicitudes sobre datos personales los atiende directamente Gustavo Gutiérrez, como Responsable del Tratamiento, por cualquiera de estos canales:",
          ],
          items: [
            {
              text: "Mensaje directo en LinkedIn, que es privado y es el canal recomendado para estas solicitudes.",
            },
            {
              text: "Incidencia en el repositorio de Scrivano en GitHub. Las incidencias son públicas: no publiques en ellas datos personales ni el contenido de tu solicitud. Basta con indicar que quieres ejercer tus derechos sobre datos personales y pedir un canal privado, que se te facilitará para continuar el trámite.",
            },
          ],
          after: [
            "Para proteger los datos, el Responsable puede pedir información razonable para verificar la identidad de quien presenta la solicitud.",
          ],
          links: [
            { href: SUPPORT_LINKS.linkedin, label: "LinkedIn: Gustavo Gutiérrez" },
            { href: SUPPORT_LINKS.issues, label: "Incidencias de Scrivano en GitHub" },
          ],
        },
        {
          id: "queries",
          title: "9. Procedimiento de consultas",
          body: [
            "El Titular o sus causahabientes pueden consultar la información personal que repose en las bases de datos del Responsable por los canales de la sección 8 (artículo 14 de la Ley 1581 de 2012).",
            "La consulta se atenderá en un término máximo de diez (10) días hábiles contados a partir de la fecha de su recibo. Cuando no sea posible atenderla dentro de ese término, se informará al interesado de los motivos de la demora y de la fecha en que se atenderá, que en ningún caso podrá superar los cinco (5) días hábiles siguientes al vencimiento del primer término.",
          ],
        },
        {
          id: "claims",
          title: "10. Procedimiento de reclamos",
          body: [
            "El Titular o sus causahabientes que consideren que la información debe ser corregida, actualizada o suprimida, o que adviertan un presunto incumplimiento de la Ley 1581 de 2012, pueden presentar un reclamo por los canales de la sección 8, conforme al artículo 15 de esa ley:",
          ],
          items: [
            {
              text: "El reclamo debe incluir la identificación del Titular, la descripción de los hechos que dan lugar a él, el medio por el que desea recibir la respuesta y los documentos que quiera hacer valer.",
            },
            {
              text: "Si el reclamo está incompleto, se pedirá al interesado, dentro de los cinco (5) días siguientes a su recepción, que subsane las fallas. Si pasan dos (2) meses desde ese requerimiento sin que presente la información solicitada, se entenderá que ha desistido del reclamo.",
            },
            {
              text: "Si quien recibe el reclamo no es competente para resolverlo, lo trasladará a quien corresponda en un término máximo de dos (2) días hábiles e informará de ello al interesado.",
            },
            {
              text: "Una vez recibido el reclamo completo, se incluirá en la base de datos, en un término no mayor de dos (2) días hábiles, una leyenda que diga «reclamo en trámite» y el motivo, que se mantendrá hasta que el reclamo sea decidido.",
            },
            {
              text: "El término máximo para atender el reclamo es de quince (15) días hábiles contados a partir del día siguiente a la fecha de su recibo. Cuando no sea posible atenderlo dentro de ese término, se informará al interesado de los motivos de la demora y de la fecha en que se atenderá, que en ningún caso podrá superar los ocho (8) días hábiles siguientes al vencimiento del primer término.",
            },
          ],
          after: [
            "El Titular solo puede presentar una queja ante la Superintendencia de Industria y Comercio una vez haya agotado el trámite de consulta o reclamo ante el Responsable (artículo 16 de la Ley 1581 de 2012).",
          ],
          links: [{ href: SUPPORT_LINKS.sic, label: "Superintendencia de Industria y Comercio (sic.gov.co)" }],
        },
        {
          id: "retention",
          title: "11. Seguridad, conservación y vigencia de las bases de datos",
          body: [
            "Los datos se conservan solo mientras sean necesarios para atender la solicitud y dejar constancia de su atención, salvo que el Titular pida antes su supresión o exista un deber legal de conservarlos. El Responsable aplica medidas razonables para protegerlos, como el acceso a sus cuentas con autenticación.",
            "Las bases de datos del Responsable estarán vigentes mientras se mantenga el proyecto Scrivano y se cumplan las finalidades descritas en esta política.",
          ],
        },
        {
          id: "effective",
          title: "12. Entrada en vigor y cambios",
          body: [
            "Esta política entra en vigor el 15 de diciembre de 2026 y permanece vigente mientras el Responsable trate datos personales en relación con Scrivano.",
            "Cualquier cambio sustancial, en particular sobre la identificación del Responsable o la finalidad del Tratamiento, se comunicará antes de aplicarlo, publicando la nueva versión en esta página con su fecha y anunciándolo en el repositorio de Scrivano en GitHub. Si el cambio se refiere a la finalidad del Tratamiento, se pedirá una nueva autorización (artículo 5 del Decreto 1377 de 2013).",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contacto",
      contact:
        "Para consultas y reclamos sobre datos personales, usa preferiblemente el mensaje directo en LinkedIn. Si abres una incidencia en GitHub, no incluyas datos personales: es pública.",
      backHome: BACK,
    },
    cookies: {
      meta: {
        title: "Política de cookies — Scrivano",
        description:
          "El sitio de Scrivano no usa cookies ni rastreadores. Solo guarda en tu navegador tu preferencia de tema y de idioma.",
      },
      kicker: "Legal",
      title: "Política de cookies",
      product: "Sitio web de Scrivano (gustavogutierrez.github.io/scrivano).",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "Este sitio no usa cookies.",
      summary:
        "No hay cookies, analítica, publicidad ni rastreadores de terceros. El sitio solo guarda en tu navegador dos preferencias, el tema y el idioma, que nunca se envían a ningún servidor.",
      sections: [
        {
          id: "what",
          title: "Qué son las cookies y el almacenamiento local",
          body: [
            "Las cookies son pequeños archivos que un sitio web guarda en tu navegador y que este envía al servidor en cada visita. El almacenamiento local (localStorage) es un espacio parecido que solo puede leer el propio sitio desde tu navegador y que no se envía al servidor.",
            "Esta política informa, en aplicación del principio de transparencia de la Ley 1581 de 2012, de todo lo que el sitio guarda en tu navegador.",
          ],
        },
        {
          id: "cookies",
          title: "Cookies",
          body: [
            "El sitio de Scrivano no crea cookies y no incluye servicios de terceros que las creen: no hay analítica, publicidad, botones de redes sociales, vídeos incrustados ni fuentes externas.",
          ],
        },
        {
          id: "storage",
          title: "Qué guarda el sitio en tu navegador",
          body: ["El sitio usa el almacenamiento local de tu navegador solo para estas dos preferencias:"],
          items: [
            {
              code: "theme",
              text: "el tema que elegiste con el botón de tema («light» o «dark»). Si vuelves a seguir el tema del sistema, se borra.",
            },
            {
              code: "locale",
              text: "el idioma que elegiste con el selector de idioma («es» o «en»), para abrir el sitio en ese idioma la próxima vez.",
            },
          ],
          after: [
            "Estos valores no te identifican, no se envían a ningún servidor y no se comparten con nadie. No caducan solos: permanecen hasta que los borres. Como solo sirven para recordar las preferencias que tú eliges, el sitio no muestra un aviso de cookies.",
          ],
        },
        {
          id: "hosting",
          title: "Alojamiento en GitHub Pages",
          body: [
            "El sitio está alojado en GitHub Pages, un servicio de GitHub. Como cualquier servidor web, GitHub recibe datos técnicos de cada visita, como tu dirección IP, tu navegador y la página solicitada, y puede registrarlos para prestar y proteger el servicio. El responsable de Scrivano no tiene acceso a esos registros. GitHub los trata según su declaración general de privacidad.",
          ],
          links: [{ href: SUPPORT_LINKS.githubPrivacy, label: "Declaración general de privacidad de GitHub (en inglés)" }],
        },
        {
          id: "delete",
          title: "Cómo borrar o bloquear estos datos",
          body: [
            "Puedes borrar el almacenamiento local de este sitio desde la configuración de tu navegador, en el apartado de privacidad o de datos de sitios (por ejemplo, «Borrar datos de navegación» o «Cookies y datos de sitios»). Si navegas en modo privado, se borran al cerrar la ventana.",
            "Para volver a seguir el tema del sistema sin borrar nada, pulsa el botón de tema hasta que muestre el icono del sistema: eso elimina la preferencia guardada.",
            "Si tu navegador bloquea el almacenamiento, el sitio sigue funcionando; solo dejará de recordar tu tema y tu idioma.",
          ],
        },
        {
          id: "app",
          title: "Aplicación y extensión",
          body: [
            "La aplicación de escritorio Scrivano y la extensión para Google Meet no usan cookies. La extensión solo usa el almacenamiento de extensiones del navegador: el de sesión para su estado de conexión y el local para la posición de su panel en la página de Meet, como explica su política de privacidad.",
          ],
          links: [
            { href: EXTENSION_PRIVACY_PATH, label: "Política de privacidad de la extensión para Google Meet" },
            { href: LEGAL_PATHS.privacy, label: "Política de privacidad" },
          ],
        },
        {
          id: "changes",
          title: "Cambios en esta política",
          body: [
            "Si el sitio empieza a usar cookies u otras tecnologías de almacenamiento, esta política se actualizará antes de hacerlo y, si no son estrictamente necesarias, se pedirá tu consentimiento.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contacto",
      contact:
        "Las preguntas generales pueden plantearse en una incidencia de GitHub, que es pública: no incluyas en ella datos personales. Para cualquier asunto personal, escribe por mensaje directo en LinkedIn.",
      backHome: BACK,
    },
    terms: {
      meta: {
        title: "Términos de uso — Scrivano",
        description:
          "Términos de uso del sitio web y del software Scrivano: licencia MIT, sin garantía, responsabilidad al grabar a otras personas y ley colombiana.",
      },
      kicker: "Legal",
      title: "Términos de uso",
      product: "Sitio web de Scrivano, aplicación de escritorio Scrivano y extensión Scrivano para Google Meet.",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "Scrivano es software libre y gratuito.",
      summary:
        "Puedes usarlo, copiarlo, modificarlo y distribuirlo según la licencia MIT. Se ofrece tal cual, sin garantías. Si grabas a otras personas, eres responsable de informarles de forma oportuna, antes de empezar, de obtener su consentimiento cuando la ley lo exija y de cumplir las leyes de tu país. Los autores de Scrivano no responden por el uso que des a las grabaciones ni por sus consecuencias legales.",
      sections: [
        {
          id: "acceptance",
          title: "Objeto y aceptación",
          body: [
            "Estos términos regulan el uso del sitio web de Scrivano y del software Scrivano (la aplicación de escritorio y la extensión para Google Meet), ofrecidos por Gustavo Gutiérrez («el responsable»). Al usar el sitio o el software aceptas estos términos. Si no estás de acuerdo con ellos, no los uses.",
          ],
        },
        {
          id: "license",
          title: "Licencia del software",
          body: [
            "El código fuente de Scrivano se distribuye bajo la licencia MIT, que permite usar, copiar, modificar, fusionar, publicar, distribuir, sublicenciar y vender copias del software, siempre que se incluyan el aviso de copyright y el texto de la licencia. En lo que respecta al software, si estos términos y la licencia difieren, prevalece la licencia.",
            "Scrivano incluye componentes de terceros con sus propias licencias. Los modelos de transcripción y de IA que descargas desde Hugging Face se rigen por las licencias que publican sus autores.",
          ],
          links: [{ href: SUPPORT_LINKS.license, label: "Texto de la licencia MIT de Scrivano" }],
        },
        {
          id: "free",
          title: "Gratuidad",
          body: [
            "El sitio y el software son gratuitos. Las donaciones en Ko-fi son voluntarias y no dan derecho a soporte, funciones ni garantías adicionales.",
          ],
        },
        {
          id: "warranty",
          title: "Sin garantía y limitación de responsabilidad",
          body: [
            "Tal como establece la licencia MIT, el software se proporciona «tal cual», sin garantía de ningún tipo, expresa o implícita, incluidas, entre otras, las garantías de comerciabilidad, de idoneidad para un propósito particular y de no infracción. En ningún caso los autores o titulares del copyright serán responsables de ninguna reclamación, daño u otra responsabilidad derivada del software, de su uso o de otras operaciones con él.",
            "En particular, las transcripciones y las notas generadas por IA pueden contener errores u omisiones: revísalas antes de basar decisiones en ellas. Haz copias de seguridad de tus grabaciones; el responsable no puede recuperarlas porque no tiene acceso a ellas.",
            "Estas limitaciones se aplican en la medida máxima que permita la ley colombiana y no afectan los derechos que la ley reconoce de forma irrenunciable, incluidos, cuando sean aplicables, los del Estatuto del Consumidor (Ley 1480 de 2011).",
          ],
        },
        {
          id: "recording",
          title: "Grabación de conversaciones y consentimiento",
          body: [
            "Scrivano permite grabar el audio del equipo y del micrófono, incluidas reuniones y llamadas en las que participan otras personas. De forma oportuna, antes de empezar a grabar, debes informar a todos los participantes de que la conversación se va a grabar y transcribir y con qué fin, y obtener su consentimiento cuando la ley lo exija. Lo mismo vale para quienes se unan a la reunión después de empezar. El silencio no equivale a consentimiento.",
            "Grabar conversaciones sin el conocimiento o el consentimiento de los participantes puede ser ilegal y vulnerar su intimidad y su derecho a la protección de sus datos personales. En Colombia, la Constitución protege la intimidad y la inviolabilidad de las comunicaciones privadas (artículo 15), y otros países tienen sus propias normas. Eres el único responsable de cumplir las que se apliquen en tu caso.",
            "La extensión para Google Meet muestra un recordatorio mientras Scrivano graba, pero ese aviso no sustituye tu obligación de informar a los participantes y de obtener su consentimiento.",
            "Scrivano es una herramienta que funciona en tu equipo: los autores no ven, no controlan y no pueden impedir lo que grabas ni el uso que haces de las grabaciones. Por eso eres el único responsable de ese uso y de sus consecuencias legales, en Colombia y en cualquier otro país. Los autores de Scrivano no se hacen responsables de las grabaciones que hagas sin informar a los participantes o sin su consentimiento, ni de las reclamaciones, sanciones o daños que se deriven de ellas. En la medida en que lo permita la ley, te comprometes a mantener indemnes a los autores frente a cualquier reclamación de terceros causada por el uso que hagas de Scrivano.",
            "Si usas las grabaciones con fines que no sean exclusivamente personales o domésticos, por ejemplo en una empresa, eres el responsable del tratamiento de esos datos y debes cumplir la Ley 1581 de 2012 o la norma de protección de datos que te corresponda.",
          ],
        },
        {
          id: "acceptable-use",
          title: "Uso adecuado",
          body: [
            "No uses Scrivano para grabar o vigilar a personas sin su conocimiento, para infringir derechos de autor u otros derechos de terceros, ni para ningún fin ilícito.",
          ],
        },
        {
          id: "third-parties",
          title: "Servicios de terceros",
          body: [
            "Si conectas Scrivano a un proveedor de IA remoto (un servidor compatible con OpenAI, OpenRouter o tu plan de ChatGPT), el uso de ese servicio se rige por sus propias condiciones y el texto que envíes sale de tu equipo hacia ese proveedor. Lo mismo ocurre con Google Meet, GitHub, la Snap Store, Hugging Face, LinkedIn y Ko-fi. El responsable no controla esos servicios ni responde por ellos.",
            "Google Meet y Chrome son marcas de Google LLC. Scrivano es un proyecto independiente y no está afiliado a Google ni a ninguno de los servicios mencionados.",
          ],
        },
        {
          id: "website",
          title: "Uso del sitio web",
          body: [
            "El contenido del sitio tiene fines informativos. Los datos que aparecen en las capturas son ficticios. El código del sitio forma parte del repositorio de Scrivano y se distribuye bajo la misma licencia MIT. El responsable puede modificar o retirar el sitio en cualquier momento.",
          ],
          links: [
            { href: LEGAL_PATHS.privacy, label: "Política de privacidad" },
            { href: LEGAL_PATHS.cookies, label: "Política de cookies" },
          ],
        },
        {
          id: "law",
          title: "Ley aplicable y jurisdicción",
          body: [
            "Estos términos se rigen por las leyes de la República de Colombia. Cualquier controversia se someterá a los jueces competentes de Bogotá D. C., Colombia, sin perjuicio de los derechos que la ley reconozca a los consumidores para acudir a otras autoridades.",
          ],
        },
        {
          id: "changes",
          title: "Cambios en estos términos",
          body: [
            "El responsable puede actualizar estos términos. La nueva versión se publicará en esta página con su fecha de entrada en vigor y, si el cambio es importante, también se anunciará en el repositorio de Scrivano en GitHub.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contacto",
      contact:
        "Las preguntas generales pueden plantearse en una incidencia de GitHub, que es pública: no incluyas en ella datos personales. Para cualquier asunto personal, escribe por mensaje directo en LinkedIn.",
      backHome: BACK,
    },
  },
};

export type LegalCopy = typeof legal;
export default legal;

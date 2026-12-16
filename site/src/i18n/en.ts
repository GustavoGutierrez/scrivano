import legal from "./legal-en";
import type { Dictionary } from "./types";

/** English copy. Must match the shape of `es.ts` exactly. */
const en: Dictionary = {
  meta: {
    title: "Scrivano — You talk. Scrivano takes notes.",
    description:
      "Record your meetings on Linux, transcribe them with Whisper and get a summary, tasks and decisions linked to the exact moment. All on your computer. Open source (MIT).",
    ogAlt: "Scrivano: you talk, Scrivano takes notes. Meeting recording and notes on Linux.",
  },
  a11y: {
    skip: "Skip to content",
    openMenu: "Open menu",
    closeMenu: "Close menu",
    mainNav: "Main",
    footerNav: "Footer",
    themeToLight: "Switch to light theme",
    themeToDark: "Switch to dark theme",
    themeToSystem: "Use the system theme",
    langSwitch: "Español",
    externalSuffix: "(opens in a new tab)",
    logoAlt: "Scrivano logo",
    backToTop: "Back to top",
  },
  nav: {
    demo: "Demo",
    features: "Features",
    privacy: "Privacy",
    gallery: "Screenshots",
    download: "Download",
    faq: "FAQ",
    extension: "Extension",
    install: "Install",
  },
  hero: {
    eyebrow: "Scrivano 2.0 · Linux · Open source",
    titleA: "You talk.",
    titleB: "Scrivano takes notes.",
    lead: "It records your meetings, classes and voice notes, turns them into text and writes the notes for you: a summary, the tasks with their owners and dates, and the decisions. All of it runs on your own computer. Your audio never leaves it.",
    ctaPrimary: "Get it from the Snap Store",
    ctaSecondary: "View the code on GitHub",
    facts: ["Free and MIT", "No accounts, no telemetry", "English and Spanish"],
    shotAlt:
      "Scrivano showing the recordings library and the executive summary of the “v1.4 launch plan” meeting, with key points, agreements and risks linked to their minute.",
  },
  demo: {
    kicker: "Demo",
    title: "From audio to notes, in four steps",
    lead: "A simulated walkthrough built from real screenshots of the app. It is not the live app: it shows what it does before you install it.",
    badge: "Simulated demo · real screenshots",
    play: "Play walkthrough",
    pause: "Pause walkthrough",
    stepOf: "Step {n} of {total}",
    tabsLabel: "Demo steps",
    steps: [
      {
        label: "Record",
        title: "Record both sides of the call",
        body: "Your microphone and the computer's sound are saved as two tracks, with a live waveform or spectrum and a “signal detected” check for each one.",
      },
      {
        label: "Transcribe",
        title: "Whisper turns it into text on your computer",
        body: "Search the transcript, edit a segment, or click any line to hear it.",
      },
      {
        label: "Summarize",
        title: "The notes write themselves",
        body: "Tasks with owners and dates, decisions and a summary. Every point keeps the quote and the second it came from; you confirm, edit or discard.",
      },
      {
        label: "Ask",
        title: "Ask this meeting",
        body: "Ask about one recording or every meeting in a category. Answers come with links to the moments that back them up.",
      },
    ],
  },
  features: {
    kicker: "Features",
    title: "Everything you need after the call ends",
    lead: "What Scrivano 2.0 includes, no fine print.",
    items: {
      dual: {
        title: "Two tracks, never mixed",
        body: "Microphone and system audio kept apart, with level meters, pause, markers and the option to mute your own track.",
      },
      whisper: {
        title: "Local Whisper, on GPU or CPU",
        body: "Large v3 Turbo by default. It uses your graphics card through Vulkan (NVIDIA, AMD, Intel) and falls back to the CPU.",
        stat: "51.6 s of Spanish audio transcribed in 0.78 s",
        statNote: "A single measurement, on an RTX 4070 Laptop GPU with Vulkan. Your numbers will depend on your hardware and model.",
      },
      models: {
        title: "Models on demand, verified",
        body: "Download only the models you pick, from a pinned Hugging Face commit, checked with SHA-256.",
      },
      ai: {
        title: "Local AI, your way",
        body: "Integrated AI with llama.cpp (Qwen 3.5 4B by default), Ollama with your models, or any OpenAI-compatible server on your computer.",
      },
      evidence: {
        title: "Notes with evidence",
        body: "Summary, tasks, decisions and Jira drafts. Every point links to the second of the recording, and the app checks the quote really is in the transcript.",
      },
      ask: {
        title: "Ask this meeting",
        body: "Answers that cite their sources, about one meeting or a whole project.",
      },
      search: {
        title: "Search and name voices",
        body: "Search the transcript, “Me” for your microphone, and names you choose for the other people.",
      },
      export: {
        title: "Export to what you use",
        body: "Markdown, TXT, SRT, WebVTT and JSON; tasks and Jira drafts to CSV or JSON.",
      },
      comfort: {
        title: "Made for every day",
        body: "Tray icon while recording, keyboard shortcuts you can change, light and dark themes, English and Spanish interface, and a “Clearer voice” equalizer for quiet microphones.",
      },
    },
  },
  flow: {
    kicker: "How it works",
    title: "One meeting, start to finish",
    steps: [
      {
        title: "Before: pick your model once",
        body: "An assistant checks your sound devices and downloads the recommended transcription model. You choose it, and it stays on your computer.",
        shot: "08-onboarding-model",
      },
      {
        title: "During: record without thinking about it",
        body: "You can close the window while it records. If the computer shuts down or the app crashes, the recording is recovered on the next start.",
        shot: "02-recording",
      },
      {
        title: "After: review, don't transcribe",
        body: "Read the transcript, jump to any line, and let the local AI propose the tasks with their owner, date and the quote they came from.",
        shot: "04-tasks",
      },
      {
        title: "Later: ask and export",
        body: "When does the beta ship? Ask, and hear the exact moment. Then export the notes or the subtitles.",
        shot: "05-ask-this-meeting",
      },
    ],
  },
  calculator: {
    kicker: "Productivity",
    title: "How much time do you spend taking notes?",
    lead: "Do your own math. It is not a promise: it is your estimate, with your numbers.",
    meetings: "Meetings per week",
    minutes: "Minutes taking and cleaning up notes per meeting",
    weeks: "Working weeks per year",
    resultWeek: "Per week",
    resultYear: "Per year",
    hours: "hours",
    estimateLabel: "Your estimate",
    disclaimer:
      "This is the time you spend writing notes today, calculated only from the numbers you entered. Scrivano drafts the notes, but you will still review them, so your real savings will be lower and depend on you.",
    formula: "Formula: meetings × minutes × weeks ÷ 60.",
  },
  privacy: {
    kicker: "Privacy",
    title: "Your conversations belong to you.",
    lead: "Scrivano is private by default. Nothing leaves your computer unless you set it up that way.",
    points: [
      {
        title: "Everything stays on your computer",
        body: "Audio, transcripts and notes are saved on your disk: recordings in the folder you choose, and the library in a local SQLite database.",
      },
      {
        title: "It only downloads what you pick",
        body: "The only downloads are the models you select, from Hugging Face, verified by checksum.",
      },
      {
        title: "You decide where the AI runs",
        body: "AI requests go to the integrated model, or to the Ollama or OpenAI-compatible server address you configure. If you point it to another machine, the text goes there; by default, it never leaves your computer.",
      },
      {
        title: "No accounts, no telemetry",
        body: "No sign-up and no tracking. And the code is open (MIT): you can read it and check.",
      },
    ],
  },
  gallery: {
    kicker: "Screenshots",
    title: "This is Scrivano",
    lead: "Real screenshots of version 2.0. All the data shown is fictional.",
    themeLabel: "Screenshot theme",
    light: "Light",
    dark: "Dark",
    open: "Enlarge: {caption}",
    close: "Close",
    prev: "Previous screenshot",
    next: "Next screenshot",
    counter: "{n} of {total}",
  },
  shots: {
    "01-library-summary": {
      caption: "Library and executive summary",
      alt: "Recordings library grouped by date and the executive summary of a meeting, with key points, agreements and risks, each with its minute.",
    },
    "02-recording": {
      caption: "Recording: microphone and system sound on separate tracks",
      alt: "Recording in progress with two tracks, microphone and system audio, each with its spectrum, level meter and a “signal detected” check.",
    },
    "03-transcript-search": {
      caption: "Transcript search",
      alt: "A meeting transcript with an active search and the matches highlighted in their timestamped segments.",
    },
    "04-tasks": {
      caption: "Tasks with owners, dates and the quote they came from",
      alt: "Tasks suggested by the AI from a meeting, each with owner, date, minute and the quote it came from, and buttons to confirm, discard or edit.",
    },
    "05-ask-this-meeting": {
      caption: "Ask this meeting, with sources",
      alt: "The meeting's decisions and a question about when the beta ships, answered with links to the minutes that back it up.",
    },
    "06-settings-transcription": {
      caption: "Transcription settings",
      alt: "Transcription settings listing the available Whisper models, their size and a button to download each one.",
    },
    "07-settings-ai": {
      caption: "Integrated AI: pick a model and download it once",
      alt: "AI settings with the integrated AI selected and the list of local models to download.",
    },
    "08-onboarding-model": {
      caption: "First-run assistant",
      alt: "First-run assistant recommending and downloading the transcription model.",
    },
  },
  download: {
    kicker: "Download",
    title: "Start remembering more and writing less.",
    lead: "Scrivano is free and open source. Install it from the Snap Store or download a published release on GitHub.",
    snap: "Get it from the Snap Store",
    releases: "Releases on GitHub",
    commandLabel: "Install from the terminal",
    copy: "Copy",
    copied: "Copied",
    copyFailed: "Could not copy",
    copyLabel: "Copy the command {command}",
    connectNote: "If the snap cannot hear your microphone or the computer's sound, connect its audio interfaces:",
    macTitle: "macOS on Apple Silicon (experimental)",
    macNote:
      "There is a binary for Macs with an M1 chip or later. It is experimental: it records the microphone through Homebrew's PulseAudio, does not include the integrated AI (you can use Ollama or another server), and is not signed by Apple. Download it and run it from Terminal:",
    macButton: "Download for macOS",
    version: "Version {version}",
    releaseNotes: "What's new",
    requirementsTitle: "Requirements",
    requirements: [
      "Linux on x86_64 with PulseAudio or PipeWire (with its PulseAudio layer).",
      "Optional: a graphics card with a Vulkan driver for faster transcription and AI notes.",
      "The integrated AI needs a CPU with AVX2 (most CPUs from 2013 on).",
      "Disk: about 0.6 GB for the recommended transcription model, plus 1.3 to 5 GB for an AI model if you want notes.",
    ],
  },
  extension: {
    kicker: "Google Meet extension",
    title: "Your Meet meetings, with names attached.",
    lead: "Scrivano for Google Meet is an optional extension that adds the meeting title, the participants and who spoke to your Meet recordings. Scrivano works the same without it.",
    points: [
      {
        title: "Title and participants",
        body: "Meet meetings are saved with their title and the participants' names.",
      },
      {
        title: "Who spoke",
        body: "The transcript shows which participant was speaking at each moment, with the moments you mark (Ctrl+Alt+B) and who was presenting.",
      },
      {
        title: "Records with the call, if you want",
        body: "Optionally, Scrivano starts recording when the Meet call starts and stops when it ends. It is off by default.",
      },
      {
        title: "Records nothing, no internet",
        body: "The extension records no audio: Scrivano does that. It only talks to the Scrivano app on your computer, makes no network requests and stores nothing about your calls.",
      },
    ],
    stepsTitle: "How to install it",
    steps: [
      "Install Scrivano or update it to the latest version.",
      "Install the extension from the Chrome Web Store in Google Chrome, Chromium, Brave or Microsoft Edge.",
      "In Scrivano, open Settings → System and, under “Browser integration”, check “Connect with the browser extension” and save the changes. Then click “Install for my browsers” to install the connector, and restart the browser if it was open. In the snap, Scrivano shows you a command to paste into a terminal.",
    ],
    platform: "The connector is available on Linux, for Google Chrome, Chromium, Brave and Microsoft Edge.",
    store: "Install from the Chrome Web Store",
    soon: "Coming soon to the Chrome Web Store",
    consent: "You are responsible for telling the participants in good time, before you record, and for getting their consent where the law requires it. Scrivano is not responsible for how you use recordings.",
    privacyLink: "Extension privacy",
    shotAlt:
      "Scrivano settings, System section: the Browser integration card with “Connect with the browser extension” checked, automatic recording for Meet calls, and the “Install for my browsers” button.",
  },
  faq: {
    kicker: "FAQ",
    title: "Frequently asked questions",
    items: [
      {
        q: "How much does it cost?",
        a: "Nothing. Scrivano is free and open source under the MIT license. If it saves you time, you can buy me a coffee on Ko-fi, but you don't have to.",
      },
      {
        q: "Does my audio leave my computer?",
        a: "No. Recording, transcription and notes are processed on your computer. Only if you configure Ollama or an OpenAI-compatible server on another machine is the text sent to that address.",
      },
      {
        q: "Does it work offline?",
        a: "Yes, once the models are downloaded. You only need internet to download the models you choose.",
      },
      {
        q: "Do I need a graphics card?",
        a: "No. With a Vulkan-capable GPU (NVIDIA, AMD or Intel) transcription is faster; without one it uses the CPU. The integrated AI needs a CPU with AVX2.",
      },
      {
        q: "Is there a Windows or macOS version?",
        a: "Not for Windows. For macOS on Apple Silicon there is an experimental binary in the Download section: it records the microphone, does not include the integrated AI, and is not signed. The full version is the Linux one on x86_64.",
      },
      {
        q: "Which languages does it support?",
        a: "The interface is in English and Spanish, switchable live in Settings. The notes are written in the language of each recording.",
      },
      {
        q: "Are the AI notes always right?",
        a: "Not always: the AI suggests and you confirm, edit or discard. That is why every point keeps the quote and the second it came from, and the app checks the quote really is in the transcript.",
      },
      {
        q: "Can I record other people?",
        a: "That depends on the laws where you live and your organization's rules. Tell every participant in good time, before you start, and ask for their consent: silence is not consent. You are responsible for complying with the law; Scrivano's authors are not responsible for how you use recordings or for their legal consequences. The details are in the Terms of Use.",
      },
      {
        q: "Can I build it myself?",
        a: "Yes. The code and the build instructions, with or without a GPU, are in the GitHub repository.",
      },
    ],
  },
  footer: {
    tagline: "Records, transcribes and writes the notes of your meetings. On your computer.",
    license: "MIT License",
    github: "GitHub",
    snap: "Snap Store",
    releases: "Releases",
    kofi: "Support on Ko-fi",
    data: "The data in the screenshots is fictional.",
    copyright: "© 2026 Gustavo Gutierrez",
    extensionPrivacy: "Google Meet extension privacy",
  },
  legal,
  extensionPrivacy: {
    meta: {
      title: "Privacy Policy — Scrivano for Google Meet",
      description:
        "Privacy policy of the Scrivano for Google Meet browser extension. No data leaves your computer: the extension only talks to the Scrivano app on the same computer.",
    },
    kicker: "Chrome extension",
    title: "Privacy Policy",
    product: "Scrivano for Google Meet: browser extension.",
    effective: "Effective date and last updated:",
    effectiveDate: "December 16, 2026",
    effectiveDateIso: "2026-12-16",
    summaryTitle: "No data leaves your computer.",
    summary:
      "The extension does not collect, send, sell or share any personal data with the developer or any third party. It makes no network requests, has no analytics, loads no remote code and needs no account. It only talks to the Scrivano desktop app on the same computer.",
    sections: [
      {
        id: "reads",
        title: "What the extension reads",
        body: [
          "The extension only runs on Google Meet (meet.google.com), on call pages and while you are in a call. There it reads only:",
        ],
        items: [
          { text: "The meeting code (from the address) and the meeting title shown on the page." },
          { text: "The names of the participants shown on the page, including your own name, so Scrivano can tell you apart from the others." },
          { text: "Which participant is speaking, and when." },
          { text: "Who is presenting their screen, and when (only the name Meet shows on the presentation)." },
          { text: "The moments you mark yourself with “Mark moment” (or Ctrl+Alt+B): the time and the kind you chose (decision, task, important)." },
        ],
        after: [
          "It never reads or records audio, video, emails, other tabs or other websites, and it never reads your clipboard.",
          "Chat: the extension does not read the chat, with one exception. After you use “Notify in chat”, for up to two minutes it compares the chat messages shown on the page with its own heads-up message, only to confirm that you sent it. This happens in memory: it ignores every other chat message and never stores or sends their content.",
        ],
      },
      {
        id: "where",
        title: "Where the data goes",
        body: [
          "This information goes only to the Scrivano app on the same computer, through Chrome Native Messaging: the browser starts Scrivano's local helper program, which passes it to the app over a private connection that only your user account can open.",
          "The extension sends: the extension version; when the call starts and ends, with its code, title and address; the participant names, including yours; who is speaking; who is presenting; the moments you mark; and, when you send the heads-up in the chat, the time and the names of the other participants present. Scrivano keeps the moments and presentation times only while it records that meeting.",
          "The extension makes no network requests, includes no analytics or tracking, loads no remote code and uses no accounts. Nothing reaches the developer or any other third party.",
          "If you later choose to send a transcript to an AI provider in Scrivano, the participant names in it go with it, as Scrivano explains before every send.",
        ],
      },
      {
        id: "stored",
        title: "What is stored, and where",
        body: [
          "The Scrivano app saves the meeting details with the recording, in its local database on your computer. You can review and delete them in Scrivano.",
          "The extension itself stores only:",
        ],
        items: [
          { code: "chrome.storage.session", text: "the browser's session storage, which is kept in memory and cleared when the browser closes: the status of its connection to the Scrivano app (whether it is running and whether it is recording) and whether reading the Meet page works, to show them in its popup." },
          { code: "chrome.storage.local", text: "the browser's local storage: only the position of the Scrivano panel on the page (two numbers, x and y), so it stays where you dragged it." },
        ],
        after: ["Nothing about your calls, the participants or the chat is stored by the extension."],
      },
      {
        id: "clipboard",
        title: "Clipboard",
        body: [
          "If “Notify in chat” cannot find the Meet chat box, the extension copies the heads-up text to your clipboard so you can paste it yourself, and says so in the panel. It only writes that text, when you ask for it, and never reads the clipboard.",
        ],
      },
      {
        id: "permissions",
        title: "Permissions",
        body: [],
        items: [
          { code: "nativeMessaging", text: "to talk to the Scrivano app on your computer." },
          { code: "storage", text: "to keep the connection status for the popup (session storage) and the position of the Scrivano panel (local storage)." },
          { code: "https://meet.google.com/*", text: "a content script on Google Meet pages only (no other sites, no other host permissions), to read the call details listed above and show the Scrivano panel." },
        ],
      },
      {
        id: "sharing",
        title: "Sale and sharing of data",
        body: [
          "Your data is not sold, transferred or shared with third parties, and is not used for advertising, creditworthiness or any purpose unrelated to the extension's single purpose: connecting Google Meet calls to the Scrivano app on your computer.",
        ],
      },
      {
        id: "recording",
        title: "Recording and consent",
        body: [
          "Recording is done by the Scrivano app, never by the extension. Automatic recording is off by default. While Scrivano records, the extension shows one small Scrivano panel in Meet with a reminder to tell the participants, and opens it again when someone joins after the heads-up was sent.",
          "The “Notify in chat” button writes a heads-up in the Meet chat box that asks the participants to reply. You send it yourself; the extension never sends chat messages and never overwrites a draft. When the extension sees that you sent it, Scrivano saves the time and the names of the participants present with the recording, as a record that you told them.",
          "These tools help you inform people; they do not get consent for you. You are responsible for telling every participant, in good time and before you start, that the meeting is being recorded and transcribed, for getting their consent where the law requires it, and for complying with the laws of your country. Scrivano's authors are not responsible for how recordings are used or for their legal consequences.",
        ],
      },
      {
        id: "deletion",
        title: "Deleting your data",
        body: [
          "Permanently deleting a recording in Scrivano also deletes its meeting details, participant names, the record of the heads-up, marked moments and presentation times. Removing the extension deletes its session data and the panel position.",
        ],
      },
    ],
    contactTitle: "Contact",
    contact: "For any question about this policy, open an issue in the GitHub repository:",
    backHome: "Back to the Scrivano page",
  },
  notFound: {
    title: "Page not found",
    body: "This page does not exist.",
    home: "Go to the home page",
  },
};

export default en;

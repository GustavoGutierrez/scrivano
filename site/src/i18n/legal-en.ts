/** English copy of the legal pages: a translation of `legal-es.ts` (same shape). */
import type { PolicySection } from "./es";
import type { LegalCopy } from "./legal-es";
import { EXTENSION_PRIVACY_PATH, LEGAL_PATHS, SUPPORT_LINKS } from "../lib/site";

const EFFECTIVE = "Effective date and last updated:";
const EFFECTIVE_DATE = "December 15, 2026";
const TERMS_DATE = "December 16, 2026";
const BACK = "Back to the Scrivano page";
const CONTACT =
  "General questions can be asked in a GitHub issue, which is public: do not include personal data in it. For anything personal, send a direct message on LinkedIn.";

const legal: LegalCopy = {
  nav: "Legal information",
  links: {
    privacy: "Privacy",
    dataProcessing: "Data processing",
    cookies: "Cookies",
    terms: "Terms of use",
  },
  controller: {
    name: "Data controller",
    nature: "individual",
    city: "Domicile",
    issues: "General questions (public)",
    linkedin: "Direct message (private)",
  },
  pages: {
    privacy: {
      meta: {
        title: "Privacy Policy — Scrivano",
        description:
          "What data is involved when you use the Scrivano website, desktop app and extension. Scrivano runs on your computer: no accounts, analytics or telemetry.",
      },
      kicker: "Legal",
      title: "Privacy Policy",
      product: "The Scrivano website, the Scrivano desktop app and the Scrivano for Google Meet extension.",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "Scrivano runs on your computer.",
      summary:
        "Recordings, transcripts and notes are created and stored on your own computer, and the project's controller never receives them. Scrivano has no accounts, analytics or telemetry. The app only connects to the internet to download the models you pick or, if you turn it on, to send text to the AI provider you configure.",
      sections: [
        {
          id: "scope",
          title: "Scope",
          body: [
            "This policy explains what data is involved when you use the Scrivano website (gustavogutierrez.github.io/scrivano), the Scrivano desktop app and the Scrivano for Google Meet extension, who processes it and what control you have over it.",
            "The project's controller is identified in the “Contact” section. How the controller processes personal data, your rights and how to exercise them are set out in the Personal Data Processing Policy, adopted under Colombian Law 1581 of 2012.",
          ],
          links: [{ href: LEGAL_PATHS.dataProcessing, label: "Personal Data Processing Policy" }],
        },
        {
          id: "receives",
          title: "What the controller receives",
          body: [
            "In the normal use of the website, the app and the extension, the controller receives no personal data: there are no user accounts, forms, analytics, telemetry or automatic error reports.",
            "The controller only receives what you choose to send: what you post in a GitHub issue (with your username, which GitHub shows publicly) or what you write in a LinkedIn direct message (with the profile details LinkedIn shows).",
          ],
        },
        {
          id: "website",
          title: "Website",
          body: [
            "The website is a static page hosted on GitHub Pages. It uses no cookies, analytics, advertising or third-party resources: fonts, images and scripts are served from the site itself.",
            "It only keeps your theme and language preference in your browser's local storage, and they never leave your browser. The details are in the Cookie Policy.",
            "GitHub, as the hosting provider, receives technical data about each visit, such as your IP address, and processes it under its own privacy statement. The controller has no access to those logs.",
          ],
          links: [
            { href: LEGAL_PATHS.cookies, label: "Cookie Policy" },
            { href: SUPPORT_LINKS.githubPrivacy, label: "GitHub General Privacy Statement" },
          ],
        },
        {
          id: "app",
          title: "Desktop app",
          body: [
            "Recording, transcription with Whisper and note writing with the integrated AI happen on your computer. Recordings, transcripts, notes, the names you give to voices and participants, and your settings are stored on your computer, in folders you control. You can review, export and delete them in Scrivano.",
            "The app only connects to other computers in these cases:",
          ],
          items: [
            {
              text: "Model downloads: when you choose to download a transcription or AI model, it is downloaded over HTTPS from Hugging Face (huggingface.co) and verified with SHA-256. The request only names the file and a generic app identifier (Scrivano and its version), with no data about you; as with any download, Hugging Face receives your IP address.",
            },
            {
              text: "AI servers you configure: if you choose Ollama or a server with the OpenAI API, Scrivano connects to the address you enter, which by default is your own computer. An address on another computer is only accepted if you explicitly allow it in the settings, and then the text travels to that computer.",
            },
            {
              text: "Optional remote AI providers: a remote OpenAI-compatible server, OpenRouter or your ChatGPT plan. Only if you choose one does the meeting text being processed leave your computer for that provider. Each server is confirmed once and, before every request, Scrivano shows you the provider, the model and the exact text. That provider processes the data under its own terms, in a direct relationship with you; the text never goes through the controller.",
            },
            {
              text: "Signing in with OpenRouter or ChatGPT: if you use it, Scrivano opens your browser so you can sign in to that service, and receives the authorization at a local address on your own computer.",
            },
          ],
          after: [
            "API keys and sign-in sessions are stored in the system keyring. When it is unavailable, they are stored unencrypted in a file in your configuration folder that only your user can read, and the app says so.",
            "The app sends no telemetry and does not check for updates on its own. If you installed it from the Snap Store, updates are handled by the Snap system on your computer.",
          ],
        },
        {
          id: "extension",
          title: "Scrivano for Google Meet extension",
          body: [
            "On Google Meet, the extension reads the meeting code and title, the participants' names (including yours), who is speaking, who is presenting and the moments you mark, and hands them only to the Scrivano app on the same computer. It looks at the chat only to confirm that you sent its own recording notice, and ignores every other message. It makes no network requests and sends no data to the controller or to third parties. The details are in its privacy policy.",
          ],
          links: [{ href: EXTENSION_PRIVACY_PATH, label: "Google Meet extension privacy policy" }],
        },
        {
          id: "recordings",
          title: "Recording other people",
          body: [
            "When you record a meeting, you decide what is recorded, where it is stored and who it is shared with. Participants' voices and what they say can be personal data, and even sensitive data. You are the one who must inform them and obtain their consent where the law requires it, as the Terms of Use explain.",
          ],
          links: [{ href: LEGAL_PATHS.terms, label: "Terms of Use" }],
        },
        {
          id: "third-parties",
          title: "Third-party services",
          body: [
            "When you download Scrivano from the Snap Store or GitHub, open a GitHub issue, write on LinkedIn or donate on Ko-fi, those services process your data under their own policies. If you donate, the controller may see the details Ko-fi shows about the donation, such as the name or message you enter.",
          ],
        },
        {
          id: "rights",
          title: "Your rights",
          body: [
            "You can access, update, correct and delete the personal data the controller processes, and withdraw your authorization, as explained in the Personal Data Processing Policy. Data that exists only on your computer is under your direct control: the controller has no access to it.",
          ],
        },
        {
          id: "changes",
          title: "Changes to this policy",
          body: [
            "If this policy changes, the new version will be published on this page, with its date, before it takes effect. Significant changes will also be announced in the Scrivano repository on GitHub.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contact",
      contact: CONTACT,
      backHome: BACK,
    },
    dataProcessing: {
      meta: {
        title: "Personal Data Processing Policy — Scrivano",
        description:
          "Personal data processing policy of the Scrivano project under Colombian Law 1581 of 2012 and Decree 1377 of 2013: controller, purposes, rights, and the procedure for queries and complaints.",
      },
      kicker: "Legal",
      title: "Personal Data Processing Policy",
      product: "Colombian Statutory Law 1581 of 2012 and Decree 1377 of 2013, compiled in Single Regulatory Decree 1074 of 2015.",
      effective: EFFECTIVE,
      effectiveDate: EFFECTIVE_DATE,
      summaryTitle: "The controller processes very little personal data.",
      summary:
        "Scrivano runs on each user's computer: recordings, transcripts and notes never reach the controller. The controller only processes the data a person voluntarily sends when getting in touch, and only to respond to them.",
      sections: [
        {
          id: "controller",
          title: "1. Data controller",
          body: ["The controller (Responsable del Tratamiento) of the personal data covered by this policy is:"],
          controller: true,
        },
        {
          id: "scope",
          title: "2. Legal framework and scope",
          body: [
            "This policy is adopted in compliance with Statutory Law 1581 of 2012 and Decree 1377 of 2013, compiled in Single Regulatory Decree 1074 of 2015 (Book 2, Part 2, Title 2, Chapter 25). It applies to the personal data the controller processes in connection with the Scrivano project: the website, the desktop app and the Google Meet extension.",
            "Scrivano is free software that runs on each user's computer. This policy therefore distinguishes between the data the controller receives and processes, which is very little, and the data each user processes on their own computer, which the controller cannot access.",
          ],
        },
        {
          id: "purposes",
          title: "3. Data the controller processes and purposes",
          body: ["The controller only processes the following data, and only when the data subject provides it voluntarily:"],
          items: [
            {
              text: "GitHub communications: the username and the content the data subject posts when opening an issue or taking part in the repository. Purpose: answering questions, bug reports and contributions. These posts are public and GitHub processes them under its own terms.",
            },
            {
              text: "LinkedIn direct messages: the profile details LinkedIn shows and the content of the message. Purpose: answering the query or request, including queries and complaints about personal data, and keeping a record of the response.",
            },
            {
              text: "Ko-fi donations: the details Ko-fi shows the controller about the donation, such as the name or message the donor enters. Purpose: receiving and acknowledging support for the project.",
            },
          ],
          after: [
            "The controller collects no personal data through the website, the app or the extension: there are no accounts, forms, cookies, analytics or telemetry. The controller does not sell, transfer or share personal data with third parties, and does not use it for advertising.",
            "Communications are kept on the GitHub, LinkedIn and Ko-fi services, which may store them outside Colombia under their own terms.",
          ],
        },
        {
          id: "local",
          title: "4. Data each user processes on their own computer",
          body: [
            "The Scrivano app records audio, transcribes it and writes notes on the user's computer. Recordings, transcripts, notes, participants' names and other content are stored only on that computer, in folders the user chooses and controls. The controller cannot access them, does not receive them and does not process them.",
            "For that information, the controller acts neither as controller nor as processor. The user decides what to record, for what purpose, how long to keep it and who to share it with. When the use is exclusively personal or domestic, Law 1581 of 2012 does not apply to those databases (article 2, item a); when it is not, for example in a company, the user must meet the applicable obligations, including informing the people recorded and obtaining their authorization.",
            "If the user chooses a remote AI provider, the text is sent directly from their computer to that provider, never to the controller.",
          ],
        },
        {
          id: "sensitive",
          title: "5. Sensitive data and children's data",
          body: [
            "Voice recordings and what is said in them may contain sensitive data, for example about the health, political opinions or religious beliefs of the speakers. The controller does not process sensitive data: those recordings are processed only by the user, on their own computer.",
            "The controller does not ask for sensitive data through its contact channels, and the data subject is not obliged to provide it (article 6 of Law 1581 of 2012). If they include it on their own initiative, it will only be used to respond to their request.",
            "The controller does not knowingly process personal data of children and adolescents.",
          ],
        },
        {
          id: "authorization",
          title: "6. Authorization",
          body: [
            "By writing to the controller or posting in the repository, the data subject freely and voluntarily provides their data for the purpose stated in section 3. That unequivocal conduct constitutes their authorization (article 7 of Decree 1377 of 2013), and the message received serves as proof of it.",
            "The data subject may withdraw the authorization and request the deletion of their data at any time, unless there is a legal or contractual duty to keep it (article 9 of Decree 1377 of 2013).",
          ],
        },
        {
          id: "rights",
          title: "7. Rights of the data subject",
          body: ["Under article 8 of Law 1581 of 2012, the data subject has the right to:"],
          items: [
            {
              text: "Access, update and correct their personal data held by the controller, in particular data that is partial, inaccurate, incomplete, fragmented or misleading, or whose processing is prohibited or has not been authorized.",
            },
            { text: "Request proof of the authorization given, except where it is not required under article 10 of Law 1581 of 2012." },
            { text: "Be informed by the controller, on request, of how their personal data has been used." },
            {
              text: "File complaints with the Superintendence of Industry and Commerce (SIC) for breaches of Law 1581 of 2012 and the rules that amend, add to or complement it, once the query or complaint procedure with the controller has been exhausted.",
            },
            {
              text: "Withdraw the authorization and request the deletion of their data when the processing does not respect constitutional and legal principles, rights and guarantees, and at any time when there is no legal or contractual duty to keep it.",
            },
            { text: "Access their personal data being processed free of charge." },
          ],
          after: [
            "These rights may be exercised by the data subject, their successors, their representative or attorney, and anyone acting under a stipulation for the benefit of another (article 20 of Decree 1377 of 2013).",
          ],
        },
        {
          id: "attention",
          title: "8. Person in charge of queries and complaints",
          body: [
            "Queries, complaints and requests about personal data are handled directly by Gustavo Gutiérrez, as the data controller, through either of these channels:",
          ],
          items: [
            { text: "A LinkedIn direct message, which is private and the recommended channel for these requests." },
            {
              text: "An issue in the Scrivano repository on GitHub. Issues are public: do not post personal data or the content of your request in them. Just say that you want to exercise your rights over personal data and ask for a private channel, which will be provided to continue the process.",
            },
          ],
          after: [
            "To protect the data, the controller may ask for reasonable information to verify the identity of the person making the request.",
          ],
          links: [
            { href: SUPPORT_LINKS.linkedin, label: "LinkedIn: Gustavo Gutiérrez" },
            { href: SUPPORT_LINKS.issues, label: "Scrivano issues on GitHub" },
          ],
        },
        {
          id: "queries",
          title: "9. Query procedure",
          body: [
            "The data subject or their successors may consult the personal information held in the controller's databases through the channels in section 8 (article 14 of Law 1581 of 2012).",
            "The query will be answered within a maximum of ten (10) business days from the date it is received. When it cannot be answered within that period, the person will be told the reasons for the delay and the date it will be answered, which may in no case exceed five (5) business days after the first period expires.",
          ],
        },
        {
          id: "claims",
          title: "10. Complaint procedure",
          body: [
            "The data subject or their successors who believe the information should be corrected, updated or deleted, or who notice an alleged breach of Law 1581 of 2012, may file a complaint through the channels in section 8, under article 15 of that law:",
          ],
          items: [
            {
              text: "The complaint must include the data subject's identification, a description of the facts behind it, how they want to receive the answer, and any documents they wish to rely on.",
            },
            {
              text: "If the complaint is incomplete, the person will be asked, within five (5) days of its receipt, to correct it. If two (2) months pass from that request without the information being provided, the complaint will be deemed withdrawn.",
            },
            {
              text: "If whoever receives the complaint is not competent to resolve it, they will forward it to the right party within a maximum of two (2) business days and inform the person.",
            },
            {
              text: "Once the complete complaint is received, a note reading “complaint in process” (reclamo en trámite) and its reason will be added to the database within two (2) business days, and kept until the complaint is decided.",
            },
            {
              text: "The maximum period to resolve the complaint is fifteen (15) business days from the day after it is received. When it cannot be resolved within that period, the person will be told the reasons for the delay and the date it will be resolved, which may in no case exceed eight (8) business days after the first period expires.",
            },
          ],
          after: [
            "The data subject may only file a complaint with the Superintendence of Industry and Commerce after exhausting the query or complaint procedure with the controller (article 16 of Law 1581 of 2012).",
          ],
          links: [{ href: SUPPORT_LINKS.sic, label: "Superintendence of Industry and Commerce (sic.gov.co, in Spanish)" }],
        },
        {
          id: "retention",
          title: "11. Security, retention and validity of the databases",
          body: [
            "Data is kept only as long as needed to respond to the request and keep a record of the response, unless the data subject asks for its deletion earlier or there is a legal duty to keep it. The controller applies reasonable measures to protect it, such as authenticated access to its accounts.",
            "The controller's databases will remain in force for as long as the Scrivano project continues and the purposes described in this policy apply.",
          ],
        },
        {
          id: "effective",
          title: "12. Effective date and changes",
          body: [
            "This policy takes effect on December 15, 2026 and remains in force for as long as the controller processes personal data in connection with Scrivano.",
            "Any substantial change, in particular to the controller's identification or the purpose of the processing, will be communicated before it applies, by publishing the new version on this page with its date and announcing it in the Scrivano repository on GitHub. If the change concerns the purpose of the processing, a new authorization will be requested (article 5 of Decree 1377 of 2013).",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contact",
      contact:
        "For queries and complaints about personal data, preferably use a LinkedIn direct message. If you open a GitHub issue, do not include personal data: it is public.",
      backHome: BACK,
    },
    cookies: {
      meta: {
        title: "Cookie Policy — Scrivano",
        description:
          "The Scrivano website uses no cookies or trackers. It only keeps your theme and language preference in your browser.",
      },
      kicker: "Legal",
      title: "Cookie Policy",
      product: "The Scrivano website (gustavogutierrez.github.io/scrivano).",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "This website uses no cookies.",
      summary:
        "There are no cookies, analytics, advertising or third-party trackers. The site only keeps two preferences in your browser, the theme and the language, and never sends them to any server.",
      sections: [
        {
          id: "what",
          title: "What cookies and local storage are",
          body: [
            "Cookies are small files a website stores in your browser, which the browser sends to the server on every visit. Local storage (localStorage) is a similar space that only the site itself can read from your browser and that is not sent to the server.",
            "In line with the transparency principle of Colombian Law 1581 of 2012, this policy lists everything the site stores in your browser.",
          ],
        },
        {
          id: "cookies",
          title: "Cookies",
          body: [
            "The Scrivano website sets no cookies and includes no third-party services that set them: no analytics, advertising, social media buttons, embedded videos or external fonts.",
          ],
        },
        {
          id: "storage",
          title: "What the site stores in your browser",
          body: ["The site uses your browser's local storage only for these two preferences:"],
          items: [
            {
              code: "theme",
              text: "the theme you picked with the theme button (“light” or “dark”). It is removed when you go back to following the system theme.",
            },
            {
              code: "locale",
              text: "the language you picked with the language switch (“es” or “en”), to open the site in that language next time.",
            },
          ],
          after: [
            "These values do not identify you, are not sent to any server and are not shared with anyone. They do not expire on their own: they stay until you delete them. Since they only remember preferences you choose, the site shows no cookie banner.",
          ],
        },
        {
          id: "hosting",
          title: "Hosting on GitHub Pages",
          body: [
            "The site is hosted on GitHub Pages, a GitHub service. Like any web server, GitHub receives technical data about each visit, such as your IP address, your browser and the page requested, and may log it to provide and protect the service. Scrivano's controller has no access to those logs. GitHub processes them under its General Privacy Statement.",
          ],
          links: [{ href: SUPPORT_LINKS.githubPrivacy, label: "GitHub General Privacy Statement" }],
        },
        {
          id: "delete",
          title: "How to delete or block this data",
          body: [
            "You can delete this site's local storage in your browser settings, under privacy or site data (for example “Clear browsing data” or “Cookies and site data”). In a private window it is deleted when you close the window.",
            "To go back to following the system theme without deleting anything, press the theme button until it shows the system icon: that removes the saved preference.",
            "If your browser blocks storage, the site keeps working; it just won't remember your theme and language.",
          ],
        },
        {
          id: "app",
          title: "App and extension",
          body: [
            "The Scrivano desktop app and the Google Meet extension use no cookies. The extension only uses the browser's extension storage: session storage for its connection status, and local storage for the position of its panel on the Meet page, as its privacy policy explains.",
          ],
          links: [
            { href: EXTENSION_PRIVACY_PATH, label: "Google Meet extension privacy policy" },
            { href: LEGAL_PATHS.privacy, label: "Privacy Policy" },
          ],
        },
        {
          id: "changes",
          title: "Changes to this policy",
          body: [
            "If the site starts using cookies or other storage technologies, this policy will be updated before it does and, if they are not strictly necessary, your consent will be requested.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contact",
      contact: CONTACT,
      backHome: BACK,
    },
    terms: {
      meta: {
        title: "Terms of Use — Scrivano",
        description:
          "Terms of use of the Scrivano website and software: MIT license, no warranty, your responsibility when recording other people, and Colombian law.",
      },
      kicker: "Legal",
      title: "Terms of Use",
      product: "The Scrivano website, the Scrivano desktop app and the Scrivano for Google Meet extension.",
      effective: EFFECTIVE,
      effectiveDate: TERMS_DATE,
      effectiveDateIso: "2026-12-16",
      summaryTitle: "Scrivano is free and open-source software.",
      summary:
        "You may use, copy, modify and distribute it under the MIT license. It is provided as is, without warranty. If you record other people, you are responsible for informing them in good time, before you start, for obtaining their consent where the law requires it, and for complying with the laws of your country. Scrivano's authors are not responsible for how you use recordings or for their legal consequences.",
      sections: [
        {
          id: "acceptance",
          title: "Purpose and acceptance",
          body: [
            "These terms govern the use of the Scrivano website and the Scrivano software (the desktop app and the Google Meet extension), offered by Gustavo Gutiérrez (“the controller”). By using the website or the software you accept these terms. If you do not agree with them, do not use them.",
          ],
        },
        {
          id: "license",
          title: "Software license",
          body: [
            "Scrivano's source code is distributed under the MIT license, which permits using, copying, modifying, merging, publishing, distributing, sublicensing and selling copies of the software, provided the copyright notice and the license text are included. As regards the software, if these terms and the license differ, the license prevails.",
            "Scrivano includes third-party components under their own licenses. The transcription and AI models you download from Hugging Face are governed by the licenses their authors publish.",
          ],
          links: [{ href: SUPPORT_LINKS.license, label: "Scrivano's MIT license text" }],
        },
        {
          id: "free",
          title: "Free of charge",
          body: [
            "The website and the software are free. Donations on Ko-fi are voluntary and do not entitle you to support, features or additional warranties.",
          ],
        },
        {
          id: "warranty",
          title: "No warranty and limitation of liability",
          body: [
            "As the MIT license states, the software is provided “as is”, without warranty of any kind, express or implied, including but not limited to the warranties of merchantability, fitness for a particular purpose and noninfringement. In no event shall the authors or copyright holders be liable for any claim, damages or other liability arising from, out of or in connection with the software or its use or other dealings in it.",
            "In particular, transcripts and AI-generated notes may contain errors or omissions: review them before basing decisions on them. Back up your recordings; the controller cannot recover them because it has no access to them.",
            "These limitations apply to the maximum extent permitted by Colombian law and do not affect rights the law grants that cannot be waived, including, where applicable, those of the Consumer Protection Statute (Law 1480 of 2011).",
          ],
        },
        {
          id: "recording",
          title: "Recording conversations and consent",
          body: [
            "Scrivano can record the computer's audio and the microphone, including meetings and calls with other people. In good time, before you start recording, you must tell every participant that the conversation will be recorded and transcribed and why, and obtain their consent where the law requires it. The same applies to people who join the meeting after it has started. Silence is not consent.",
            "Recording conversations without the participants' knowledge or consent may be unlawful and may violate their privacy and their right to the protection of their personal data. In Colombia, the Constitution protects privacy and the inviolability of private communications (article 15), and other countries have their own rules. You alone are responsible for complying with the ones that apply to you.",
            "The Google Meet extension shows a reminder while Scrivano records, but that notice does not replace your obligation to inform the participants and obtain their consent.",
            "Scrivano is a tool that runs on your computer: its authors do not see, control or prevent what you record or how you use the recordings. You are therefore solely responsible for that use and its legal consequences, in Colombia and in any other country. Scrivano's authors are not responsible for recordings you make without informing the participants or without their consent, or for any claims, penalties or damages arising from them. To the extent permitted by law, you agree to hold the authors harmless from any third-party claim caused by your use of Scrivano.",
            "If you use the recordings for purposes that are not exclusively personal or domestic, for example in a company, you are the controller of that data and must comply with Law 1581 of 2012 or whichever data protection law applies to you.",
          ],
        },
        {
          id: "acceptable-use",
          title: "Acceptable use",
          body: [
            "Do not use Scrivano to record or monitor people without their knowledge, to infringe copyright or other third-party rights, or for any unlawful purpose.",
          ],
        },
        {
          id: "third-parties",
          title: "Third-party services",
          body: [
            "If you connect Scrivano to a remote AI provider (an OpenAI-compatible server, OpenRouter or your ChatGPT plan), that service is governed by its own terms, and the text you send leaves your computer for that provider. The same applies to Google Meet, GitHub, the Snap Store, Hugging Face, LinkedIn and Ko-fi. The controller does not control those services and is not responsible for them.",
            "Google Meet and Chrome are trademarks of Google LLC. Scrivano is an independent project, not affiliated with Google or any of the services mentioned.",
          ],
        },
        {
          id: "website",
          title: "Use of the website",
          body: [
            "The website's content is for information. The data shown in the screenshots is fictional. The website's code is part of the Scrivano repository and is distributed under the same MIT license. The controller may change or withdraw the website at any time.",
          ],
          links: [
            { href: LEGAL_PATHS.privacy, label: "Privacy Policy" },
            { href: LEGAL_PATHS.cookies, label: "Cookie Policy" },
          ],
        },
        {
          id: "law",
          title: "Governing law and jurisdiction",
          body: [
            "These terms are governed by the laws of the Republic of Colombia. Any dispute will be submitted to the competent courts of Bogotá D.C., Colombia, without prejudice to the rights the law grants consumers to go to other authorities.",
          ],
        },
        {
          id: "changes",
          title: "Changes to these terms",
          body: [
            "The controller may update these terms. The new version will be published on this page with its effective date and, if the change is significant, it will also be announced in the Scrivano repository on GitHub.",
          ],
        },
      ] as PolicySection[],
      contactTitle: "Contact",
      contact: CONTACT,
      backHome: BACK,
    },
  },
};

export default legal;

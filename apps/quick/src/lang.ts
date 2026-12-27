export type Lang = "en" | "de";

/** Every text of the window, `{name}` is filled in by `t`. Texts the backend makes (errors, results)
 *  arrive in the same language (src-tauri/src/lang.rs). */
export const TEXTS = {
  "help": { en: "Help", de: "Hilfe" },
  "minimize": { en: "Minimize", de: "Minimieren" },
  "close": { en: "Close", de: "Schließen" },
  "back": { en: "Back", de: "Zurück" },
  "loading": { en: "Loading…", de: "Wird geladen …" },
  "checking": { en: "Checking…", de: "Wird geprüft …" },

  "chat.new": { en: "New message from your technician", de: "Neue Nachricht von Ihrem Techniker" },
  "refused.update": { en: "A connection was refused: update TetherQS first.", de: "Eine Verbindung wurde abgelehnt: Bitte aktualisieren Sie zuerst TetherQS." },
  "refused.off": { en: "Incoming sessions are turned off by your administrator.", de: "Ihr Administrator hat eingehende Verbindungen ausgeschaltet." },
  // How a technician's install or removal of the health monitoring agent ended.
  "agent.installed": { en: "The technician installed the health monitoring program on this computer.", de: "Der Techniker hat das Programm zur Überwachung dieses Computers installiert." },
  "agent.install.failed": { en: "The health monitoring program could not be installed.", de: "Das Programm zur Überwachung dieses Computers konnte nicht installiert werden." },
  "agent.install.asked": { en: "The technician asked to install the health monitoring program.", de: "Der Techniker wollte das Programm zur Überwachung dieses Computers installieren." },
  "agent.removed": { en: "The technician removed the health monitoring program from this computer.", de: "Der Techniker hat das Programm zur Überwachung dieses Computers entfernt." },
  "agent.remove.failed": { en: "The health monitoring program could not be removed.", de: "Das Programm zur Überwachung dieses Computers konnte nicht entfernt werden." },
  "agent.remove.asked": { en: "The technician asked to remove the health monitoring program.", de: "Der Techniker wollte das Programm zur Überwachung dieses Computers entfernen." },
  "question.closed": { en: "That question is no longer open.", de: "Diese Frage ist nicht mehr offen." },

  "id": { en: "ID", de: "ID" },
  "id.yours": { en: "Your ID", de: "Ihre ID" },
  "password": { en: "Password", de: "Passwort" },
  "password.once": { en: "One-time password", de: "Einmalpasswort" },
  "password.show": { en: "Show password", de: "Passwort anzeigen" },
  "password.hide": { en: "Hide password", de: "Passwort verbergen" },
  "password.hidden": { en: "hidden", de: "verborgen" },
  "password.new": { en: "New password", de: "Neues Passwort" },
  "copy": { en: "Copy {what}", de: "{what} kopieren" },
  "copy.failed": { en: "Could not copy. Please try again.", de: "Kopieren hat nicht geklappt. Bitte versuchen Sie es noch einmal." },
  "copied": { en: "{what} copied", de: "{what} kopiert" },
  "offline": {
    en: "No connection to the support server, so your technician cannot connect yet. Please check your internet connection.",
    de: "Keine Verbindung zum Support-Server. Ihr Techniker kann sich deshalb noch nicht verbinden. Bitte prüfen Sie Ihre Internetverbindung.",
  },
  "offline.proxy": {
    en: "The proxy of this network asks for a sign-in that TetherQS cannot give, so your technician cannot connect. Please ask your IT to let the support server through without a sign-in.",
    de: "Der Proxy dieses Netzwerks verlangt eine Anmeldung, die TetherQS nicht leisten kann. Ihr Techniker kann sich deshalb nicht verbinden. Bitte lassen Sie Ihre IT den Support-Server ohne Anmeldung freigeben.",
  },
  "offline.pac": {
    en: "This Mac uses an automatic proxy configuration (PAC) that TetherQS could not read. Please ask your IT to check it, or enter the HTTPS proxy in System Settings › Network.",
    de: "Dieser Mac verwendet eine automatische Proxy-Konfiguration (PAC), die TetherQS nicht lesen konnte. Bitte lassen Sie Ihre IT sie prüfen, oder tragen Sie den HTTPS-Proxy in den Systemeinstellungen unter „Netzwerk“ ein.",
  },
  "diag.proxy.wpad": {
    en: "This Mac looks for a proxy by itself (Auto Proxy Discovery). TetherQS does not use that; if this network needs a proxy, enter it in System Settings › Network.",
    de: "Dieser Mac sucht selbst nach einem Proxy (automatische Proxy-Entdeckung). TetherQS nutzt das nicht. Braucht dieses Netzwerk einen Proxy, tragen Sie ihn in den Systemeinstellungen unter „Netzwerk“ ein.",
  },
  "id.moved": {
    en: "This device has a new ID, because the server knows the old one as another device.",
    de: "Dieses Gerät hat eine neue ID, weil der Server die alte als anderes Gerät kennt.",
  },
  "offline.host": {
    en: "TetherQS is not working properly, so your technician cannot connect yet. Please close TetherQS and open it again.",
    de: "TetherQS arbeitet gerade nicht richtig. Ihr Techniker kann sich deshalb noch nicht verbinden. Bitte schließen Sie TetherQS und öffnen Sie es noch einmal.",
  },
  "click.only": { en: "When your technician connects, you will be asked to accept here.", de: "Wenn Ihr Techniker sich verbindet, werden Sie hier um Erlaubnis gefragt." },

  // The invitation page (server/api/src/invite.html) names this link.
  "invite.link": { en: "I have an invitation code", de: "Ich habe einen Einladungscode" },
  "invite.code": { en: "Invitation code", de: "Einladungscode" },
  "invite.use": { en: "OK", de: "OK" },

  // One per permission of commands.rs PERMS (its test checks that).
  "perm.keyboard": { en: "Control mouse and keyboard", de: "Maus und Tastatur steuern" },
  "perm.clipboard": { en: "Use the clipboard", de: "Zwischenablage benutzen" },
  "perm.file": { en: "Transfer files", de: "Dateien übertragen" },
  // A Mac sends its microphone, not what its speakers play.
  "perm.audio": navigator.userAgent.includes("Mac") ? { en: "Microphone", de: "Mikrofon" } : { en: "Hear this computer's sound", de: "Ton dieses Computers hören" },
  "perm.restart": { en: "Restart this computer", de: "Diesen Computer neu starten" },
  // Windows does it once; the technician needs the new password or the user's OK again.
  "after.restart": { en: "Open TetherQS again after the restart", de: "TetherQS nach dem Neustart wieder öffnen" },
  "perm.recording": { en: "Record the session", de: "Sitzung aufzeichnen" },

  "name.unknown": { en: "Unknown", de: "Unbekannt" },
  "name.someone": { en: "Someone", de: "Jemand" },
  "name.technician": { en: "Your technician", de: "Ihr Techniker" },
  // After the name, in bold.
  "ask": {
    en: "(ID {id}) wants to {what}. The name is chosen by the other side and is not verified. Only accept if you expect this.",
    de: "(ID {id}) möchte {what}. Den Namen hat die andere Seite selbst gewählt, er ist nicht geprüft. Erlauben Sie den Zugriff nur, wenn Sie ihn erwarten.",
  },
  "ask.verified": {
    en: "(ID {id}) wants to {what}. Only accept if you expect this.",
    de: "(ID {id}) möchte {what}. Erlauben Sie den Zugriff nur, wenn Sie ihn erwarten.",
  },
  "verified": { en: "Verified: {name}, {org}", de: "Geprüft: {name}, {org}" },
  "verified.area": { en: "This computer is not in this person's area.", de: "Dieser Computer gehört nicht zum Bereich dieser Person." },
  "ask.screen": { en: "see and control this screen", de: "diesen Bildschirm sehen und steuern" },
  "ask.files": { en: "transfer files with this computer", de: "Dateien mit diesem Computer austauschen" },
  "ask.camera": { en: "see this computer's camera", de: "das Bild der Kamera dieses Computers sehen" },
  "ask.terminal": { en: "open a command line on this computer", de: "eine Befehlszeile auf diesem Computer öffnen" },
  "ask.network": { en: "reach the network through this computer ({target})", de: "über diesen Computer auf das Netzwerk zugreifen ({target})" },
  "ask.click": { en: "Accept lets them in right away.", de: "„Zugriff erlauben“ verbindet sofort." },
  "ask.both": {
    en: "Accept lets them in right away, no password needed. Typing your one-time password lets them in too.",
    de: "„Zugriff erlauben“ verbindet sofort, ohne Passwort. Auch wer Ihr Einmalpasswort eingibt, wird verbunden.",
  },
  "ask.perms": { en: "Below: what they may do.", de: "Unten steht, was dann erlaubt ist." },
  "accept": { en: "Accept", de: "Zugriff erlauben" },
  "decline": { en: "Decline", de: "Ablehnen" },
  "accepted": { en: "Accepted: {name} is now connected", de: "Zugriff erlaubt: {name} ist jetzt verbunden" },

  "session.connected": { en: "connected", de: "verbunden" },
  "session.control": { en: "Control", de: "Steuerung" },
  "session.files": { en: "Transferring files", de: "Dateiübertragung" },
  "session.recording": { en: "Recording allowed", de: "Aufzeichnung erlaubt" },
  "disconnect": { en: "Disconnect", de: "Verbindung trennen" },
  "tab.perm": { en: "Permissions", de: "Berechtigungen" },
  "tab.chat": { en: "Chat", de: "Chat" },
  "chat.unread": { en: "{n} unread", de: "{n} ungelesen" },
  "chat.empty": { en: "Messages from your technician appear here.", de: "Hier erscheinen Nachrichten von Ihrem Techniker." },
  "chat.label": { en: "Message to your technician", de: "Nachricht an Ihren Techniker" },
  "chat.reply": { en: "Reply", de: "Antworten" },
  "send": { en: "Send", de: "Senden" },
  "sending": { en: "Sending…", de: "Wird gesendet …" },

  // macOS: the names of the settings and of the button are the ones a German Mac shows.
  "mac.control": { en: "Your technician cannot control this Mac yet", de: "Ihr Techniker kann diesen Mac noch nicht steuern" },
  "mac.screen": { en: "Your technician cannot see this screen yet", de: "Ihr Techniker kann diesen Bildschirm noch nicht sehen" },
  "mac.how": {
    en: "Click Fix, switch TetherQS on in System Settings, then choose Quit & Reopen. A switch that is already on can belong to an older version; Fix clears it.",
    de: "Klicken Sie auf die Schaltfläche unten, schalten Sie TetherQS in den Systemeinstellungen ein und wählen Sie dann „Beenden & erneut öffnen“. Ist der Schalter schon an, gehört er vielleicht zu einer älteren Version; die Schaltfläche setzt ihn dann zurück.",
  },
  "mac.fix.screen": { en: "Fix Screen Recording", de: "Bildschirmaufnahme freigeben" },
  "mac.fix.accessibility": { en: "Fix Accessibility", de: "Bedienungshilfen freigeben" },

  "update.required": { en: "An update is required before your technician can connect.", de: "Ihr Techniker kann sich erst nach einem Update verbinden." },
  "update.available": { en: "Version {version} is available.", de: "Version {version} ist verfügbar." },
  "update.restart": { en: "Restarting in {n} s.", de: "Neustart in {n} s." },
  "update.waiting": { en: "Will update after this session.", de: "Das Update folgt nach dieser Sitzung." },
  "update.running": { en: "Updating…", de: "Update läuft …" },
  "update.percent": { en: "Updating… {n} %", de: "Update läuft … {n} %" },
  "update.do": { en: "Update", de: "Aktualisieren" },
  "check": { en: "Check for updates", de: "Nach Updates suchen" },
  "check.failed": { en: "Check failed: {error}", de: "Prüfung fehlgeschlagen: {error}" },
  "check.never": { en: "Not checked yet", de: "Noch nicht geprüft" },
  "check.stale": { en: "Update information is out of date.", de: "Die Update-Informationen sind veraltet." },

  "status.active": { en: "Session active", de: "Sitzung aktiv" },
  "status.ready": { en: "Ready", de: "Bereit" },
  "status.connecting": { en: "Connecting", de: "Verbinden …" },
  "status.offline": { en: "Offline", de: "Offline" },

  "admin": { en: "Admin access", de: "Adminzugriff" },
  "admin.on": { en: "Admin access on", de: "Adminzugriff an" },
  "admin.allow": { en: "Allow admin access", de: "Adminzugriff erlauben" },
  "admin.hint": {
    en: "Lets your technician handle admin prompts (UAC). Windows asks you once.",
    de: "Ihr Techniker kann dann Administrator-Abfragen (UAC) bestätigen. Windows fragt Sie einmal.",
  },
  "admin.help": {
    en: "Admin prompts (UAC) are only visible to your technician after you allow admin access.",
    de: "Administrator-Abfragen (UAC) sieht Ihr Techniker erst, wenn Sie den Adminzugriff erlaubt haben.",
  },

  "diag": { en: "Diagnostics", de: "Diagnose" },
  "diag.app": { en: "Custom app", de: "Angepasste App" },
  "diag.version": { en: "Version", de: "Version" },
  "diag.updates": { en: "Updates", de: "Updates" },
  "diag.fingerprint": { en: "Fingerprint", de: "Fingerabdruck" },
  "diag.fingerprint.how": { en: "Your technician sees the same characters during a session, or asks you for the first line.", de: "Ihr Techniker sieht während einer Sitzung dieselben Zeichen, oder fragt Sie nach der ersten Zeile." },
  "diag.connection": { en: "Connection", de: "Verbindung" },
  "diag.connecting": { en: "Connecting to the server…", de: "Verbindung zum Server wird aufgebaut …" },
  "diag.server": { en: "Server", de: "Server" },
  "diag.server.n": { en: "Server {n}", de: "Server {n}" },
  "diag.reachable": { en: "Reachable ({ms} ms)", de: "Erreichbar ({ms} ms)" },
  "diag.unreachable": { en: "Not reachable: {error}", de: "Nicht erreichbar: {error}" },
  "diag.retry": { en: "Retry", de: "Erneut prüfen" },
  "diag.proxy": { en: "Proxy", de: "Proxy" },
  "diag.on": { en: "On", de: "An" },
  "diag.off": { en: "Off", de: "Aus" },
  "diag.policy": { en: "Policy", de: "Richtlinie" },
  "diag.defaults": { en: "Defaults", de: "Standard" },
  "license": { en: "Free software under the GNU Affero General Public License v3.", de: "Freie Software unter der GNU Affero General Public License v3." },
  "source": { en: "Source code:", de: "Quellcode:" },
  "licenses": { en: "Third-party licences", de: "Lizenzen der enthaltenen Software" },

  "support": { en: "Send to support", de: "An den Support senden" },
  "support.how": {
    en: "Enter the code your support contact gave you. Sends logs and settings, never passwords.",
    de: "Geben Sie den Code ein, den Sie vom Support erhalten haben. Gesendet werden Protokolle und Einstellungen, niemals Passwörter.",
  },
  "support.sent": { en: "Sent. Tell your support contact.", de: "Gesendet. Bitte sagen Sie dem Support Bescheid." },
  "support.code": { en: "Support ticket code", de: "Ticket-Code vom Support" },
  "support.placeholder": { en: "Ticket code", de: "Ticket-Code" },

  "record": { en: "Recording", de: "Aufzeichnung" },
  "record.allow": { en: "Allow", de: "Erlauben" },
  "record.deny": { en: "Don't allow", de: "Nicht erlauben" },
} as const satisfies Record<string, Record<Lang, string>>;

type Names<S extends string> = S extends `${string}{${infer N}}${infer Rest}` ? N | Names<Rest> : never;
type Vars<K extends keyof typeof TEXTS> = Names<(typeof TEXTS)[K]["en"]>;

let lang: Lang = "en";

/** The language the backend found (the system's). */
export function setLang(l: Lang) {
  lang = l;
  document.documentElement.lang = l;
}

/** The text for `key`; its placeholders are required by type. */
export function t<K extends keyof typeof TEXTS>(key: K, ...[vars]: [Vars<K>] extends [never] ? [] : [Record<Vars<K>, string | number>]): string {
  return TEXTS[key][lang].replace(/\{(\w+)\}/g, (_, n) => String((vars as Record<string, string | number>)[n]));
}

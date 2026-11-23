import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// ---------------------------------------------------------------- Typen (spiegeln medien.rs)

interface VideoInfo {
  codec: string;
  profil: string;
  breite: number;
  hoehe: number;
  anzeigeBreite: number;
  anzeigeHoehe: number;
  drehung: number;
  fps: number;
  fpsNominal: number;
  vfr: boolean;
  pixFmt: string;
  bitTiefe: number;
  hdr: string | null;
  bitrate: number | null;
}
interface AudioInfo {
  codec: string;
  kanaele: number;
  abtastrate: number;
}
interface MedienInfo {
  id: number;
  url: string;
  name: string;
  pfad: string;
  groesse: number;
  dauer: number;
  art: "video" | "audio" | "bild";
  container: string;
  video: VideoInfo | null;
  audio: AudioInfo | null;
}
interface ImportErgebnis {
  medien: MedienInfo[];
  fehler: string[];
}
interface AppInfo {
  version: string;
  ffmpeg: boolean;
  webviewFest: boolean;
  programmOrdner: string;
}

// ---------------------------------------------------------------- Zustand

const medien = new Map<number, MedienInfo>();
let aktiv: MedienInfo | null = null;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const video = $<HTMLVideoElement>("video");
const scrub = $<HTMLInputElement>("scrub");
const btnPlay = $<HTMLButtonElement>("btn-play");
const statistik = $<HTMLPreElement>("statistik");

// ---------------------------------------------------------------- Hilfen

function fps(): number {
  return aktiv?.video?.fps || 30;
}

function zeitcode(t: number, bildrate = fps()): string {
  if (!isFinite(t) || t < 0) t = 0;
  const ganz = Math.floor(t);
  const h = Math.floor(ganz / 3600);
  const m = Math.floor((ganz % 3600) / 60);
  const s = ganz % 60;
  const f = Math.floor((t - ganz) * bildrate + 1e-6);
  const z = (n: number) => String(n).padStart(2, "0");
  return `${z(h)}:${z(m)}:${z(s)}:${z(f)}`;
}

function dauerKurz(t: number): string {
  const ganz = Math.round(t);
  const m = Math.floor(ganz / 60);
  const s = ganz % 60;
  return m >= 60 ? `${Math.floor(m / 60)}:${String(m % 60).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}

function groesse(b: number): string {
  if (b >= 1024 ** 3) return (b / 1024 ** 3).toFixed(2) + " GB";
  if (b >= 1024 ** 2) return (b / 1024 ** 2).toFixed(1) + " MB";
  return (b / 1024).toFixed(0) + " KB";
}

function containerName(m: MedienInfo): string {
  // ffprobe meldet Familien ("mov,mp4,m4a,..."); die Endung sagt, was es wirklich ist.
  const endung = m.name.split(".").pop()?.toUpperCase() ?? "";
  return m.container.includes(",") ? endung || m.container : m.container.toUpperCase();
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, klasse?: string, text?: string) {
  const e = document.createElement(tag);
  if (klasse) e.className = klasse;
  if (text !== undefined) e.textContent = text;
  return e;
}

function melden(text: string, art: "info" | "warn" | "fehler" = "info", ms = 6000) {
  const m = el("div", `meldung ${art}`, text);
  $("meldungen").append(m);
  setTimeout(() => m.remove(), ms);
}

// Kann WebView2 diesen Codec abspielen? (HEVC braucht die Windows-HEVC-Erweiterung)
const codecTest: Record<string, string> = {
  h264: 'video/mp4; codecs="avc1.640028"',
  hevc: 'video/mp4; codecs="hvc1.1.6.L120.90"',
  av1: 'video/mp4; codecs="av01.0.08M.08"',
  vp9: 'video/webm; codecs="vp9"',
};
function abspielbar(v: VideoInfo): boolean {
  const t = codecTest[v.codec];
  return t ? video.canPlayType(t) !== "" : true;
}

// ---------------------------------------------------------------- Vorschaubilder (nur RAM)

// Vorschaubilder werden in ein <canvas> gezeichnet und nie gespeichert.
// Eine Warteschlange haelt nur einen Dekoder gleichzeitig offen.
const vorschauSchlange: Array<() => Promise<void>> = [];
let vorschauLaeuft = false;

function vorschauAnfordern(m: MedienInfo, ziel: HTMLElement) {
  vorschauSchlange.push(() => vorschauErzeugen(m, ziel));
  if (!vorschauLaeuft) vorschauAbarbeiten();
}

async function vorschauAbarbeiten() {
  vorschauLaeuft = true;
  while (vorschauSchlange.length) await vorschauSchlange.shift()!();
  vorschauLaeuft = false;
}

function vorschauErzeugen(m: MedienInfo, ziel: HTMLElement): Promise<void> {
  return new Promise((fertig) => {
    const v = document.createElement("video");
    v.muted = true;
    v.preload = "auto";
    v.crossOrigin = "anonymous";
    const aufraeumen = () => {
      clearTimeout(zeitlimit);
      v.removeAttribute("src");
      v.load();
      fertig();
    };
    const zeitlimit = setTimeout(aufraeumen, 8000);
    v.addEventListener("loadedmetadata", () => {
      v.currentTime = Math.min(1, (v.duration || 0) / 2);
    }, { once: true });
    v.addEventListener("seeked", () => {
      const c = document.createElement("canvas");
      const h = 90;
      c.height = h;
      c.width = Math.max(1, Math.round((v.videoWidth / v.videoHeight) * h)) || 160;
      c.getContext("2d")!.drawImage(v, 0, 0, c.width, c.height);
      ziel.querySelector(".symbol")?.remove();
      ziel.prepend(c);
      aufraeumen();
    }, { once: true });
    v.addEventListener("error", aufraeumen, { once: true });
    v.src = m.url;
  });
}

// ---------------------------------------------------------------- Medienliste

function medienHinzufuegen(liste: MedienInfo[]) {
  const container = $("medien-liste");
  $("medien-leer").hidden = true;
  for (const m of liste) {
    if (medien.has(m.id)) continue;
    medien.set(m.id, m);

    const karte = el("div", "karte");
    karte.dataset.id = String(m.id);
    karte.title = m.pfad;

    const vorschau = el("div", "vorschau");
    const symbol = el("span", "symbol", m.art === "audio" ? "♪" : m.art === "bild" ? "🖼" : "🎞");
    vorschau.append(symbol);
    if (m.art !== "bild") vorschau.append(el("span", "dauer", dauerKurz(m.dauer)));
    karte.append(vorschau, el("div", "name", m.name));

    const marken = el("div", "marken");
    if (m.video) {
      const v = m.video;
      marken.append(el("span", "marke-klein", `${v.anzeigeHoehe >= 2160 || v.anzeigeBreite >= 3840 ? "4K" : `${Math.min(v.anzeigeBreite, v.anzeigeHoehe)}p`}`));
      marken.append(el("span", "marke-klein", v.codec.toUpperCase()));
      if (v.anzeigeHoehe > v.anzeigeBreite) marken.append(el("span", "marke-klein", "hochkant"));
      if (v.vfr) marken.append(el("span", "marke-klein warn", "VFR"));
      if (v.hdr) marken.append(el("span", "marke-klein warn", "HDR"));
      if (!abspielbar(v)) marken.append(el("span", "marke-klein warn", "Codec fehlt"));
    }
    karte.append(marken);

    karte.addEventListener("click", () => auswaehlen(m.id));
    container.append(karte);

    if (m.art === "video") vorschauAnfordern(m, vorschau);
    if (m.art === "bild") {
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => { symbol.remove(); vorschau.prepend(img); };
      img.src = m.url;
    }
  }
  $("medien-anzahl").textContent = `(${medien.size})`;
  if (!aktiv && liste.length) auswaehlen(liste[0].id);
}

async function importieren() {
  try {
    ergebnisVerarbeiten(await invoke<ImportErgebnis>("import_files"));
  } catch (e) {
    melden(`Import fehlgeschlagen: ${e}`, "fehler");
  }
}

function ergebnisVerarbeiten(erg: ImportErgebnis) {
  if (erg.medien.length) medienHinzufuegen(erg.medien);
  for (const f of erg.fehler) melden(f, "fehler", 9000);
}

// ---------------------------------------------------------------- Auswahl + Player

function auswaehlen(id: number) {
  const m = medien.get(id);
  if (!m) return;
  aktiv = m;
  document.querySelectorAll(".karte").forEach((k) => k.classList.toggle("aktiv", (k as HTMLElement).dataset.id === String(id)));
  eigenschaftenZeigen(m);

  video.pause();
  if (m.art === "bild") {
    video.removeAttribute("src");
    video.load();
    $("buehne-hinweis").textContent = "Bilder erscheinen in der Timeline (Stufe 2)";
    $("buehne-hinweis").hidden = false;
    steuerungAktiv(false);
    return;
  }
  $("buehne-hinweis").hidden = true;
  video.src = m.url;
  video.load();
  steuerungAktiv(true);
  $("zeit-gesamt").textContent = zeitcode(m.dauer);
}

function steuerungAktiv(an: boolean) {
  scrub.disabled = !an;
  for (const id of ["btn-play", "btn-zurueck", "btn-vor"]) $<HTMLButtonElement>(id).disabled = !an;
}

function eigenschaftenZeigen(m: MedienInfo) {
  const box = $("eigenschaften");
  box.classList.remove("leise");
  box.replaceChildren();

  const abschnitt = (titel: string, zeilen: Array<[string, string]>) => {
    box.append(el("h3", undefined, titel));
    const dl = el("dl");
    for (const [k, w] of zeilen) dl.append(el("dt", undefined, k), el("dd", undefined, w));
    box.append(dl);
  };

  abschnitt("Datei", [
    ["Name", m.name],
    ["Größe", groesse(m.groesse)],
    ["Dauer", m.art === "bild" ? "–" : zeitcode(m.dauer)],
    ["Container", containerName(m)],
    ["Pfad", m.pfad],
  ]);

  const hinweise: string[] = [];
  if (m.video) {
    const v = m.video;
    abschnitt("Bild", [
      ["Auflösung", `${v.anzeigeBreite} × ${v.anzeigeHoehe}${v.drehung ? ` (gespeichert ${v.breite} × ${v.hoehe})` : ""}`],
      ["Codec", `${v.codec}${v.profil ? ` · ${v.profil}` : ""}`],
      ["Bildrate", v.vfr ? `${v.fps.toFixed(3)} (variabel, Nenn ${v.fpsNominal.toFixed(2)})` : `${v.fps.toFixed(3)} fps`],
      ["Drehung", v.drehung ? `${v.drehung}°` : "keine"],
      ["Farbe", `${v.pixFmt} · ${v.bitTiefe} Bit${v.hdr ? ` · ${v.hdr}` : ""}`],
      ["Bitrate", v.bitrate ? `${(v.bitrate / 1e6).toFixed(1)} Mbit/s` : "–"],
    ]);
    if (v.vfr) hinweise.push("Variable Bildrate (typisch Android). Beim Export wird auf eine feste Bildrate umgerechnet, damit der Ton synchron bleibt.");
    if (v.hdr) hinweise.push(`HDR-Video (${v.hdr}). Beim Export wählbar: HDR behalten oder nach SDR umrechnen.`);
    if (!abspielbar(v)) hinweise.push(v.codec === "hevc"
      ? "Für die Vorschau fehlt die HEVC-Unterstützung in Windows. Abhilfe: „HEVC-Videoerweiterungen“ aus dem Microsoft Store installieren. Der Export ist davon nicht betroffen."
      : `Codec ${v.codec} kann die Vorschau nicht abspielen.`);
  }
  if (m.audio) {
    abschnitt("Ton", [
      ["Codec", m.audio.codec],
      ["Kanäle", String(m.audio.kanaele)],
      ["Abtastrate", `${m.audio.abtastrate} Hz`],
    ]);
  }
  for (const h of hinweise) box.append(el("div", "hinweis", h));
}

function playPause() {
  if (!video.src) return;
  if (video.paused) void video.play().catch((e) => melden(`Wiedergabe: ${e}`, "fehler"));
  else video.pause();
}

function springen(sekunden: number) {
  if (!video.src) return;
  video.pause();
  const ziel = Math.max(0, Math.min((video.duration || 0), video.currentTime + sekunden));
  video.currentTime = ziel;
}

function bildSchritt(n: number) {
  springen(n / fps());
}

// Scrubben: waehrend des Ziehens nicht vom timeupdate ueberschreiben lassen.
let ziehen = false;
scrub.addEventListener("pointerdown", () => (ziehen = true));
scrub.addEventListener("pointerup", () => (ziehen = false));
scrub.addEventListener("input", () => {
  if (!video.duration) return;
  const t = (Number(scrub.value) / 1000) * video.duration;
  // fastSeek springt zum naechsten Schluesselbild – schnell beim Ziehen
  if (ziehen && "fastSeek" in video) (video as any).fastSeek(t);
  else video.currentTime = t;
  $("zeit-jetzt").textContent = zeitcode(t);
});
scrub.addEventListener("change", () => {
  if (!video.duration) return;
  video.currentTime = (Number(scrub.value) / 1000) * video.duration;
});

function anzeigeAktualisieren() {
  if (!ziehen && video.duration) scrub.value = String(Math.round((video.currentTime / video.duration) * 1000));
  $("zeit-jetzt").textContent = zeitcode(video.currentTime);
}

// Genaue Zeitanzeige pro dargestelltem Bild
function proBild() {
  anzeigeAktualisieren();
  video.requestVideoFrameCallback(proBild);
}
video.requestVideoFrameCallback(proBild);
video.addEventListener("timeupdate", anzeigeAktualisieren);
video.addEventListener("seeked", anzeigeAktualisieren);
video.addEventListener("play", () => (btnPlay.textContent = "⏸"));
video.addEventListener("pause", () => (btnPlay.textContent = "▶"));
video.addEventListener("ended", () => (btnPlay.textContent = "▶"));
video.addEventListener("error", () => {
  if (!video.getAttribute("src")) return;
  const err = video.error;
  const v = aktiv?.video;
  if (v && !abspielbar(v) && v.codec === "hevc") melden("HEVC-Vorschau nicht verfügbar – „HEVC-Videoerweiterungen“ aus dem Microsoft Store installieren.", "warn", 12000);
  else melden(`Vorschau nicht möglich (${err?.message || err?.code})`, "fehler");
});

// ---------------------------------------------------------------- Statistik (Abnahme: "spielt fluessig")

let statTimer = 0;
function statistikUmschalten() {
  statistik.hidden = !statistik.hidden;
  clearInterval(statTimer);
  if (!statistik.hidden) {
    const zeigen = () => {
      const q = video.getVideoPlaybackQuality();
      const gepuffert = video.buffered.length ? video.buffered.end(video.buffered.length - 1) - video.currentTime : 0;
      statistik.textContent =
        `Bild      ${video.videoWidth} × ${video.videoHeight}\n` +
        `Bilder    ${q.totalVideoFrames}\n` +
        `verworfen ${q.droppedVideoFrames}${q.totalVideoFrames ? ` (${((q.droppedVideoFrames / q.totalVideoFrames) * 100).toFixed(2)} %)` : ""}\n` +
        `Puffer    ${gepuffert.toFixed(1)} s voraus\n` +
        `Status    ${["leer", "Metadaten", "aktuell", "voraus", "genug"][video.readyState]}`;
    };
    zeigen();
    statTimer = window.setInterval(zeigen, 500);
  }
}

// ---------------------------------------------------------------- Bedienung

$("btn-import").addEventListener("click", importieren);
btnPlay.addEventListener("click", playPause);
$("btn-zurueck").addEventListener("click", () => bildSchritt(-1));
$("btn-vor").addEventListener("click", () => bildSchritt(1));
$("btn-stat").addEventListener("click", statistikUmschalten);
const lautstaerke = $<HTMLInputElement>("lautstaerke");
lautstaerke.addEventListener("input", () => {
  video.volume = Number(lautstaerke.value);
  video.muted = false;
  $("btn-ton").textContent = video.volume === 0 ? "🔇" : "🔊";
});
$("btn-ton").addEventListener("click", () => {
  video.muted = !video.muted;
  $("btn-ton").textContent = video.muted ? "🔇" : "🔊";
});

document.addEventListener("keydown", (e) => {
  if ((e.target as HTMLElement).tagName === "INPUT" && (e.target as HTMLInputElement).type !== "range") return;
  if (e.ctrlKey && e.key.toLowerCase() === "i") { e.preventDefault(); importieren(); return; }
  switch (e.key) {
    case " ": e.preventDefault(); playPause(); break;
    case "ArrowLeft": e.preventDefault(); e.shiftKey ? springen(-1) : bildSchritt(-1); break;
    case "ArrowRight": e.preventDefault(); e.shiftKey ? springen(1) : bildSchritt(1); break;
    case "j": case "J": springen(-5); break;
    case "k": case "K": video.pause(); break;
    case "l": case "L": if (video.paused) playPause(); break;
    case "Home": e.preventDefault(); springen(-Infinity); break;
    case "End": e.preventDefault(); springen(Infinity); break;
    case "m": case "M": $("btn-ton").click(); break;
    case "i": case "I": if (!e.ctrlKey) statistikUmschalten(); break;
  }
});

// Kein Browser-Kontextmenue, keine Navigation per Drag & Drop.
document.addEventListener("contextmenu", (e) => e.preventDefault());

steuerungAktiv(false);

// ---------------------------------------------------------------- Start

listen<ImportErgebnis>("medien-importiert", (e) => ergebnisVerarbeiten(e.payload));

// Automatischer Test (nur Debug-Build liefert hier etwas): importieren, abspielen, Statistik an.
invoke<ImportErgebnis>("test_import").then((erg) => {
  if (!erg.medien.length && !erg.fehler.length) return;
  ergebnisVerarbeiten(erg);
  const letztes = erg.medien[erg.medien.length - 1];
  if (letztes) auswaehlen(letztes.id);
  video.muted = true;
  void video.play();
  statistikUmschalten();
});

invoke<AppInfo>("app_info").then((info) => {
  const s = $("status");
  if (info.ffmpeg) {
    s.textContent = `v${info.version} · ${info.webviewFest ? "WebView2 fest" : "WebView2 System"}`;
    s.className = info.webviewFest ? "status ok" : "status warn";
    if (!info.webviewFest) s.title = "System-WebView2: kann von der Firewall-Regel nicht gezielt gesperrt werden";
  } else {
    s.textContent = "ffmpeg/ffprobe fehlt im Programmordner";
    s.className = "status warn";
  }
});

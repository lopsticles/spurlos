import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AppInfo, ImportErgebnis, MedienInfo, VideoInfo } from "./typen";
import { Projekt } from "./projekt";
import { Wiedergabe } from "./wiedergabe";
import { Zeitleiste } from "./zeitleiste";
import { ExportDialog } from "./exportdialog";
import * as film from "./filmstreifen";

// ---------------------------------------------------------------- Grundgeruest

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const medien = new Map<number, MedienInfo>();
const projekt = new Projekt(medien);
const wiedergabe = new Wiedergabe(
  projekt,
  [$<HTMLVideoElement>("video-a"), $<HTMLVideoElement>("video-b")],
  $<HTMLImageElement>("standbild"),
  $("leinwand"),
  $("buehne"),
);
const zeitleiste = new Zeitleiste(projekt, $("zl-scroll"));
const exportDialog = new ExportDialog(projekt, melden);

const scrub = $<HTMLInputElement>("scrub");
const btnPlay = $<HTMLButtonElement>("btn-play");
const statistik = $<HTMLPreElement>("statistik");

// ---------------------------------------------------------------- Hilfen

function zeitcode(t: number, bildrate = wiedergabe.fps()): string {
  if (!isFinite(t) || t < 0) t = 0;
  const ganz = Math.floor(t + 1e-6);
  const h = Math.floor(ganz / 3600);
  const m = Math.floor((ganz % 3600) / 60);
  const s = ganz % 60;
  const f = Math.min(Math.ceil(bildrate) - 1, Math.floor((t - ganz) * bildrate + 1e-6));
  const z = (n: number) => String(Math.max(0, n)).padStart(2, "0");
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

function el<K extends keyof HTMLElementTagNameMap>(tag: K, klasse?: string, text?: string) {
  const e = document.createElement(tag);
  if (klasse) e.className = klasse;
  if (text !== undefined) e.textContent = text;
  return e;
}

function melden(text: string, art: "info" | "warn" | "fehler" = "info", ms = 7000) {
  const m = el("div", `meldung ${art}`, text);
  $("meldungen").append(m);
  setTimeout(() => m.remove(), ms);
}

function containerName(m: MedienInfo): string {
  const endung = m.name.split(".").pop()?.toUpperCase() ?? "";
  return m.container.includes(",") ? endung || m.container : m.container.toUpperCase();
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
  return t ? $<HTMLVideoElement>("video-a").canPlayType(t) !== "" : true;
}

// ---------------------------------------------------------------- Medienbereich

const karten = new Map<number, HTMLElement>();

function medienHinzufuegen(liste: MedienInfo[]) {
  const container = $("medien-liste");
  $("medien-leer").hidden = true;
  for (const m of liste) {
    if (medien.has(m.id)) continue;
    medien.set(m.id, m);

    const karte = el("div", "karte");
    karte.dataset.id = String(m.id);
    karte.title = `${m.pfad}\n\nKlick: Vorschau · Doppelklick oder ＋: an die Timeline · Ziehen: an eine Stelle der Timeline`;

    const vorschau = el("div", "vorschau");
    vorschau.append(el("span", "symbol", m.art === "audio" ? "♪" : m.art === "bild" ? "🖼" : "🎞"));
    if (m.art !== "bild") vorschau.append(el("span", "dauer", dauerKurz(m.dauer)));
    if (m.art !== "audio") {
      const plus = el("button", "plus", "＋");
      plus.title = "An die Timeline anhängen";
      plus.addEventListener("pointerdown", (e) => e.stopPropagation());
      plus.addEventListener("click", (e) => {
        e.stopPropagation();
        anTimeline(m.id);
      });
      vorschau.append(plus);
    }
    karte.append(vorschau, el("div", "name", m.name));

    const marken = el("div", "marken");
    if (m.video && m.art === "video") {
      const v = m.video;
      marken.append(el("span", "marke-klein", v.anzeigeHoehe >= 2160 || v.anzeigeBreite >= 3840 ? "4K" : `${Math.min(v.anzeigeBreite, v.anzeigeHoehe)}p`));
      marken.append(el("span", "marke-klein", v.codec.toUpperCase()));
      if (v.anzeigeHoehe > v.anzeigeBreite) marken.append(el("span", "marke-klein", "hochkant"));
      if (v.vfr) marken.append(el("span", "marke-klein warn", "VFR"));
      if (v.hdr) marken.append(el("span", "marke-klein warn", "HDR"));
      if (!abspielbar(v)) marken.append(el("span", "marke-klein warn", "Codec fehlt"));
    }
    if (m.art === "audio") marken.append(el("span", "marke-klein", "Ton · ab Stufe 3"));
    karte.append(marken);

    karte.addEventListener("pointerdown", (e) => karteZiehenStart(e, m));
    karte.addEventListener("dblclick", () => anTimeline(m.id));
    container.append(karte);
    karten.set(m.id, karte);
    film.anfordern(m);
  }
  $("medien-anzahl").textContent = `(${medien.size})`;
  kartenBilderZeichnen();
  if (wiedergabe.modus === "leer" && liste.length) quelleZeigen(liste[0]);
}

/** Kartenbild = mittleres Bild aus dem Filmstreifen-Cache (nur RAM). */
function kartenBilderZeichnen() {
  for (const [id, karte] of karten) {
    if (karte.dataset.bild) continue;
    const m = medien.get(id)!;
    const b = film.bildFuer(id, m.dauer / 2);
    if (!b) continue;
    const c = el("canvas");
    c.width = b.width;
    c.height = b.height;
    c.getContext("2d")!.drawImage(b, 0, 0);
    const vorschau = karte.querySelector(".vorschau")!;
    vorschau.querySelector(".symbol")?.remove();
    vorschau.prepend(c);
    karte.dataset.bild = "1";
  }
}
film.beiNeuemBild(kartenBilderZeichnen);

function anTimeline(medienId: number, index?: number) {
  const c = projekt.einfuegen(medienId, index);
  if (!c) return;
  zeitleiste.auswahl = c.id;
  const start = projekt.start(projekt.index(c.id));
  zeitleiste.render();
  timelineZeigen(start);
  zeitleiste.kopfFolgen();
  auswahlZeigen();
}

// Ziehen einer Karte auf die Timeline (Zeiger-Ereignisse; HTML5-Drag&Drop
// ist in WebView2 neben dem Datei-Drop von Tauri nicht verfuegbar).
let kartenZug: { m: MedienInfo; x0: number; y0: number; aktiv: boolean } | null = null;

function karteZiehenStart(e: PointerEvent, m: MedienInfo) {
  if (e.button !== 0) return;
  kartenZug = { m, x0: e.clientX, y0: e.clientY, aktiv: false };
}

window.addEventListener("pointermove", (e) => {
  const z = kartenZug;
  if (!z) return;
  if (!z.aktiv && Math.hypot(e.clientX - z.x0, e.clientY - z.y0) < 6) return;
  if (!z.aktiv) {
    if (z.m.art === "audio") {
      kartenZug = null;
      return;
    }
    z.aktiv = true;
    $("ziehbild").textContent = z.m.name;
    $("ziehbild").hidden = false;
  }
  const zb = $("ziehbild");
  zb.style.left = `${e.clientX}px`;
  zb.style.top = `${e.clientY}px`;
  zeitleiste.einfuegeMarke(zeitleiste.ueber(e.clientX, e.clientY) ? e.clientX : null);
});

window.addEventListener("pointerup", (e) => {
  const z = kartenZug;
  kartenZug = null;
  if (!z) return;
  $("ziehbild").hidden = true;
  if (!z.aktiv) {
    quelleZeigen(z.m); // einfacher Klick
    return;
  }
  const index = zeitleiste.einfuegeMarke(zeitleiste.ueber(e.clientX, e.clientY) ? e.clientX : null);
  zeitleiste.einfuegeMarke(null);
  if (index >= 0) anTimeline(z.m.id, index);
});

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

// ---------------------------------------------------------------- Player

function quelleZeigen(m: MedienInfo) {
  document.querySelectorAll(".karte").forEach((k) => k.classList.toggle("aktiv", (k as HTMLElement).dataset.id === String(m.id)));
  wiedergabe.quelleZeigen(m);
  medienEigenschaften(m);
  if (m.video && m.art === "video" && !abspielbar(m.video) && m.video.codec === "hevc") {
    melden("HEVC-Vorschau nicht verfügbar – „HEVC-Videoerweiterungen“ aus dem Microsoft Store installieren. Der Export ist nicht betroffen.", "warn", 12000);
  }
}

function timelineZeigen(t: number, schnell = false) {
  document.querySelectorAll(".karte.aktiv").forEach((k) => k.classList.remove("aktiv"));
  wiedergabe.timelineZeigen(t, schnell);
}

let kopfFixiert = false; // beim Trimmen zeigt der Player die Schnittkante

wiedergabe.beiZeit = (t) => {
  const d = wiedergabe.dauer();
  if (!scrubZiehen && d > 0) scrub.value = String(Math.round((t / d) * 1000));
  $("zeit-jetzt").textContent = zeitcode(t);
  if (wiedergabe.modus === "timeline" && !kopfFixiert) {
    zeitleiste.kopfSetzen(t);
    if (wiedergabe.spielt) zeitleiste.kopfFolgen();
  }
};

wiedergabe.beiZustand = () => {
  btnPlay.textContent = wiedergabe.spielt ? "⏸" : "▶";
  const modus = wiedergabe.modus;
  const schild = $("modus");
  schild.textContent = modus === "timeline" ? "Timeline" : modus === "quelle" ? "Quelle" : "–";
  schild.className = `modus-schild ${modus}`;
  $("modus-name").textContent =
    modus === "quelle" ? wiedergabe.quelle?.name ?? "" : modus === "timeline" ? `${projekt.aufloesung().breite} × ${projekt.aufloesung().hoehe} · ${projekt.fps()} fps` : "";
  const aktiv = modus !== "leer" && !(modus === "quelle" && wiedergabe.quelle?.art === "bild");
  scrub.disabled = !aktiv;
  for (const id of ["btn-play", "btn-zurueck", "btn-vor"]) $<HTMLButtonElement>(id).disabled = !aktiv;
  $("zeit-gesamt").textContent = zeitcode(wiedergabe.dauer());
  $("buehne-hinweis").hidden = modus !== "leer" && !(modus === "timeline" && !projekt.clips.length);
  $("buehne-hinweis").textContent = modus === "timeline" ? "Timeline ist leer" : "Kein Clip ausgewählt";
};

let scrubZiehen = false;
scrub.addEventListener("pointerdown", () => (scrubZiehen = true));
scrub.addEventListener("pointerup", () => (scrubZiehen = false));
scrub.addEventListener("input", () => {
  const t = (Number(scrub.value) / 1000) * wiedergabe.dauer();
  wiedergabe.pause();
  wiedergabe.setzeZeit(t, scrubZiehen);
});
scrub.addEventListener("change", () => wiedergabe.setzeZeit((Number(scrub.value) / 1000) * wiedergabe.dauer()));

// ---------------------------------------------------------------- Timeline

projekt.beiAenderung = () => {
  zeitleiste.render();
  if (!zeitleiste.trimmt) {
    if (wiedergabe.modus === "timeline") wiedergabe.neuLaden();
    else if (projekt.clips.length) timelineZeigen(zeitleiste.kopf);
  }
  werkzeugeAktualisieren();
  auswahlZeigen();
};

zeitleiste.beiKopf = (t, schnell) => {
  kopfFixiert = false;
  if (wiedergabe.spielt) wiedergabe.pause();
  timelineZeigen(t, schnell);
};

zeitleiste.beiTrimVorschau = (t) => {
  kopfFixiert = true;
  if (wiedergabe.spielt) wiedergabe.pause();
  timelineZeigen(t, true);
};

zeitleiste.beiAuswahl = () => auswahlZeigen();
zeitleiste.beiZoom = () => ($<HTMLInputElement>("zl-zoom").value = String(zeitleiste.zoomWert));

function werkzeugeAktualisieren() {
  $<HTMLButtonElement>("zl-undo").disabled = !projekt.kannRueckgaengig();
  $<HTMLButtonElement>("zl-redo").disabled = !projekt.kannWiederholen();
  $<HTMLButtonElement>("zl-loeschen").disabled = zeitleiste.auswahl === null;
  $<HTMLButtonElement>("zl-teilen").disabled = !projekt.clips.length;
  $("zl-dauer").textContent = projekt.clips.length ? `${projekt.clips.length} Clips · ${zeitcode(projekt.dauer(), projekt.fps())}` : "";
  $("zeit-gesamt").textContent = zeitcode(wiedergabe.dauer());
}

function teilen() {
  if (!projekt.clips.length) return;
  const t = zeitleiste.kopf;
  const neu = projekt.teilen(t);
  if (neu === null) melden("Hier lässt sich nicht teilen (zu nah an einer Clipgrenze).", "warn", 3000);
}

function loeschen() {
  if (zeitleiste.auswahl === null) return;
  const i = projekt.index(zeitleiste.auswahl);
  projekt.loeschen(zeitleiste.auswahl);
  // Auswahl auf den Nachfolger setzen – so kann man mehrmals hintereinander loeschen
  zeitleiste.auswahl = projekt.clips[Math.min(i, projekt.clips.length - 1)]?.id ?? null;
  zeitleiste.render();
  werkzeugeAktualisieren();
  auswahlZeigen();
}

function auswahlZeigen() {
  const id = zeitleiste.auswahl;
  if (id === null) return;
  const c = projekt.clips[projekt.index(id)];
  if (!c) return;
  const m = medien.get(c.medienId);
  if (!m) return;
  medienEigenschaften(m, [
    ["Start", zeitcode(projekt.start(projekt.index(id)), projekt.fps())],
    ["Länge", zeitcode(c.aus - c.ein, projekt.fps())],
    ["Quelle von", zeitcode(c.ein, m.video?.fps || 30)],
    ["Quelle bis", zeitcode(c.aus, m.video?.fps || 30)],
  ]);
}

$("zl-undo").addEventListener("click", () => projekt.rueckgaengig());
$("zl-redo").addEventListener("click", () => projekt.wiederholen());
$("zl-teilen").addEventListener("click", teilen);
$("zl-loeschen").addEventListener("click", loeschen);
$("zl-zoom").addEventListener("input", (e) => (zeitleiste.zoomWert = Number((e.target as HTMLInputElement).value)));
$("zl-zoom-ein").addEventListener("click", () => zeitleiste.zoomen(zeitleiste.pps * 1.5));
$("zl-zoom-aus").addEventListener("click", () => zeitleiste.zoomen(zeitleiste.pps / 1.5));
$("zl-anpassen").addEventListener("click", () => zeitleiste.anpassen());
$<HTMLInputElement>("zl-zoom").value = String(zeitleiste.zoomWert);

// ---------------------------------------------------------------- Eigenschaften

function medienEigenschaften(m: MedienInfo, clipZeilen?: Array<[string, string]>) {
  const box = $("eigenschaften");
  box.classList.remove("leise");
  box.replaceChildren();

  const abschnitt = (titel: string, zeilen: Array<[string, string]>) => {
    box.append(el("h3", undefined, titel));
    const dl = el("dl");
    for (const [k, w] of zeilen) dl.append(el("dt", undefined, k), el("dd", undefined, w));
    box.append(dl);
  };

  if (clipZeilen) abschnitt("Clip auf der Timeline", clipZeilen);
  abschnitt("Datei", [
    ["Name", m.name],
    ["Größe", groesse(m.groesse)],
    ["Dauer", m.art === "bild" ? "–" : zeitcode(m.dauer, m.video?.fps || 30)],
    ["Container", containerName(m)],
    ["Pfad", m.pfad],
  ]);

  const hinweise: string[] = [];
  if (m.video && m.art !== "audio") {
    const v = m.video;
    abschnitt("Bild", [
      ["Auflösung", `${v.anzeigeBreite} × ${v.anzeigeHoehe}${v.drehung ? ` (gespeichert ${v.breite} × ${v.hoehe})` : ""}`],
      ["Codec", `${v.codec}${v.profil ? ` · ${v.profil}` : ""}`],
      ...(m.art === "video"
        ? ([
            ["Bildrate", v.vfr ? `${v.fps.toFixed(3)} (variabel, Nenn ${v.fpsNominal.toFixed(2)})` : `${v.fps.toFixed(3)} fps`],
            ["Drehung", v.drehung ? `${v.drehung}°` : "keine"],
          ] as Array<[string, string]>)
        : []),
      ["Farbe", `${v.pixFmt} · ${v.bitTiefe} Bit${v.hdr ? ` · ${v.hdr}` : ""}`],
      ["Bitrate", v.bitrate ? `${(v.bitrate / 1e6).toFixed(1)} Mbit/s` : "–"],
    ]);
    if (v.vfr) hinweise.push("Variable Bildrate (typisch Android). Beim Export wird auf eine feste Bildrate umgerechnet, damit der Ton synchron bleibt.");
    if (v.hdr) hinweise.push(`HDR-Video (${v.hdr}). Beim Export wählbar: nach SDR umwandeln oder HDR behalten.`);
    if (m.art === "video" && !abspielbar(v))
      hinweise.push(
        v.codec === "hevc"
          ? "Für die Vorschau fehlt die HEVC-Unterstützung in Windows. Abhilfe: „HEVC-Videoerweiterungen“ aus dem Microsoft Store installieren. Der Export ist davon nicht betroffen."
          : `Codec ${v.codec} kann die Vorschau nicht abspielen.`,
      );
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

// ---------------------------------------------------------------- Statistik

let statTimer = 0;
function statistikUmschalten() {
  statistik.hidden = !statistik.hidden;
  clearInterval(statTimer);
  if (!statistik.hidden) {
    const zeigen = () => {
      const v = wiedergabe.sichtbaresVideo();
      const q = v.getVideoPlaybackQuality();
      const gepuffert = v.buffered.length ? v.buffered.end(v.buffered.length - 1) - v.currentTime : 0;
      statistik.textContent =
        `Bild      ${v.videoWidth} × ${v.videoHeight}\n` +
        `Bilder    ${q.totalVideoFrames}\n` +
        `verworfen ${q.droppedVideoFrames}${q.totalVideoFrames ? ` (${((q.droppedVideoFrames / q.totalVideoFrames) * 100).toFixed(2)} %)` : ""}\n` +
        `Puffer    ${Math.max(0, gepuffert).toFixed(1)} s voraus\n` +
        `Status    ${["leer", "Metadaten", "aktuell", "voraus", "genug"][v.readyState]}`;
    };
    zeigen();
    statTimer = window.setInterval(zeigen, 500);
  }
}

// ---------------------------------------------------------------- Bedienung

$("btn-import").addEventListener("click", importieren);
$("btn-export").addEventListener("click", () => exportDialog.oeffnen());
btnPlay.addEventListener("click", () => wiedergabe.umschalten());
$("btn-zurueck").addEventListener("click", () => wiedergabe.springen(-1 / wiedergabe.fps()));
$("btn-vor").addEventListener("click", () => wiedergabe.springen(1 / wiedergabe.fps()));
$("btn-stat").addEventListener("click", statistikUmschalten);

const lautstaerke = $<HTMLInputElement>("lautstaerke");
lautstaerke.addEventListener("input", () => {
  wiedergabe.lautstaerke = Number(lautstaerke.value);
  wiedergabe.stumm = false;
  wiedergabe.tonSetzen();
  $("btn-ton").textContent = wiedergabe.lautstaerke === 0 ? "🔇" : "🔊";
});
$("btn-ton").addEventListener("click", () => {
  wiedergabe.stumm = !wiedergabe.stumm;
  wiedergabe.tonSetzen();
  $("btn-ton").textContent = wiedergabe.stumm ? "🔇" : "🔊";
});

/** Leertaste/Pfeile wirken auf die Timeline, wenn sie Clips hat und keine Quelle angezeigt wird. */
function sicherTimeline() {
  if (wiedergabe.modus === "leer" && projekt.clips.length) timelineZeigen(zeitleiste.kopf);
}

document.addEventListener("keydown", (e) => {
  if (exportDialog.offen) return;
  const ziel = e.target as HTMLElement;
  if (ziel.tagName === "SELECT" || (ziel.tagName === "INPUT" && (ziel as HTMLInputElement).type !== "range")) return;
  const strg = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();

  if (strg && k === "i") { e.preventDefault(); importieren(); return; }
  if (strg && k === "e") { e.preventDefault(); exportDialog.oeffnen(); return; }
  if (strg && k === "z" && !e.shiftKey) { e.preventDefault(); projekt.rueckgaengig(); return; }
  if ((strg && k === "y") || (strg && e.shiftKey && k === "z")) { e.preventDefault(); projekt.wiederholen(); return; }
  if (strg) return;

  switch (e.key) {
    case " ": e.preventDefault(); sicherTimeline(); wiedergabe.umschalten(); break;
    case "ArrowLeft": e.preventDefault(); sicherTimeline(); wiedergabe.springen(e.shiftKey ? -1 : -1 / wiedergabe.fps()); break;
    case "ArrowRight": e.preventDefault(); sicherTimeline(); wiedergabe.springen(e.shiftKey ? 1 : 1 / wiedergabe.fps()); break;
    case "j": case "J": wiedergabe.springen(-5); break;
    case "k": case "K": wiedergabe.pause(); break;
    case "l": case "L": sicherTimeline(); wiedergabe.abspielen(); break;
    case "Home": e.preventDefault(); wiedergabe.setzeZeit(0); break;
    case "End": e.preventDefault(); wiedergabe.setzeZeit(wiedergabe.dauer()); break;
    case "s": case "S": teilen(); break;
    case "Delete": case "Backspace": e.preventDefault(); loeschen(); break;
    case "+": zeitleiste.zoomen(zeitleiste.pps * 1.5); break;
    case "-": zeitleiste.zoomen(zeitleiste.pps / 1.5); break;
    case "Z": if (e.shiftKey) zeitleiste.anpassen(); break;
    case "m": case "M": $("btn-ton").click(); break;
    case "i": case "I": statistikUmschalten(); break;
  }
});

document.addEventListener("contextmenu", (e) => e.preventDefault());

// ---------------------------------------------------------------- Start

wiedergabe.beiZustand();
zeitleiste.render();
werkzeugeAktualisieren();

listen<ImportErgebnis>("medien-importiert", (e) => ergebnisVerarbeiten(e.payload));

// Automatischer Test (nur der Debug-Build liefert hier etwas):
// importieren, alles auf die Timeline, abspielen, Statistik an.
invoke<ImportErgebnis>("test_import").then((erg) => {
  if (!erg.medien.length && !erg.fehler.length) return;
  ergebnisVerarbeiten(erg);
  for (const m of erg.medien) projekt.einfuegen(m.id);
  zeitleiste.anpassen();
  timelineZeigen(0);
  wiedergabe.stumm = true;
  if (erg.testExport) {
    // Teilen + Loeschen + Export durchspielen
    projekt.teilen(3);
    zeitleiste.auswahl = projekt.clips[1]?.id ?? null;
    loeschen();
    exportDialog.oeffnen();
    $<HTMLButtonElement>("ex-start").click();
    return;
  }
  wiedergabe.abspielen();
  statistikUmschalten();
});

invoke<AppInfo>("app_info").then((info) => {
  const s = $("status");
  if (info.ffmpeg) {
    s.textContent = `v${info.version} · ${info.webviewFest ? "WebView2 fest" : "WebView2 System"}`;
    s.className = info.webviewFest ? "status ok" : "status warn";
  } else {
    s.textContent = "ffmpeg/ffprobe fehlt im Programmordner";
    s.className = "status warn";
  }
});

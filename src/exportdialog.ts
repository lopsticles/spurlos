import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Projekt } from "./projekt";
import type { ExportAuftrag } from "./typen";

interface Fortschritt {
  anteil: number;
  sekunden: number;
  tempo: number | null;
}
interface Ende {
  ok: boolean;
  abgebrochen: boolean;
  ziel: string;
  meldung: string;
}

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/**
 * Export-Dialog: Einstellungen waehlen, Rust oeffnet den Speichern-Dialog und
 * rendert mit ffmpeg direkt in die Zieldatei. Fortschritt kommt per Ereignis.
 */
export class ExportDialog {
  private laeuft = false;
  private gesamt = 0;
  private startZeit = 0;

  constructor(private projekt: Projekt, private melden: (t: string, art?: "info" | "warn" | "fehler") => void) {
    $("ex-abbrechen").addEventListener("click", () => this.abbrechen());
    $("ex-start").addEventListener("click", () => void this.starten());
    $("ex-codec").addEventListener("change", () => this.hdrPruefen());
    $("ex-dialog").addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !this.laeuft) this.schliessen();
      e.stopPropagation();
    });
    listen<Fortschritt>("export-fortschritt", (e) => this.fortschritt(e.payload));
    listen<Ende>("export-ende", (e) => this.ende(e.payload));
  }

  get offen() {
    return !$("ex-dialog").hidden;
  }

  oeffnen() {
    if (this.laeuft) {
      $("ex-dialog").hidden = false;
      return;
    }
    if (!this.projekt.clips.length) {
      this.melden("Die Timeline ist leer – erst Clips hinzufügen.", "warn");
      return;
    }
    const { breite, hoehe } = this.projekt.aufloesung();
    const fps = this.projekt.fps();
    const kurz = Math.min(breite, hoehe);

    const aufl = $<HTMLSelectElement>("ex-aufloesung");
    aufl.replaceChildren();
    const option = (wert: string, text: string) => {
      const o = document.createElement("option");
      o.value = wert;
      o.textContent = text;
      aufl.append(o);
    };
    option("0", `Wie Projekt (${breite} × ${hoehe})`);
    for (const z of [2160, 1440, 1080, 720]) {
      if (z < kurz) {
        const f = z / kurz;
        option(String(z), `${z}p (${gerade(breite * f)} × ${gerade(hoehe * f)})`);
      }
    }

    const fpsSel = $<HTMLSelectElement>("ex-fps");
    fpsSel.replaceChildren();
    const fpsListe = [fps, 24, 25, 30, 50, 60].filter((v, i, a) => a.findIndex((x) => Math.abs(x - v) < 0.01) === i);
    for (const v of fpsListe) {
      const o = document.createElement("option");
      o.value = String(v);
      o.textContent = v === fps ? `${fmtFps(v)} (wie Projekt)` : fmtFps(v);
      fpsSel.append(o);
    }

    const hdrClips = this.projekt.clips.filter((c) => this.projekt.medien.get(c.medienId)?.video?.hdr);
    $("ex-hdr-zeile").hidden = hdrClips.length === 0;
    this.hdrPruefen();

    const dauer = this.projekt.dauer();
    $("ex-info").textContent = `${this.projekt.clips.length} Clips · ${zeitText(dauer)} · Ton AAC 192 kbit/s · Metadaten (z. B. GPS) werden nicht übernommen`;
    this.ansicht("einstellungen");
    $("ex-dialog").hidden = false;
    $<HTMLButtonElement>("ex-start").focus();
  }

  private hdrPruefen() {
    const codec = $<HTMLSelectElement>("ex-codec").value;
    const alleHdr = this.projekt.clips.every((c) => {
      const m = this.projekt.medien.get(c.medienId);
      return m?.art === "video" && !!m.video?.hdr;
    });
    const behalten = $<HTMLSelectElement>("ex-hdr").querySelector('option[value="behalten"]') as HTMLOptionElement;
    behalten.disabled = codec === "h264" || !alleHdr;
    behalten.textContent = behalten.disabled
      ? `HDR behalten (${codec === "h264" ? "nur mit HEVC/AV1" : "nur wenn alle Clips HDR sind"})`
      : "HDR behalten (10 Bit)";
    if (behalten.disabled) $<HTMLSelectElement>("ex-hdr").value = "sdr";
  }

  private auftrag(): ExportAuftrag {
    const { breite, hoehe } = this.projekt.aufloesung();
    const ziel = Number($<HTMLSelectElement>("ex-aufloesung").value);
    const kurz = Math.min(breite, hoehe);
    const f = ziel ? ziel / kurz : 1;
    const erster = this.projekt.medien.get(this.projekt.clips[0].medienId);
    const basis = (erster?.name ?? "Video").replace(/\.[^.]+$/, "");
    return {
      clips: this.projekt.clips.map((c) => ({ medienId: c.medienId, ein: c.ein, aus: c.aus })),
      breite: gerade(breite * f),
      hoehe: gerade(hoehe * f),
      fps: Number($<HTMLSelectElement>("ex-fps").value),
      codec: $<HTMLSelectElement>("ex-codec").value as ExportAuftrag["codec"],
      qualitaet: $<HTMLSelectElement>("ex-qualitaet").value as ExportAuftrag["qualitaet"],
      hdr: $<HTMLSelectElement>("ex-hdr").value as ExportAuftrag["hdr"],
      dateiname: `${basis}_bearbeitet`,
    };
  }

  private async starten() {
    const a = this.auftrag();
    this.gesamt = a.clips.reduce((s, c) => s + (c.aus - c.ein), 0);
    try {
      const ziel = await invoke<string | null>("export_starten", { auftrag: a });
      if (!ziel) return; // Speichern-Dialog abgebrochen
      this.laeuft = true;
      this.startZeit = performance.now();
      $("ex-ziel").textContent = ziel;
      this.fortschritt({ anteil: 0, sekunden: 0, tempo: null });
      this.ansicht("fortschritt");
    } catch (e) {
      this.melden(String(e), "fehler");
    }
  }

  private abbrechen() {
    if (this.laeuft) void invoke("export_abbrechen");
    else this.schliessen();
  }

  private fortschritt(f: Fortschritt) {
    const p = Math.round(f.anteil * 1000) / 10;
    $<HTMLDivElement>("ex-balken-fuell").style.width = `${p}%`;
    let rest = "";
    if (f.anteil > 0.02) {
      const vergangen = (performance.now() - this.startZeit) / 1000;
      rest = ` · noch etwa ${zeitText((vergangen / f.anteil) * (1 - f.anteil))}`;
    }
    $("ex-prozent").textContent = `${p.toFixed(1)} % · ${zeitText(f.sekunden)} von ${zeitText(this.gesamt)}${f.tempo ? ` · ${f.tempo.toFixed(1)}× Echtzeit` : ""}${rest}`;
  }

  private ende(e: Ende) {
    this.laeuft = false;
    if (e.ok) {
      this.schliessen();
      this.melden(`Export fertig: ${e.ziel}`, "info");
    } else if (e.abgebrochen) {
      this.schliessen();
      this.melden("Export abgebrochen – die unfertige Datei wurde gelöscht.", "warn");
    } else {
      $("ex-fehler").textContent = e.meldung;
      this.ansicht("fehler");
    }
  }

  private ansicht(welche: "einstellungen" | "fortschritt" | "fehler") {
    $("ex-einstellungen").hidden = welche !== "einstellungen";
    $("ex-fortschritt").hidden = welche !== "fortschritt";
    $("ex-fehler-box").hidden = welche !== "fehler";
    $("ex-start").hidden = welche !== "einstellungen";
    $("ex-abbrechen").textContent = welche === "fortschritt" ? "Export abbrechen" : welche === "fehler" ? "Schließen" : "Abbrechen";
  }

  private schliessen() {
    $("ex-dialog").hidden = true;
  }
}

function gerade(x: number) {
  return Math.max(2, Math.round(x / 2) * 2);
}

function fmtFps(v: number) {
  return Number.isInteger(v) ? `${v} fps` : `${v.toFixed(3).replace(/0+$/, "")} fps`;
}

function zeitText(s: number) {
  s = Math.max(0, Math.round(s));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}` : `${m}:${String(r).padStart(2, "0")}`;
}

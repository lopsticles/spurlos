import type { Projekt } from "./projekt";
import type { MedienInfo } from "./typen";

export type Modus = "leer" | "quelle" | "timeline";

/**
 * Abspielmotor fuer Quellvorschau und Timeline.
 *
 * Timeline: zwei <video>-Elemente im Wechsel. Waehrend eines laeuft, steht das
 * andere schon am Anfang des naechsten Clips bereit (gesucht, pausiert) –
 * an der Schnittstelle wird nur umgeschaltet. Standbilder laufen ueber eine
 * eigene Uhr. Alles liest direkt aus dem Original (media:-Protokoll).
 */
export class Wiedergabe {
  modus: Modus = "leer";
  quelle: MedienInfo | null = null;
  spielt = false;
  stumm = false;
  lautstaerke = 1;
  beiZeit: (t: number) => void = () => {};
  beiZustand: () => void = () => {};

  private aktiv = 0;
  private t = 0;
  private idx = -1;
  private clipStart = 0;
  private bildUhr = { startT: 0, startJetzt: 0 };
  private vorbereitet: { el: number; clipId: number } | null = null;
  private format = { b: 16, h: 9 };

  constructor(
    private projekt: Projekt,
    private videos: [HTMLVideoElement, HTMLVideoElement],
    private bild: HTMLImageElement,
    private leinwand: HTMLElement,
    private buehne: HTMLElement,
  ) {
    new ResizeObserver(() => this.einpassen()).observe(buehne);
    for (const v of videos) {
      v.addEventListener("ended", () => this.tick());
    }
  }

  // ------------------------------------------------------------ Abfragen

  zeit(): number {
    if (this.modus === "quelle") return this.videos[0].currentTime || 0;
    return this.t;
  }

  dauer(): number {
    if (this.modus === "quelle") return this.quelle?.art === "bild" ? 0 : this.quelle?.dauer ?? 0;
    if (this.modus === "timeline") return this.projekt.dauer();
    return 0;
  }

  fps(): number {
    if (this.modus === "quelle") return this.quelle?.video?.fps || 30;
    return this.projekt.fps();
  }

  /** Aktuell sichtbares Videoelement (fuer Statistik). */
  sichtbaresVideo(): HTMLVideoElement {
    return this.modus === "quelle" ? this.videos[0] : this.videos[this.aktiv];
  }

  // ------------------------------------------------------------ Quellvorschau

  quelleZeigen(m: MedienInfo) {
    this.pause();
    this.modus = "quelle";
    this.quelle = m;
    this.vorbereitet = null;
    this.aktiv = 0;
    if (m.video) this.setzeFormat(m.video.anzeigeBreite, m.video.anzeigeHoehe);
    if (m.art === "bild") {
      this.bild.src = m.url;
      this.zeige("bild");
    } else {
      this.laden(0, m, 0);
      this.zeige(0);
    }
    this.beiZeit(0);
    this.beiZustand();
  }

  // ------------------------------------------------------------ Timeline

  /** Zeigt das Bild an Timeline-Zeit t. `schnell`: beim Ziehen nur Schluesselbilder. */
  timelineZeigen(t: number, schnell = false) {
    if (this.modus !== "timeline") {
      this.pause();
      this.modus = "timeline";
      this.vorbereitet = null;
      const f = this.projekt.aufloesung();
      this.setzeFormat(f.breite, f.hoehe);
      this.beiZustand();
    }
    const dauer = this.projekt.dauer();
    this.t = Math.max(0, Math.min(t, dauer));
    const treffer = this.projekt.clipBei(this.t);
    if (!treffer) {
      this.idx = -1;
      this.zeige(null);
      this.beiZeit(this.t);
      return;
    }
    const { index, clip, start } = treffer;
    const m = this.projekt.medien.get(clip.medienId)!;
    this.idx = index;
    this.clipStart = start;
    const lokal = Math.min(this.t - start, clip.aus - clip.ein - 1e-3);

    if (m.art === "bild") {
      if (this.bild.dataset.mid !== String(m.id)) {
        this.bild.src = m.url;
        this.bild.dataset.mid = String(m.id);
      }
      this.zeige("bild");
    } else {
      const el = this.vorbereitet?.clipId === clip.id ? this.vorbereitet.el : this.aktiv;
      this.vorbereitet = null;
      this.aktiv = el;
      this.laden(el, m, clip.ein + lokal, schnell);
      this.zeige(el);
    }
    this.beiZeit(this.t);
  }

  /** Nach Aenderungen an der Timeline neu aufbauen. */
  neuLaden() {
    if (this.modus !== "timeline") return;
    const lief = this.spielt;
    this.pause();
    this.vorbereitet = null;
    const f = this.projekt.aufloesung();
    this.setzeFormat(f.breite, f.hoehe);
    this.timelineZeigen(this.t);
    if (lief) this.abspielen();
  }

  // ------------------------------------------------------------ Steuerung

  abspielen() {
    if (this.spielt) return;
    if (this.modus === "quelle") {
      if (this.quelle?.art === "bild") return;
      this.spielt = true;
      this.tonSetzen();
      void this.videos[0].play().catch(() => this.pause());
    } else if (this.modus === "timeline") {
      if (!this.projekt.clips.length) return;
      if (this.t >= this.projekt.dauer() - 1e-3) this.timelineZeigen(0);
      if (this.idx < 0) return;
      this.spielt = true;
      this.clipStarten();
      this.vorbereiten(this.idx + 1);
    } else return;
    this.beiZustand();
    requestAnimationFrame(() => this.tick());
  }

  pause() {
    const war = this.spielt;
    this.spielt = false;
    for (const v of this.videos) v.pause();
    if (war) this.beiZustand();
  }

  umschalten() {
    this.spielt ? this.pause() : this.abspielen();
  }

  springen(sekunden: number) {
    this.pause();
    if (this.modus === "quelle") {
      const v = this.videos[0];
      v.currentTime = Math.max(0, Math.min(this.dauer(), v.currentTime + sekunden));
      this.beiZeit(v.currentTime);
    } else if (this.modus === "timeline") {
      this.timelineZeigen(this.t + sekunden);
    }
  }

  setzeZeit(t: number, schnell = false) {
    if (this.modus === "quelle") {
      const v = this.videos[0];
      if (schnell && "fastSeek" in v) (v as any).fastSeek(t);
      else v.currentTime = t;
      this.beiZeit(t);
    } else {
      this.timelineZeigen(t, schnell);
    }
  }

  tonSetzen() {
    this.videos.forEach((v, i) => {
      const hoerbar = (this.modus === "quelle" ? i === 0 : i === this.aktiv) && !this.stumm;
      v.muted = !hoerbar;
      v.volume = this.lautstaerke;
    });
  }

  // ------------------------------------------------------------ intern

  private tick() {
    if (!this.spielt) return;
    if (this.modus === "quelle") {
      const v = this.videos[0];
      this.beiZeit(v.currentTime);
      if (v.ended) {
        this.pause();
        return;
      }
    } else {
      const clip = this.projekt.clips[this.idx];
      if (!clip) return this.pause();
      const m = this.projekt.medien.get(clip.medienId)!;
      const d = clip.aus - clip.ein;
      if (m.art === "bild") {
        this.t = this.bildUhr.startT + (performance.now() - this.bildUhr.startJetzt) / 1000;
        if (this.t >= this.clipStart + d) return this.weiter();
      } else {
        const v = this.videos[this.aktiv];
        this.t = this.clipStart + Math.max(0, v.currentTime - clip.ein);
        if (v.currentTime >= clip.aus - 0.5 / this.fps() || v.ended) return this.weiter();
      }
      this.beiZeit(this.t);
    }
    requestAnimationFrame(() => this.tick());
  }

  private weiter() {
    const naechster = this.idx + 1;
    if (naechster >= this.projekt.clips.length) {
      this.pause();
      this.t = this.projekt.dauer();
      this.beiZeit(this.t);
      return;
    }
    const clip = this.projekt.clips[naechster];
    const m = this.projekt.medien.get(clip.medienId)!;
    this.clipStart += this.projekt.dauerVon(this.projekt.clips[this.idx]);
    this.idx = naechster;
    this.t = this.clipStart;

    if (m.art === "bild") {
      this.videos[this.aktiv].pause();
      this.bild.src = m.url;
      this.bild.dataset.mid = String(m.id);
      this.zeige("bild");
    } else {
      const neu = 1 - this.aktiv;
      if (this.vorbereitet?.clipId !== clip.id) this.laden(neu, m, clip.ein);
      this.vorbereitet = null;
      const alt = this.aktiv;
      this.aktiv = neu;
      this.zeige(neu);
      this.videos[alt].pause();
    }
    this.clipStarten();
    this.vorbereiten(naechster + 1);
    this.beiZeit(this.t);
    requestAnimationFrame(() => this.tick());
  }

  private clipStarten() {
    const clip = this.projekt.clips[this.idx];
    const m = this.projekt.medien.get(clip.medienId)!;
    if (m.art === "bild") {
      this.bildUhr = { startT: this.t, startJetzt: performance.now() };
    } else {
      this.tonSetzen();
      void this.videos[this.aktiv].play().catch(() => this.pause());
    }
  }

  /** Naechsten Video-Clip im freien Element bereitstellen. */
  private vorbereiten(k: number) {
    const clip = this.projekt.clips[k];
    if (!clip) return;
    const m = this.projekt.medien.get(clip.medienId)!;
    if (m.art === "bild") return;
    const el = 1 - this.aktiv;
    this.laden(el, m, clip.ein);
    this.vorbereitet = { el, clipId: clip.id };
  }

  private laden(el: number, m: MedienInfo, quellzeit: number, schnell = false) {
    const v = this.videos[el];
    if (v.dataset.mid !== String(m.id)) {
      v.src = m.url;
      v.dataset.mid = String(m.id);
    }
    if (schnell && "fastSeek" in v) (v as any).fastSeek(quellzeit);
    else v.currentTime = quellzeit;
  }

  private zeige(was: number | "bild" | null) {
    this.videos.forEach((v, i) => v.classList.toggle("sichtbar", was === i));
    this.bild.classList.toggle("sichtbar", was === "bild");
    this.tonSetzen();
  }

  private setzeFormat(b: number, h: number) {
    this.format = { b: Math.max(1, b), h: Math.max(1, h) };
    this.einpassen();
  }

  private einpassen() {
    const r = this.buehne.getBoundingClientRect();
    const f = this.format.b / this.format.h;
    let w = r.width, h = r.width / f;
    if (h > r.height) { h = r.height; w = h * f; }
    this.leinwand.style.width = `${Math.floor(w)}px`;
    this.leinwand.style.height = `${Math.floor(h)}px`;
  }
}

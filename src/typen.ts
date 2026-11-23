// Spiegeln die Rust-Strukturen in medien.rs / export.rs.

export interface VideoInfo {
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

export interface AudioInfo {
  codec: string;
  kanaele: number;
  abtastrate: number;
}

export interface MedienInfo {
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

export interface ImportErgebnis {
  medien: MedienInfo[];
  fehler: string[];
  /** Nur Debug-Test */
  testExport?: boolean;
}

export interface AppInfo {
  version: string;
  ffmpeg: boolean;
  webviewFest: boolean;
  programmOrdner: string;
}

/** Ein Abschnitt einer Quelle auf der Timeline. Zeiten in Sekunden der Quelle. */
export interface Clip {
  id: number;
  medienId: number;
  ein: number;
  aus: number;
}

export interface ExportAuftrag {
  clips: { medienId: number; ein: number; aus: number }[];
  breite: number;
  hoehe: number;
  fps: number;
  codec: "h264" | "hevc" | "av1";
  qualitaet: "hoch" | "mittel" | "klein";
  hdr: "sdr" | "behalten";
  dateiname: string;
}

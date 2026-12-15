/* Schnittstelle der FFmpeg-Bruecke. Muss 1:1 zu src/ff.rs passen. */
#ifndef FFBRUECKE_H
#define FFBRUECKE_H

#include <stdint.h>

typedef struct VeVideo {
    char codec[32];
    char profil[48];
    char pix_fmt[32];
    int32_t breite, hoehe;
    int32_t drehung;          /* Grad gegen den Uhrzeigersinn (Display-Matrix) */
    int32_t bit_tiefe;
    int32_t farb_transfer;    /* enum AVColorTransferCharacteristic */
    int32_t farb_primaer;
    int32_t farb_matrix;
    int32_t farb_bereich;
    double fps;               /* Mittel (avg_frame_rate) */
    double fps_nominal;       /* r_frame_rate */
    double dauer;
    int64_t bitrate;
} VeVideo;

typedef struct VeAudio {
    char codec[32];
    int32_t kanaele;
    int32_t abtastrate;
} VeAudio;

typedef struct VeInfo {
    char container[64];
    double dauer;
    int64_t bitrate_gesamt;
    int32_t video_index;      /* -1 = kein Videostrom */
    int32_t audio_index;
    VeVideo video;
    VeAudio audio;
} VeInfo;

void ve_init(void);
void ve_versionen(char *ziel, int groesse);
int ve_analysieren(const char *pfad_utf8, VeInfo *info, char *fehler, int fehler_groesse);

/* ------------------------------------------------------------ Wiedergabe (N2)
 *
 * Eine Quelle = geoeffnete Datei mit je einem Dekoder fuer Bild und Ton.
 * Aufteilung auf Faeden (in Rust): ein Faden liest Pakete (ve_paket_lesen,
 * ve_suchen), ein Faden dekodiert Bild (ve_video_*), einer Ton (ve_audio_*).
 * Jede Funktionsgruppe darf nur von ihrem Faden aufgerufen werden.
 * Zeiten sind Sekunden ab Dateibeginn (start_time abgezogen).
 */
typedef struct VeQuelle VeQuelle;

typedef struct VeQuellInfo {
    int32_t hat_video;
    int32_t hat_audio;
    int32_t hw_moeglich;      /* 0 Software, 1 d3d11va, 2 d3d12va */
    int32_t rest_;
    double dauer;
    double bild_dauer;        /* 1/fps (Nennwert), falls ein Bild keine Dauer hat */
    char decoder[32];
} VeQuellInfo;

/* Ein dekodiertes Bild, immer NV12 (8 Bit) oder P010 (10..16 Bit) im RAM, dazu ggf. Alpha. */
typedef struct VeBild {
    int32_t format;           /* 0 = NV12, 1 = P010 */
    int32_t breite, hoehe;
    int32_t hw;               /* 0 = Software, 1 = D3D11, 2 = D3D12 (GPU-Bilder werden in den RAM geholt) */
    const uint8_t *ebene[2];
    int32_t zeile[2];
    double pts, dauer;
    int32_t matrix, bereich, transfer, primaer;
    void *intern;
    /* Alpha (nur Quellen mit Transparenz, z. B. PNG-Logos): 8 Bit, volle Aufloesung, sonst NULL */
    const uint8_t *alpha;
    int32_t alpha_zeile;
    void *intern_alpha;
} VeBild;

/* Dekodierter Ton: 48 kHz, float, Stereo verschraenkt. */
typedef struct VeTon {
    float *daten;
    int32_t frames;
    int32_t rest_;
    double pts;
} VeTon;

VeQuelle *ve_quelle_oeffnen(const char *pfad_utf8, int hw, VeQuellInfo *info, char *fehler, int fehler_groesse);
void ve_quelle_schliessen(VeQuelle *q);

/* Leser: 0 = Paket, 1 = Dateiende, <0 = Fehler. art: 0 Bild, 1 Ton. */
int ve_paket_lesen(VeQuelle *q, void **paket, int *art, int *groesse);
void ve_paket_frei(void *paket);
/* Springt auf das Schluesselbild an oder vor `sek`. */
int ve_suchen(VeQuelle *q, double sek);

/* senden: 0 = ok, 1 = erst empfangen, 2 = Ende, <0 Fehler (Paket NULL = Rest ausgeben).
 * empfangen: 0 = geliefert, 1 = braucht Pakete, 2 = Ende, 3 = uebersprungen (Bild endet
 * vor `verwerfen_bis`, -1e9 = keins), <0 Fehler. */
int ve_video_senden(VeQuelle *q, void *paket);
int ve_video_empfangen(VeQuelle *q, VeBild **bild, double verwerfen_bis);
void ve_video_zuruecksetzen(VeQuelle *q);
void ve_bild_frei(VeBild *b);

int ve_audio_senden(VeQuelle *q, void *paket);
int ve_audio_empfangen(VeQuelle *q, VeTon **ton);
void ve_audio_zuruecksetzen(VeQuelle *q);
void ve_ton_frei(VeTon *t);
/* Bildstrom abschalten (Ton-Clips, Wellenform). Nur vor dem ersten Lesen aufrufen. */
void ve_quelle_nur_ton(VeQuelle *q);
void ve_quelle_nur_bild(VeQuelle *q);

/* Tempo (Stufe 4b): atempo-Kette wie im Export, z. B. "atempo=0.5,atempo=0.75".
 * Ein- und Ausgang 48 kHz float Stereo. Nur von einem Faden benutzen. */
typedef struct VeTempo VeTempo;
VeTempo *ve_tempo_neu(const char *kette);
int ve_tempo_rein(VeTempo *t, const float *daten, int frames);
int ve_tempo_raus(VeTempo *t, VeTon **ton);
void ve_tempo_frei(VeTempo *t);

/* Vorschaubilder (Filmstreifen): Software-Dekoder, nur Schluesselbilder.
 * bild: Schluesselbild an/vor `sek` als BGRA breite x hoehe (Zeilen ohne Luecke). 0 = ok. */
VeQuelle *ve_vorschau_oeffnen(const char *pfad_utf8, char *fehler, int fehler_groesse);
int ve_vorschau_bild(VeQuelle *q, double sek, int breite, int hoehe, uint8_t *bgra);

#endif

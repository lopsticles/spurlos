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

#endif

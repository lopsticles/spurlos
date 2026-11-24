/*
 * Eigene Bruecke zwischen VideoEditor (Rust) und den FFmpeg-Bibliotheken.
 *
 * Warum C: Die Strukturen von FFmpeg werden hier gegen die echten Header
 * uebersetzt und stimmen damit garantiert. Rust sieht nur flache Funktionen
 * und einfache Strukturen (ffbruecke.h) – keine fremde Bindings-Crate.
 *
 * Regeln:
 *  - Nur lokale Dateien: protocol_whitelist=file bei jedem Oeffnen.
 *  - Es wird nichts geschrieben. Alles, was gelesen wird, bleibt im RAM.
 *  - FFmpeg-Protokollausgaben sind abgeschaltet (keine Pfade auf stderr).
 */
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libavutil/display.h>
#include <libavutil/pixdesc.h>
#include <libavutil/dict.h>

#include "ffbruecke.h"

static void kopieren(char *ziel, size_t groesse, const char *quelle)
{
    if (!quelle) quelle = "";
    snprintf(ziel, groesse, "%s", quelle);
}

static double bruch(AVRational r)
{
    return (r.num != 0 && r.den != 0) ? (double)r.num / (double)r.den : 0.0;
}

void ve_init(void)
{
    av_log_set_level(AV_LOG_QUIET);
}

void ve_versionen(char *ziel, int groesse)
{
    snprintf(ziel, (size_t)groesse, "avformat %u.%u, avcodec %u.%u, avutil %u.%u",
             avformat_version() >> 16, (avformat_version() >> 8) & 0xff,
             avcodec_version() >> 16, (avcodec_version() >> 8) & 0xff,
             avutil_version() >> 16, (avutil_version() >> 8) & 0xff);
}

static int drehung(const AVStream *st)
{
    const AVPacketSideData *sd = av_packet_side_data_get(
        st->codecpar->coded_side_data, st->codecpar->nb_coded_side_data,
        AV_PKT_DATA_DISPLAYMATRIX);
    if (sd && sd->size >= 9 * 4) {
        double r = av_display_rotation_get((const int32_t *)sd->data);
        if (r == r) /* nicht NaN */
            return (int)(r < 0 ? r - 0.5 : r + 0.5);
    }
    /* Altes Tag ist im Uhrzeigersinn, die Display-Matrix dagegen. */
    const AVDictionaryEntry *t = av_dict_get(st->metadata, "rotate", NULL, 0);
    if (t && t->value)
        return -atoi(t->value);
    return 0;
}

int ve_analysieren(const char *pfad_utf8, VeInfo *info, char *fehler, int fehler_groesse)
{
    AVFormatContext *fmt = NULL;
    AVDictionary *opt = NULL;
    int rc;

    memset(info, 0, sizeof(*info));
    info->video_index = -1;
    info->audio_index = -1;
    if (fehler_groesse > 0) fehler[0] = 0;

    av_dict_set(&opt, "protocol_whitelist", "file", 0);
    rc = avformat_open_input(&fmt, pfad_utf8, NULL, &opt);
    av_dict_free(&opt);
    if (rc < 0) {
        av_strerror(rc, fehler, (size_t)fehler_groesse);
        return rc;
    }
    rc = avformat_find_stream_info(fmt, NULL);
    if (rc < 0) {
        av_strerror(rc, fehler, (size_t)fehler_groesse);
        avformat_close_input(&fmt);
        return rc;
    }

    kopieren(info->container, sizeof(info->container), fmt->iformat ? fmt->iformat->name : "");
    info->dauer = fmt->duration > 0 ? (double)fmt->duration / AV_TIME_BASE : 0.0;
    info->bitrate_gesamt = fmt->bit_rate;

    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        const AVStream *st = fmt->streams[i];
        const AVCodecParameters *p = st->codecpar;

        if (p->codec_type == AVMEDIA_TYPE_VIDEO && info->video_index < 0 &&
            !(st->disposition & AV_DISPOSITION_ATTACHED_PIC)) {
            VeVideo *v = &info->video;
            const AVPixFmtDescriptor *d = av_pix_fmt_desc_get((enum AVPixelFormat)p->format);
            info->video_index = (int)i;
            kopieren(v->codec, sizeof(v->codec), avcodec_get_name(p->codec_id));
            kopieren(v->profil, sizeof(v->profil), avcodec_profile_name(p->codec_id, p->profile));
            kopieren(v->pix_fmt, sizeof(v->pix_fmt), av_get_pix_fmt_name((enum AVPixelFormat)p->format));
            v->breite = p->width;
            v->hoehe = p->height;
            v->drehung = drehung(st);
            v->fps = bruch(st->avg_frame_rate);
            v->fps_nominal = bruch(st->r_frame_rate);
            v->bit_tiefe = p->bits_per_raw_sample > 0 ? p->bits_per_raw_sample
                         : (d ? d->comp[0].depth : 8);
            v->farb_transfer = (int)p->color_trc;
            v->farb_primaer = (int)p->color_primaries;
            v->farb_matrix = (int)p->color_space;
            v->farb_bereich = (int)p->color_range;
            v->bitrate = p->bit_rate;
            v->dauer = (st->duration > 0) ? st->duration * av_q2d(st->time_base) : 0.0;
        } else if (p->codec_type == AVMEDIA_TYPE_AUDIO && info->audio_index < 0) {
            VeAudio *a = &info->audio;
            info->audio_index = (int)i;
            kopieren(a->codec, sizeof(a->codec), avcodec_get_name(p->codec_id));
            a->kanaele = p->ch_layout.nb_channels;
            a->abtastrate = p->sample_rate;
        }
    }

    avformat_close_input(&fmt);
    return 0;
}

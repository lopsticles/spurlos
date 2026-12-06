/*
 * FFmpeg-Bruecke, Teil Tempo (Stufe 4b): Ton schneller/langsamer abspielen,
 * ohne die Tonhoehe zu aendern - mit FFmpegs `atempo` (libavfilter).
 *
 * Der Export nutzt dieselbe Filterkette (Text kommt aus Rust, ff::atempo_kette),
 * damit Vorschau und Ergebnis gleich klingen.
 *
 * Ein- und Ausgang: 48 kHz float Stereo verschraenkt (wie VeTon). Nur RAM.
 */
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

#include <libavfilter/avfilter.h>
#include <libavfilter/buffersrc.h>
#include <libavfilter/buffersink.h>
#include <libavutil/channel_layout.h>
#include <libavutil/frame.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>

#include "ffbruecke.h"

struct VeTempo {
    AVFilterGraph *graph;
    AVFilterContext *ein, *aus;
    AVFrame *roh;
    int64_t eingang;   /* bisher eingespeiste Frames (fuer pts) */
};

void ve_tempo_frei(VeTempo *t)
{
    if (!t) return;
    avfilter_graph_free(&t->graph);
    av_frame_free(&t->roh);
    free(t);
}

VeTempo *ve_tempo_neu(const char *kette)
{
    char text[512];
    AVFilterInOut *ausgaenge = NULL, *eingaenge = NULL;
    VeTempo *t = calloc(1, sizeof(VeTempo));
    if (!t) return NULL;
    t->graph = avfilter_graph_alloc();
    t->roh = av_frame_alloc();
    if (!t->graph || !t->roh) goto fehler;
    t->graph->nb_threads = 1;

    if (avfilter_graph_create_filter(&t->ein, avfilter_get_by_name("abuffer"), "ein",
            "sample_rate=48000:sample_fmt=flt:channel_layout=stereo:time_base=1/48000", NULL, t->graph) < 0)
        goto fehler;
    if (avfilter_graph_create_filter(&t->aus, avfilter_get_by_name("abuffersink"), "aus", NULL, NULL, t->graph) < 0)
        goto fehler;

    /* Ausgang wieder auf float Stereo 48 kHz festnageln */
    if (snprintf(text, sizeof text, "%s,aformat=sample_fmts=flt:channel_layouts=stereo:sample_rates=48000", kette) >= (int)sizeof text)
        goto fehler;
    ausgaenge = avfilter_inout_alloc();
    eingaenge = avfilter_inout_alloc();
    if (!ausgaenge || !eingaenge) goto fehler;
    ausgaenge->name = av_strdup("in");
    ausgaenge->filter_ctx = t->ein;
    ausgaenge->pad_idx = 0;
    ausgaenge->next = NULL;
    eingaenge->name = av_strdup("out");
    eingaenge->filter_ctx = t->aus;
    eingaenge->pad_idx = 0;
    eingaenge->next = NULL;
    if (avfilter_graph_parse_ptr(t->graph, text, &eingaenge, &ausgaenge, NULL) < 0) goto fehler;
    if (avfilter_graph_config(t->graph, NULL) < 0) goto fehler;
    avfilter_inout_free(&eingaenge);
    avfilter_inout_free(&ausgaenge);
    return t;

fehler:
    avfilter_inout_free(&eingaenge);
    avfilter_inout_free(&ausgaenge);
    ve_tempo_frei(t);
    return NULL;
}

/* frames Stereo-Frames einspeisen; daten == NULL = Ende (Rest ausgeben). 0 = ok. */
int ve_tempo_rein(VeTempo *t, const float *daten, int frames)
{
    AVFrame *f;
    AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
    int rc;
    if (!daten)
        return av_buffersrc_add_frame_flags(t->ein, NULL, 0);
    if (frames <= 0) return 0;
    f = av_frame_alloc();
    if (!f) return AVERROR(ENOMEM);
    f->format = AV_SAMPLE_FMT_FLT;
    f->sample_rate = 48000;
    f->nb_samples = frames;
    f->pts = t->eingang;
    av_channel_layout_copy(&f->ch_layout, &stereo);
    rc = av_frame_get_buffer(f, 0);
    if (rc >= 0) {
        memcpy(f->data[0], daten, sizeof(float) * 2 * (size_t)frames);
        t->eingang += frames;
        rc = av_buffersrc_add_frame_flags(t->ein, f, AV_BUFFERSRC_FLAG_KEEP_REF);
    }
    av_frame_free(&f);
    return rc;
}

/* Fertigen Ton abholen: 0 = geliefert (*ton), 1 = braucht mehr, 2 = Ende, <0 Fehler.
 * pts im Ergebnis ist ohne Bedeutung (der Aufrufer zaehlt die Frames). */
int ve_tempo_raus(VeTempo *t, VeTon **ton)
{
    VeTon *e;
    int rc;
    *ton = NULL;
    rc = av_buffersink_get_frame(t->aus, t->roh);
    if (rc == AVERROR(EAGAIN)) return 1;
    if (rc == AVERROR_EOF) return 2;
    if (rc < 0) return rc;
    e = calloc(1, sizeof(VeTon));
    if (!e) {
        av_frame_unref(t->roh);
        return AVERROR(ENOMEM);
    }
    e->frames = t->roh->nb_samples;
    e->daten = malloc(sizeof(float) * 2 * (size_t)(e->frames > 0 ? e->frames : 1));
    if (!e->daten) {
        free(e);
        av_frame_unref(t->roh);
        return AVERROR(ENOMEM);
    }
    memcpy(e->daten, t->roh->data[0], sizeof(float) * 2 * (size_t)e->frames);
    av_frame_unref(t->roh);
    *ton = e;
    return 0;
}

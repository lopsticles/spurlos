/*
 * FFmpeg-Bruecke, Teil Wiedergabe (N2): Datei oeffnen, Pakete lesen, suchen,
 * Bild und Ton dekodieren. Schnittstelle in ffbruecke.h.
 *
 * Bilder kommen als NV12/P010 im RAM an: GPU-Bilder (d3d11va) werden sofort
 * in den RAM uebertragen, damit der Dekoder keine Flaechen festhaelt;
 * Software-Bilder in anderen Formaten wandelt swscale um.
 * Ton kommt als 48 kHz float Stereo (swresample).
 *
 * Regeln wie in ffbruecke.c: nur protocol_whitelist=file, nichts schreiben.
 */
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <stdio.h>

#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d12va.h>
#include <libavutil/channel_layout.h>
#include <libavutil/pixdesc.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>

#include "ffbruecke.h"

/* GPU-Stufen. D3D12 zuerst: FFmpegs d3d11va scheitert an sehr grossen Bildern
 * (z. B. 4K HEVC mit 100 Mbit/s: "Failed to add bitstream buffer"), d3d12va nicht. */
#define HW_D3D12 2
#define HW_D3D11 1

/* Holt D3D12-Bilder in den RAM: eigene Kopierschlange und ein wiederverwendeter
 * Ruecklesepuffer (FFmpegs eigene Uebertragung braucht ~40 ms je 4K-Bild). */
typedef struct Rueckleser {
    ID3D12Device *geraet;
    ID3D12CommandQueue *schlange;
    ID3D12CommandAllocator *zuteiler;
    ID3D12GraphicsCommandList *liste;
    ID3D12Fence *zaun;
    UINT64 wert;
    HANDLE ereignis;
    ID3D12Resource *zwischen;   /* im Grafikspeicher */
    ID3D12Resource *puffer;     /* Ruecklesepuffer (RAM) */
    UINT64 puffer_groesse;
    AVBufferPool *pool;         /* Bildspeicher im RAM, wiederverwendet */
    int pool_groesse;
} Rueckleser;

struct VeQuelle {
    AVFormatContext *fmt;
    int vi, ai;
    AVCodecContext *vdec, *adec;
    AVBufferRef *hw;
    int hw_art;
    SwsContext *sws;
    SwsContext *sws_a;     /* Alpha herausholen (transparente Bilder) */
    SwrContext *swr;
    AVFrame *vroh, *aroh;
    double start;          /* Sekunden, wird von allen Zeiten abgezogen */
    double bild_dauer;
    AVChannelLayout swr_ein;
    int swr_format, swr_rate;
    Rueckleser rl;
};

static double q2(AVRational r)
{
    return (r.num != 0 && r.den != 0) ? (double)r.num / (double)r.den : 0.0;
}

static enum AVPixelFormat format_waehlen(AVCodecContext *c, const enum AVPixelFormat *liste)
{
    const enum AVPixelFormat *f;
    const VeQuelle *q = c->opaque;
    enum AVPixelFormat gpu = q->hw_art == HW_D3D12 ? AV_PIX_FMT_D3D12 : AV_PIX_FMT_D3D11;
    for (f = liste; *f != AV_PIX_FMT_NONE; f++)
        if (*f == gpu)
            return *f;
    /* GPU kann dieses Profil nicht: erstes Software-Format */
    for (f = liste; *f != AV_PIX_FMT_NONE; f++) {
        const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(*f);
        if (d && !(d->flags & AV_PIX_FMT_FLAG_HWACCEL))
            return *f;
    }
    return AV_PIX_FMT_NONE;
}

static int hw_unterstuetzt(const AVCodec *codec, enum AVHWDeviceType typ)
{
    for (int i = 0;; i++) {
        const AVCodecHWConfig *k = avcodec_get_hw_config(codec, i);
        if (!k) return 0;
        if (k->device_type == typ && (k->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX))
            return 1;
    }
}

static void rueckleser_frei(Rueckleser *r)
{
    av_buffer_pool_uninit(&r->pool);
    if (r->puffer) ID3D12Resource_Release(r->puffer);
    if (r->zwischen) ID3D12Resource_Release(r->zwischen);
    if (r->liste) ID3D12GraphicsCommandList_Release(r->liste);
    if (r->zuteiler) ID3D12CommandAllocator_Release(r->zuteiler);
    if (r->schlange) ID3D12CommandQueue_Release(r->schlange);
    if (r->zaun) ID3D12Fence_Release(r->zaun);
    if (r->ereignis) CloseHandle(r->ereignis);
    memset(r, 0, sizeof(*r));
}

static ID3D12Resource *puffer_anlegen(ID3D12Device *geraet, D3D12_HEAP_TYPE art, UINT64 groesse)
{
    ID3D12Resource *p = NULL;
    D3D12_HEAP_PROPERTIES hp = { art, D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_MEMORY_POOL_UNKNOWN, 0, 0 };
    D3D12_RESOURCE_DESC bd = { D3D12_RESOURCE_DIMENSION_BUFFER, 0, groesse, 1, 1, 1, DXGI_FORMAT_UNKNOWN, { 1, 0 },
                               D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_RESOURCE_FLAG_NONE };
    if (FAILED(ID3D12Device_CreateCommittedResource(geraet, &hp, D3D12_HEAP_FLAG_NONE, &bd, D3D12_RESOURCE_STATE_COPY_DEST,
                                                    NULL, &IID_ID3D12Resource, (void **)&p)))
        return NULL;
    return p;
}

static int rueckleser_anlegen(Rueckleser *r, ID3D12Device *geraet)
{
    D3D12_COMMAND_QUEUE_DESC sd = { D3D12_COMMAND_LIST_TYPE_DIRECT, 0, D3D12_COMMAND_QUEUE_FLAG_NONE, 0 };
    r->geraet = geraet;
    if (FAILED(ID3D12Device_CreateCommandQueue(geraet, &sd, &IID_ID3D12CommandQueue, (void **)&r->schlange)) ||
        FAILED(ID3D12Device_CreateCommandAllocator(geraet, D3D12_COMMAND_LIST_TYPE_DIRECT, &IID_ID3D12CommandAllocator, (void **)&r->zuteiler)) ||
        FAILED(ID3D12Device_CreateCommandList(geraet, 0, D3D12_COMMAND_LIST_TYPE_DIRECT, r->zuteiler, NULL, &IID_ID3D12GraphicsCommandList, (void **)&r->liste)) ||
        FAILED(ID3D12GraphicsCommandList_Close(r->liste)) ||
        FAILED(ID3D12Device_CreateFence(geraet, 0, D3D12_FENCE_FLAG_NONE, &IID_ID3D12Fence, (void **)&r->zaun)) ||
        !(r->ereignis = CreateEventW(NULL, FALSE, FALSE, NULL))) {
        rueckleser_frei(r);
        return 0;
    }
    return 1;
}

/* GPU-Geraet anlegen (D3D12 mit eigenem Rueckleser, sonst D3D11). */
static int hw_geraet(VeQuelle *q, int art)
{
    if (art == HW_D3D12) {
        AVHWDeviceContext *d;
        if (av_hwdevice_ctx_create(&q->hw, AV_HWDEVICE_TYPE_D3D12VA, NULL, NULL, 0) < 0)
            return 0;
        d = (AVHWDeviceContext *)q->hw->data;
        if (!rueckleser_anlegen(&q->rl, ((AVD3D12VADeviceContext *)d->hwctx)->device)) {
            av_buffer_unref(&q->hw);
            return 0;
        }
        return 1;
    }
    return av_hwdevice_ctx_create(&q->hw, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) >= 0;
}

static AVCodecContext *dekoder_oeffnen(const AVStream *st, VeQuelle *q, int hw, int *hw_an)
{
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    const AVCodec *gpu_codec = codec;
    AVCodecContext *c;
    int art = hw_an ? hw : 0;
    if (hw_an) *hw_an = 0;
    if (!codec) return NULL;
    /* AV1: FFmpeg nimmt sonst libdav1d (nur Software); der eigene "av1"-Dekoder
     * kann die GPU nutzen, aber nur mit ihr dekodieren. */
    if (art > 0 && st->codecpar->codec_id == AV_CODEC_ID_AV1) {
        const AVCodec *n = avcodec_find_decoder_by_name("av1");
        if (n) gpu_codec = n;
    }
    /* Beste verfuegbare Stufe: D3D12 -> D3D11 -> Software */
    while (art > 0 && !(hw_unterstuetzt(gpu_codec, art == HW_D3D12 ? AV_HWDEVICE_TYPE_D3D12VA : AV_HWDEVICE_TYPE_D3D11VA) && hw_geraet(q, art)))
        art--;
    if (art > 0) codec = gpu_codec;
    c = avcodec_alloc_context3(codec);
    if (!c) return NULL;
    if (avcodec_parameters_to_context(c, st->codecpar) < 0) {
        avcodec_free_context(&c);
        return NULL;
    }
    c->pkt_timebase = st->time_base;
    if (art > 0) {
        hw = art;
        q->hw_art = hw;
        c->opaque = q;
        c->hw_device_ctx = av_buffer_ref(q->hw);
        c->get_format = format_waehlen;
        c->thread_count = 1;
        *hw_an = hw;
    } else {
        /* hw < 0: Vorschaubilder, ein Faden (laeuft neben dem Player) */
        c->thread_count = hw < 0 ? 1 : 0;
    }
    if (avcodec_open2(c, codec, NULL) < 0) {
        avcodec_free_context(&c);
        return NULL;
    }
    return c;
}

VeQuelle *ve_quelle_oeffnen(const char *pfad_utf8, int hw, VeQuellInfo *info, char *fehler, int fehler_groesse)
{
    AVDictionary *opt = NULL;
    VeQuelle *q;
    int rc, hw_an = 0;

    memset(info, 0, sizeof(*info));
    if (fehler_groesse > 0) fehler[0] = 0;
    q = calloc(1, sizeof(VeQuelle));
    if (!q) return NULL;
    q->vi = q->ai = -1;

    av_dict_set(&opt, "protocol_whitelist", "file", 0);
    rc = avformat_open_input(&q->fmt, pfad_utf8, NULL, &opt);
    av_dict_free(&opt);
    if (rc >= 0) rc = avformat_find_stream_info(q->fmt, NULL);
    if (rc < 0) {
        av_strerror(rc, fehler, (size_t)fehler_groesse);
        ve_quelle_schliessen(q);
        return NULL;
    }
    q->start = q->fmt->start_time != AV_NOPTS_VALUE ? (double)q->fmt->start_time / AV_TIME_BASE : 0.0;

    for (unsigned i = 0; i < q->fmt->nb_streams; i++) {
        AVStream *st = q->fmt->streams[i];
        enum AVMediaType t = st->codecpar->codec_type;
        if (t == AVMEDIA_TYPE_VIDEO && q->vi < 0 && !(st->disposition & AV_DISPOSITION_ATTACHED_PIC))
            q->vi = (int)i;
        else if (t == AVMEDIA_TYPE_AUDIO && q->ai < 0)
            q->ai = (int)i;
    }
    /* Nur die beiden Stroeme lesen, alle anderen verwirft der Demuxer. */
    for (unsigned i = 0; i < q->fmt->nb_streams; i++)
        if ((int)i != q->vi && (int)i != q->ai)
            q->fmt->streams[i]->discard = AVDISCARD_ALL;

    if (q->vi >= 0) {
        AVStream *st = q->fmt->streams[q->vi];
        q->vdec = dekoder_oeffnen(st, q, hw, &hw_an);
        if (q->vdec) {
            double fps = q2(st->avg_frame_rate);
            if (fps <= 0) fps = q2(st->r_frame_rate);
            q->bild_dauer = fps > 0 ? 1.0 / fps : 1.0 / 30.0;
            q->vroh = av_frame_alloc();
            info->hat_video = 1;
            info->hw_moeglich = hw_an;
            snprintf(info->decoder, sizeof(info->decoder), "%s", q->vdec->codec->name);
        }
    }
    if (q->ai >= 0) {
        q->adec = dekoder_oeffnen(q->fmt->streams[q->ai], q, 0, NULL);
        if (q->adec) {
            q->aroh = av_frame_alloc();
            info->hat_audio = 1;
        }
    }
    if (!info->hat_video && !info->hat_audio) {
        snprintf(fehler, (size_t)fehler_groesse, "%s", "kein abspielbarer Strom");
        ve_quelle_schliessen(q);
        return NULL;
    }
    info->dauer = q->fmt->duration > 0 ? (double)q->fmt->duration / AV_TIME_BASE : 0.0;
    info->bild_dauer = q->bild_dauer;
    return q;
}

void ve_quelle_schliessen(VeQuelle *q)
{
    if (!q) return;
    avcodec_free_context(&q->vdec);
    avcodec_free_context(&q->adec);
    av_frame_free(&q->vroh);
    av_frame_free(&q->aroh);
    rueckleser_frei(&q->rl);
    av_buffer_unref(&q->hw);
    sws_freeContext(q->sws);
    sws_freeContext(q->sws_a);
    swr_free(&q->swr);
    av_channel_layout_uninit(&q->swr_ein);
    avformat_close_input(&q->fmt);
    free(q);
}

int ve_paket_lesen(VeQuelle *q, void **paket, int *art, int *groesse)
{
    AVPacket *p = av_packet_alloc();
    *paket = NULL;
    if (!p) return AVERROR(ENOMEM);
    for (;;) {
        int rc = av_read_frame(q->fmt, p);
        if (rc == AVERROR_EOF || (rc < 0 && q->fmt->pb && avio_feof(q->fmt->pb))) {
            av_packet_free(&p);
            return 1;
        }
        if (rc < 0) {
            av_packet_free(&p);
            return rc;
        }
        if (p->stream_index == q->vi && q->vdec) {
            *art = 0;
        } else if (p->stream_index == q->ai && q->adec) {
            *art = 1;
        } else {
            av_packet_unref(p);
            continue;
        }
        *groesse = p->size;
        *paket = p;
        return 0;
    }
}

void ve_paket_frei(void *paket)
{
    AVPacket *p = paket;
    av_packet_free(&p);
}

int ve_suchen(VeQuelle *q, double sek)
{
    int64_t ziel = (int64_t)((sek + q->start) * AV_TIME_BASE);
    /* max_ts = ziel: Schluesselbild an oder vor dem Ziel */
    return avformat_seek_file(q->fmt, -1, INT64_MIN, ziel, ziel, 0);
}

static int senden(AVCodecContext *c, void *paket)
{
    int rc;
    if (!c) return 2;
    rc = avcodec_send_packet(c, (AVPacket *)paket);
    if (rc == AVERROR(EAGAIN)) return 1;
    if (rc == AVERROR_EOF) return 2;
    return rc < 0 ? rc : 0;
}

static double zeit(const AVFrame *f, AVRational tb, double start)
{
    int64_t t = f->best_effort_timestamp != AV_NOPTS_VALUE ? f->best_effort_timestamp : f->pts;
    return t == AV_NOPTS_VALUE ? -1e9 : t * av_q2d(tb) - start;
}

int ve_video_senden(VeQuelle *q, void *paket) { return senden(q->vdec, paket); }
int ve_audio_senden(VeQuelle *q, void *paket) { return senden(q->adec, paket); }

/* Software-Bild in NV12/P010 umpacken. Bereich und Matrix bleiben, nur RGB wird BT.709. */
static AVFrame *umwandeln(VeQuelle *q, AVFrame *ein)
{
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get((enum AVPixelFormat)ein->format);
    int tief = d ? d->comp[0].depth : 8;
    int rgb = d && (d->flags & AV_PIX_FMT_FLAG_RGB);
    /* yuvj* (JPEG) sind immer voller Bereich */
    int voll = ein->color_range == AVCOL_RANGE_JPEG || ein->format == AV_PIX_FMT_YUVJ420P ||
               ein->format == AV_PIX_FMT_YUVJ422P || ein->format == AV_PIX_FMT_YUVJ444P;
    AVFrame *ziel = av_frame_alloc();
    if (!ziel) return NULL;
    ziel->format = tief > 8 ? AV_PIX_FMT_P010 : AV_PIX_FMT_NV12;
    ziel->width = ein->width;
    ziel->height = ein->height;
    if (av_frame_get_buffer(ziel, 0) < 0) {
        av_frame_free(&ziel);
        return NULL;
    }
    /* Klassische swscale-API. Die neue "dynamische" (sws_scale_frame) ist bei
     * gleichzeitiger Nutzung aus mehreren Faeden abgestuerzt (Filmstreifen). */
    q->sws = sws_getCachedContext(q->sws, ein->width, ein->height, (enum AVPixelFormat)ein->format,
                                  ziel->width, ziel->height, (enum AVPixelFormat)ziel->format,
                                  SWS_BILINEAR, NULL, NULL, NULL);
    if (!q->sws) {
        av_frame_free(&ziel);
        return NULL;
    }
    if (rgb) {
        /* Bilder (PNG): nach BT.709, begrenzter Bereich */
        sws_setColorspaceDetails(q->sws, sws_getCoefficients(SWS_CS_DEFAULT), 1,
                                 sws_getCoefficients(SWS_CS_ITU709), 0, 0, 1 << 16, 1 << 16);
        ziel->colorspace = AVCOL_SPC_BT709;
        ziel->color_range = AVCOL_RANGE_MPEG;
        ziel->color_primaries = AVCOL_PRI_BT709;
        ziel->color_trc = AVCOL_TRC_BT709;
    } else {
        /* nur umpacken: Bereich und Matrix bleiben */
        const int *k = sws_getCoefficients(SWS_CS_DEFAULT);
        sws_setColorspaceDetails(q->sws, k, voll, k, voll, 0, 1 << 16, 1 << 16);
        ziel->colorspace = ein->colorspace;
        ziel->color_range = voll ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
        ziel->color_primaries = ein->color_primaries;
        ziel->color_trc = ein->color_trc;
    }
    if (sws_scale(q->sws, (const uint8_t *const *)ein->data, ein->linesize, 0, ein->height, ziel->data, ziel->linesize) <= 0) {
        av_frame_free(&ziel);
        return NULL;
    }
    ziel->pts = ein->pts;
    ziel->best_effort_timestamp = ein->best_effort_timestamp;
    ziel->duration = ein->duration;
    return ziel;
}

/* Alpha eines Software-Bildes mit Transparenz (PNG-Logo) als eigene 8-Bit-Ebene:
 * nach YUVA420P wandeln, davon wird nur data[3] (volle Aufloesung) benutzt.
 * NULL = Quelle ohne Alpha (oder Fehler: dann eben undurchsichtig). */
static AVFrame *alpha_holen(VeQuelle *q, const AVFrame *ein)
{
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get((enum AVPixelFormat)ein->format);
    AVFrame *a;
    if (!d || !(d->flags & AV_PIX_FMT_FLAG_ALPHA) || (d->flags & AV_PIX_FMT_FLAG_HWACCEL)) return NULL;
    a = av_frame_alloc();
    if (!a) return NULL;
    a->format = AV_PIX_FMT_YUVA420P;
    a->width = ein->width;
    a->height = ein->height;
    q->sws_a = sws_getCachedContext(q->sws_a, ein->width, ein->height, (enum AVPixelFormat)ein->format,
                                    a->width, a->height, AV_PIX_FMT_YUVA420P, SWS_BILINEAR, NULL, NULL, NULL);
    if (av_frame_get_buffer(a, 0) < 0 || !q->sws_a ||
        sws_scale(q->sws_a, (const uint8_t *const *)ein->data, ein->linesize, 0, ein->height, a->data, a->linesize) <= 0) {
        av_frame_free(&a);
        return NULL;
    }
    return a;
}

/* D3D12-Bild in den RAM holen: Kopierschlange wartet (auf der GPU) auf den
 * Dekoder, kopiert beide Ebenen in den Ruecklesepuffer, dann in ein AVFrame. */
static AVFrame *d3d12_holen(VeQuelle *q, const AVFrame *roh)
{
    Rueckleser *r = &q->rl;
    AVD3D12VAFrame *f = (AVD3D12VAFrame *)roh->data[0];
    AVHWFramesContext *fc = (AVHWFramesContext *)roh->hw_frames_ctx->data;
    D3D12_RESOURCE_DESC td;
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT fp[2];
    UINT zeilen[2];
    UINT64 zeilen_bytes[2], groesse[2], noetig;
    UINT teile, s;
    ID3D12CommandList *listen[1];
    D3D12_RANGE lesen, nichts = { 0, 0 };
    uint8_t *daten = NULL;
    AVFrame *aus;
    int bpp = fc->sw_format == AV_PIX_FMT_P010 ? 2 : 1;

    ID3D12Resource_GetDesc(f->texture, &td);
    teile = td.DepthOrArraySize;
    s = (UINT)f->subresource_index;
    ID3D12Device_GetCopyableFootprints(r->geraet, &td, s, 1, 0, &fp[0], &zeilen[0], &zeilen_bytes[0], &groesse[0]);
    fp[1].Offset = (fp[0].Offset + groesse[0] + 511) & ~(UINT64)511;
    ID3D12Device_GetCopyableFootprints(r->geraet, &td, s + teile, 1, fp[1].Offset, &fp[1], &zeilen[1], &zeilen_bytes[1], &groesse[1]);
    noetig = fp[1].Offset + groesse[1];

    if (!r->puffer || r->puffer_groesse < noetig) {
        if (r->puffer) ID3D12Resource_Release(r->puffer);
        if (r->zwischen) ID3D12Resource_Release(r->zwischen);
        r->puffer = r->zwischen = NULL;
        if (!(r->zwischen = puffer_anlegen(r->geraet, D3D12_HEAP_TYPE_DEFAULT, noetig)) ||
            !(r->puffer = puffer_anlegen(r->geraet, D3D12_HEAP_TYPE_READBACK, noetig)))
            return NULL;
        r->puffer_groesse = noetig;
    }

    if (FAILED(ID3D12CommandAllocator_Reset(r->zuteiler)) ||
        FAILED(ID3D12GraphicsCommandList_Reset(r->liste, r->zuteiler, NULL)))
        return NULL;
    /* Erst in einen Puffer im Grafikspeicher (schnell), dann am Stueck in den
     * Ruecklesepuffer. Direkt Textur -> Ruecklesepuffer braucht ~40 ms je 4K-Bild. */
    for (int p = 0; p < 2; p++) {
        D3D12_TEXTURE_COPY_LOCATION ziel, quelle;
        ziel.pResource = r->zwischen;
        ziel.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
        ziel.PlacedFootprint = fp[p];
        quelle.pResource = f->texture;
        quelle.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
        quelle.SubresourceIndex = s + (UINT)p * teile;
        ID3D12GraphicsCommandList_CopyTextureRegion(r->liste, &ziel, 0, 0, 0, &quelle, NULL);
    }
    {
        D3D12_RESOURCE_BARRIER b;
        memset(&b, 0, sizeof(b));
        b.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
        b.Transition.pResource = r->zwischen;
        b.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
        b.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_DEST;
        b.Transition.StateAfter = D3D12_RESOURCE_STATE_COPY_SOURCE;
        ID3D12GraphicsCommandList_ResourceBarrier(r->liste, 1, &b);
        ID3D12GraphicsCommandList_CopyBufferRegion(r->liste, r->puffer, 0, r->zwischen, 0, noetig);
        b.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_SOURCE;
        b.Transition.StateAfter = D3D12_RESOURCE_STATE_COPY_DEST;
        ID3D12GraphicsCommandList_ResourceBarrier(r->liste, 1, &b);
    }
    if (FAILED(ID3D12GraphicsCommandList_Close(r->liste)))
        return NULL;
    if (f->sync_ctx.fence)
        ID3D12CommandQueue_Wait(r->schlange, f->sync_ctx.fence, f->sync_ctx.fence_value);
    listen[0] = (ID3D12CommandList *)r->liste;
    ID3D12CommandQueue_ExecuteCommandLists(r->schlange, 1, listen);
    r->wert++;
    if (FAILED(ID3D12CommandQueue_Signal(r->schlange, r->zaun, r->wert)))
        return NULL;
    if (ID3D12Fence_GetCompletedValue(r->zaun) < r->wert) {
        if (FAILED(ID3D12Fence_SetEventOnCompletion(r->zaun, r->wert, r->ereignis)) ||
            WaitForSingleObject(r->ereignis, 2000) != WAIT_OBJECT_0)
            return NULL;
    }

    aus = av_frame_alloc();
    if (!aus) return NULL;
    aus->format = fc->sw_format;
    aus->width = roh->width;
    aus->height = roh->height;
    {
        /* Speicher aus einem Pool: ein 4K-Bild hat bis zu 24 MB, jedes Mal neu
         * anlegen kostet Seitenfehler (Millisekunden). */
        int groesse = av_image_get_buffer_size((enum AVPixelFormat)aus->format, aus->width, aus->height, 64);
        if (groesse <= 0) {
            av_frame_free(&aus);
            return NULL;
        }
        if (!r->pool || r->pool_groesse != groesse) {
            av_buffer_pool_uninit(&r->pool);
            r->pool = av_buffer_pool_init((size_t)groesse, NULL);
            r->pool_groesse = groesse;
        }
        aus->buf[0] = r->pool ? av_buffer_pool_get(r->pool) : NULL;
        if (!aus->buf[0] || av_image_fill_arrays(aus->data, aus->linesize, aus->buf[0]->data, (enum AVPixelFormat)aus->format,
                                                 aus->width, aus->height, 64) < 0) {
            av_frame_free(&aus);
            return NULL;
        }
    }
    lesen.Begin = 0;
    lesen.End = (SIZE_T)noetig;
    if (FAILED(ID3D12Resource_Map(r->puffer, 0, &lesen, (void **)&daten))) {
        av_frame_free(&aus);
        return NULL;
    }
    for (int p = 0; p < 2; p++) {
        int h = p == 0 ? aus->height : (aus->height + 1) / 2;
        size_t breite = (size_t)(p == 0 ? aus->width : ((aus->width + 1) / 2) * 2) * (size_t)bpp;
        const uint8_t *von = daten + fp[p].Offset;
        if (h > (int)zeilen[p]) h = (int)zeilen[p];
        if (breite > zeilen_bytes[p]) breite = (size_t)zeilen_bytes[p];
        for (int y = 0; y < h; y++)
            memcpy(aus->data[p] + (size_t)y * (size_t)aus->linesize[p], von + (size_t)y * fp[p].Footprint.RowPitch, breite);
    }
    ID3D12Resource_Unmap(r->puffer, 0, &nichts);
    av_frame_copy_props(aus, roh);
    return aus;
}

int ve_video_empfangen(VeQuelle *q, VeBild **bild, double verwerfen_bis)
{
    AVFrame *roh = q->vroh, *aus = NULL, *alpha = NULL;
    VeBild *b;
    int rc, hw = 0;

    *bild = NULL;
    if (!q->vdec) return 2; /* Datei ohne Bild */
    rc = avcodec_receive_frame(q->vdec, roh);
    if (rc == AVERROR(EAGAIN)) return 1;
    if (rc == AVERROR_EOF) return 2;
    if (rc < 0) return rc;

    /* Bildgenaues Suchen: Bilder, die vor dem Ziel enden, gar nicht erst holen */
    if (verwerfen_bis > -1e8) {
        AVRational tb = q->fmt->streams[q->vi]->time_base;
        double t = zeit(roh, tb, q->start);
        double d = roh->duration > 0 ? roh->duration * av_q2d(tb) : q->bild_dauer;
        if (t > -1e8 && t + d <= verwerfen_bis + 1e-4) {
            av_frame_unref(roh);
            return 3;
        }
    }

    if (roh->format == AV_PIX_FMT_D3D12) {
        aus = d3d12_holen(q, roh);
        av_frame_unref(roh);
        if (!aus) return AVERROR(EIO);
        hw = HW_D3D12;
    } else if (roh->format == AV_PIX_FMT_D3D11) {
        aus = av_frame_alloc();
        if (!aus || av_hwframe_transfer_data(aus, roh, 0) < 0) {
            av_frame_free(&aus);
            av_frame_unref(roh);
            return AVERROR(EIO);
        }
        av_frame_copy_props(aus, roh);
        hw = HW_D3D11;
    } else {
        aus = av_frame_clone(roh);
    }
    av_frame_unref(roh);
    if (!aus) return AVERROR(ENOMEM);

    if (aus->format != AV_PIX_FMT_NV12 && aus->format != AV_PIX_FMT_P010) {
        AVFrame *z;
        alpha = alpha_holen(q, aus);
        z = umwandeln(q, aus);
        av_frame_free(&aus);
        if (!z) {
            av_frame_free(&alpha);
            return AVERROR(EIO);
        }
        aus = z;
    }

    b = calloc(1, sizeof(VeBild));
    if (!b) {
        av_frame_free(&aus);
        av_frame_free(&alpha);
        return AVERROR(ENOMEM);
    }
    {
        AVRational tb = q->fmt->streams[q->vi]->time_base;
        b->format = aus->format == AV_PIX_FMT_P010 ? 1 : 0;
        b->breite = aus->width;
        b->hoehe = aus->height;
        b->hw = hw;
        b->ebene[0] = aus->data[0];
        b->ebene[1] = aus->data[1];
        b->zeile[0] = aus->linesize[0];
        b->zeile[1] = aus->linesize[1];
        b->pts = zeit(aus, tb, q->start);
        b->dauer = aus->duration > 0 ? aus->duration * av_q2d(tb) : q->bild_dauer;
        b->matrix = (int)aus->colorspace;
        b->bereich = (int)aus->color_range;
        b->transfer = (int)aus->color_trc;
        b->primaer = (int)aus->color_primaries;
        b->intern = aus;
        if (alpha) {
            b->alpha = alpha->data[3];
            b->alpha_zeile = alpha->linesize[3];
            b->intern_alpha = alpha;
        }
    }
    *bild = b;
    return 0;
}

void ve_bild_frei(VeBild *b)
{
    AVFrame *f;
    if (!b) return;
    f = b->intern;
    av_frame_free(&f);
    f = b->intern_alpha;
    av_frame_free(&f);
    free(b);
}

void ve_video_zuruecksetzen(VeQuelle *q)
{
    if (q->vdec) avcodec_flush_buffers(q->vdec);
}

int ve_audio_empfangen(VeQuelle *q, VeTon **ton)
{
    AVFrame *f = q->aroh;
    VeTon *t;
    int rc, n;
    uint8_t *aus[1];
    AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;

    *ton = NULL;
    if (!q->adec) return 2; /* Datei ohne Ton */
    rc = avcodec_receive_frame(q->adec, f);
    if (rc == AVERROR(EAGAIN)) return 1;
    if (rc == AVERROR_EOF) return 2;
    if (rc < 0) return rc;

    /* Wandler (neu) einrichten, wenn sich das Eingangsformat aendert */
    if (!q->swr || q->swr_format != f->format || q->swr_rate != f->sample_rate ||
        av_channel_layout_compare(&q->swr_ein, &f->ch_layout) != 0) {
        swr_free(&q->swr);
        av_channel_layout_uninit(&q->swr_ein);
        /* Mono: auf beide Kanaele in voller Lautstaerke (Standard waere -3 dB) */
        static const double mono_matrix[2] = { 1.0, 1.0 };
        if (swr_alloc_set_opts2(&q->swr, &stereo, AV_SAMPLE_FMT_FLT, 48000,
                                &f->ch_layout, (enum AVSampleFormat)f->format, f->sample_rate, 0, NULL) < 0 ||
            (f->ch_layout.nb_channels == 1 && swr_set_matrix(q->swr, mono_matrix, 1) < 0) ||
            swr_init(q->swr) < 0) {
            swr_free(&q->swr);
            av_frame_unref(f);
            return AVERROR(EINVAL);
        }
        av_channel_layout_copy(&q->swr_ein, &f->ch_layout);
        q->swr_format = f->format;
        q->swr_rate = f->sample_rate;
    }

    n = swr_get_out_samples(q->swr, f->nb_samples);
    t = calloc(1, sizeof(VeTon));
    if (!t || n < 0) {
        free(t);
        av_frame_unref(f);
        return AVERROR(ENOMEM);
    }
    t->daten = malloc(sizeof(float) * 2 * (size_t)(n > 0 ? n : 1));
    if (!t->daten) {
        free(t);
        av_frame_unref(f);
        return AVERROR(ENOMEM);
    }
    aus[0] = (uint8_t *)t->daten;
    /* Zeit des ersten Ausgabe-Samples: Eingangszeit minus Verzoegerung im Wandler */
    t->pts = zeit(f, q->fmt->streams[q->ai]->time_base, q->start);
    if (t->pts > -1e8)
        t->pts -= (double)swr_get_delay(q->swr, 48000) / 48000.0;
    n = swr_convert(q->swr, aus, n, (const uint8_t **)f->extended_data, f->nb_samples);
    av_frame_unref(f);
    t->frames = n > 0 ? n : 0;
    *ton = t;
    return 0;
}

void ve_ton_frei(VeTon *t)
{
    if (!t) return;
    free(t->daten);
    free(t);
}

void ve_audio_zuruecksetzen(VeQuelle *q)
{
    if (q->adec) avcodec_flush_buffers(q->adec);
    swr_free(&q->swr);
}

/* ================================================================ Vorschaubilder
 *
 * Filmstreifen der Timeline: nur Schluesselbilder, Software-Dekoder, klein als
 * BGRA. Die Bilder landen nur im RAM des Aufrufers.
 */
VeQuelle *ve_vorschau_oeffnen(const char *pfad_utf8, char *fehler, int fehler_groesse)
{
    VeQuellInfo info;
    VeQuelle *q = ve_quelle_oeffnen(pfad_utf8, -1, &info, fehler, fehler_groesse);
    if (!q) return NULL;
    if (!q->vdec) {
        ve_quelle_schliessen(q);
        return NULL;
    }
    /* Nur Schluesselbilder (bei reinen Einzelbild-Codecs wie PNG/JPEG unnoetig) */
    if (!(q->vdec->codec_descriptor && (q->vdec->codec_descriptor->props & AV_CODEC_PROP_INTRA_ONLY)))
        q->vdec->skip_frame = AVDISCARD_NONKEY;
    if (q->ai >= 0) q->fmt->streams[q->ai]->discard = AVDISCARD_ALL;
    return q;
}

static int hat_transparenz(enum AVPixelFormat fmt)
{
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(fmt);
    return d && ((d->flags & AV_PIX_FMT_FLAG_ALPHA) || fmt == AV_PIX_FMT_PAL8);
}

/* Transparente Stellen auf ein graues Schachbrett legen (wie in Bildprogrammen),
 * sonst zeigt die Anzeige die Farbe unter dem Alpha als Flaeche. */
static void auf_schachbrett(uint8_t *bgra, int breite, int hoehe)
{
    for (int y = 0; y < hoehe; y++) {
        uint8_t *px = bgra + (size_t)y * breite * 4;
        for (int x = 0; x < breite; x++, px += 4) {
            int a = px[3];
            if (a == 255) continue;
            int grund = ((x / 6 + y / 6) & 1) ? 0x9c : 0x6c;
            for (int k = 0; k < 3; k++)
                px[k] = (uint8_t)((px[k] * a + grund * (255 - a) + 127) / 255);
            px[3] = 255;
        }
    }
}

/* ---- HDR -> SDR fuer Vorschaubilder: dieselbe Rechnung wie der Shader in
 * video.rs (und damit wie der Export): linear mit 1.0 = 100 cd/m2, BT.2020 ->
 * BT.709, Hable auf dem hellsten Kanal mit Spitze 1000 cd/m2, BT.709-Kurve. */
static double pq_linear(double e)
{
    const double m1 = 0.1593017578125, m2 = 78.84375, c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    double p = pow(e < 0 ? 0 : e > 1 ? 1 : e, 1.0 / m2);
    double z = p - c1;
    return pow((z > 0 ? z : 0) / (c2 - c3 * p), 1.0 / m1) * 100.0;
}

static double hlg_szene(double e)
{
    const double a = 0.17883277, b = 0.28466892, c = 0.55991073;
    e = e < 0 ? 0 : e > 1 ? 1 : e;
    return e < 0.5 ? e * e / 3.0 : (exp((e - c) / a) + b) / 12.0;
}

static double hable(double x)
{
    const double a = 0.15, b = 0.50, c = 0.10, d = 0.20, e = 0.02, f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

static uint8_t bt709_8bit(double l)
{
    l = l < 0 ? 0 : l > 1 ? 1 : l;
    double v = l < 0.018 ? 4.5 * l : 1.099 * pow(l, 0.45) - 0.099;
    return (uint8_t)(v * 255.0 + 0.5);
}

/* Bild (HDR, PQ oder HLG) als BGRA: erst nach RGB48 (BT.2020-Matrix), dann je Pixel abbilden */
static int hdr_vorschau(VeQuelle *q, const AVFrame *f, int breite, int hoehe, uint8_t *bgra)
{
    int hlg = f->color_trc == AVCOL_TRC_ARIB_STD_B67;
    uint16_t *rgb = av_malloc((size_t)breite * hoehe * 6);
    if (!rgb) return -1;
    q->sws = sws_getCachedContext(q->sws, f->width, f->height, (enum AVPixelFormat)f->format,
                                  breite, hoehe, AV_PIX_FMT_RGB48, SWS_BILINEAR, NULL, NULL, NULL);
    int ok = 0;
    if (q->sws) {
        const int *k = sws_getCoefficients(SWS_CS_BT2020);
        sws_setColorspaceDetails(q->sws, k, f->color_range == AVCOL_RANGE_JPEG, k, 1, 0, 1 << 16, 1 << 16);
        uint8_t *ziel[4] = { (uint8_t *)rgb, NULL, NULL, NULL };
        int zeile[4] = { breite * 6, 0, 0, 0 };
        ok = sws_scale(q->sws, (const uint8_t *const *)f->data, f->linesize, 0, f->height, ziel, zeile) > 0;
    }
    if (ok) {
        const double weiss = hable(10.0);
        for (size_t i = 0, n = (size_t)breite * hoehe; i < n; i++) {
            double e[3], l[3];
            for (int c = 0; c < 3; c++) e[c] = rgb[i * 3 + c] / 65535.0;
            if (hlg) {
                double s[3];
                for (int c = 0; c < 3; c++) s[c] = hlg_szene(e[c]);
                double ys = 0.2627 * s[0] + 0.6780 * s[1] + 0.0593 * s[2];
                double g = pow(ys > 1e-6 ? ys : 1e-6, 0.2) * 10.0;   /* OOTF, Spitze 1000 cd/m2 */
                for (int c = 0; c < 3; c++) e[c] = s[c] * g;
            } else {
                for (int c = 0; c < 3; c++) e[c] = pq_linear(e[c]);
            }
            l[0] = 1.6605 * e[0] - 0.5876 * e[1] - 0.0728 * e[2];
            l[1] = -0.1246 * e[0] + 1.1329 * e[1] - 0.0083 * e[2];
            l[2] = -0.0182 * e[0] - 0.1006 * e[1] + 1.1187 * e[2];
            double m = 0;
            for (int c = 0; c < 3; c++) {
                if (l[c] < 0) l[c] = 0;
                if (l[c] > m) m = l[c];
            }
            double kf = m > 1e-6 ? hable(m) / weiss / m : 0;
            bgra[i * 4 + 0] = bt709_8bit(l[2] * kf);
            bgra[i * 4 + 1] = bt709_8bit(l[1] * kf);
            bgra[i * 4 + 2] = bt709_8bit(l[0] * kf);
            bgra[i * 4 + 3] = 255;
        }
    }
    av_free(rgb);
    return ok ? 0 : -1;
}

int ve_vorschau_bild(VeQuelle *q, double sek, int breite, int hoehe, uint8_t *bgra)
{
    AVPacket *p = av_packet_alloc();
    AVFrame *f = av_frame_alloc();
    int rc = -1, ende = 0;
    if (!p || !f) goto raus;
    ve_suchen(q, sek);
    avcodec_flush_buffers(q->vdec);
    for (int runde = 0; runde < 2000; runde++) {
        int r = avcodec_receive_frame(q->vdec, f);
        if (r == 0 && (f->color_trc == AVCOL_TRC_SMPTE2084 || f->color_trc == AVCOL_TRC_ARIB_STD_B67)) {
            rc = hdr_vorschau(q, f, breite, hoehe, bgra);
            av_frame_unref(f);
            break;
        }
        if (r == 0) {
            /* klassische swscale-API: schreibt direkt in den Zielpuffer */
            uint8_t *ziel[4] = { bgra, NULL, NULL, NULL };
            int zeile[4] = { breite * 4, 0, 0, 0 };
            q->sws = sws_getCachedContext(q->sws, f->width, f->height, (enum AVPixelFormat)f->format,
                                          breite, hoehe, AV_PIX_FMT_BGRA, SWS_BILINEAR, NULL, NULL, NULL);
            if (q->sws && sws_scale(q->sws, (const uint8_t *const *)f->data, f->linesize, 0, f->height, ziel, zeile) > 0) {
                rc = 0;
                if (hat_transparenz((enum AVPixelFormat)f->format))
                    auf_schachbrett(bgra, breite, hoehe);
            }
            av_frame_unref(f);
            break;
        }
        if (r != AVERROR(EAGAIN) || ende) break;
        r = av_read_frame(q->fmt, p);
        if (r < 0) {
            avcodec_send_packet(q->vdec, NULL);
            ende = 1;
            continue;
        }
        if (p->stream_index == q->vi)
            avcodec_send_packet(q->vdec, p);
        av_packet_unref(p);
    }
raus:
    av_packet_free(&p);
    av_frame_free(&f);
    return rc;
}

/* Nur Ton: den Bildstrom vom Demuxer verwerfen lassen (wird dann nicht von der
 * Platte gelesen) - fuer Ton-Clips und die Wellenform. */
void ve_quelle_nur_ton(VeQuelle *q)
{
    if (q->vi >= 0) {
        q->fmt->streams[q->vi]->discard = AVDISCARD_ALL;
        avcodec_free_context(&q->vdec);
    }
}

/* Nur Bild (Bild-in-Bild, Stufe 5): Tonstrom gar nicht lesen - der Ton dieses
 * Clips laeuft ueber einen eigenen Nur-Ton-Dekodierer. */
void ve_quelle_nur_bild(VeQuelle *q)
{
    if (q->ai >= 0) {
        q->fmt->streams[q->ai]->discard = AVDISCARD_ALL;
        avcodec_free_context(&q->adec);
    }
}
